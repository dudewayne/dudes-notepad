//! Help → Report a Bug: the window that writes an anonymous report and
//! opens it as a new GitHub issue in the browser.

use std::collections::BTreeSet;

use crate::crash::Crash;
use crate::i18n::tr;
use crate::report::{self, Report, Scrubber};
use eframe::egui;

use super::{DnpApp, human_size};

/// What the Report a Bug window holds while it is open.
#[derive(Default)]
pub(super) struct ReportForm {
    what: String,
    steps: String,
    /// The last crash, if one is waiting to be reported.
    crash: Option<Crash>,
    include_crash: bool,
    /// The System table, gathered and scrubbed when the window opened.
    system: Vec<(&'static str, String)>,
    scrub: Scrubber,
}

impl ReportForm {
    pub(super) fn new(facts: Vec<(&'static str, String)>) -> Self {
        let crash = crate::crash::last();
        let scrub = Scrubber::from_system();
        Self {
            include_crash: crash.is_some(),
            crash,
            system: facts
                .into_iter()
                .map(|(k, v)| (k, scrub.scrub(&v)))
                .collect(),
            scrub,
            ..Self::default()
        }
    }
}

impl DnpApp {
    /// System facts for the report: nothing that names a file or a person.
    pub(super) fn report_facts(&self) -> Vec<(&'static str, String)> {
        let build = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let s = &self.settings;
        let tabs: Vec<_> = self.tabs.iter().filter(|t| !t.away).collect();
        let largest = tabs.iter().map(|t| t.doc.len()).max().unwrap_or(0);
        let encodings: BTreeSet<String> = tabs.iter().map(|t| t.doc.encoding.label()).collect();
        let active = &self.tabs[self.active];
        // In English, like the rest of the report.
        let lang = match &active.syntax {
            Some(syn) if syn.error().is_some() => {
                format!("{} (highlighting failed)", syn.lang().name)
            }
            Some(syn) => syn.lang().name.to_owned(),
            None => "Plain text".to_owned(),
        };
        let on = |b: bool| if b { "on" } else { "off" };
        vec![
            (
                "dnp",
                format!(
                    "{} ({build}, {})",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::ARCH
                ),
            ),
            ("System", report::os_name()),
            ("Kernel", report::kernel()),
            ("Session", report::session()),
            (
                "Graphics",
                self.renderer
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned()),
            ),
            (
                "Interface",
                format!(
                    "{}, theme {:?}, zoom {}%",
                    crate::i18n::current().code(),
                    s.theme,
                    s.zoom
                ),
            ),
            (
                "Settings",
                format!(
                    "word wrap {}, column mode {}, completion {}, keep unsaved {}, more windows {}, \
                     reopen session {}, private window {}, changed shortcuts {}",
                    on(s.word_wrap),
                    on(s.column_mode),
                    on(s.auto_complete),
                    on(!s.ask_to_save_on_exit),
                    on(s.allow_multiple_instances),
                    on(s.reopen_session),
                    on(self.private),
                    s.shortcuts.changed(),
                ),
            ),
            (
                "Open files",
                format!(
                    "{} tab(s), largest {}, encodings {}",
                    tabs.len(),
                    human_size(largest),
                    encodings.into_iter().collect::<Vec<_>>().join(", ")
                ),
            ),
            (
                "Active tab",
                format!(
                    "{lang}, {}, {}, {}",
                    human_size(active.doc.len()),
                    active.doc.encoding.label(),
                    active.doc.line_ending.label()
                ),
            ),
        ]
    }

    /// The report as it stands, scrubbed of personal names.
    fn build_report(&self, form: &ReportForm) -> Report {
        Report {
            what: form.what.clone(),
            steps: form.steps.clone(),
            system: form.system.clone(),
            crash: form
                .crash
                .as_ref()
                .filter(|_| form.include_crash)
                .map(|c| form.scrub.scrub(&c.text)),
        }
    }

    pub(super) fn report_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.report.take() else {
            return;
        };
        let report = self.build_report(&form);
        let mut close = false;
        let mut send = false;
        let mut copy = false;
        let modal = egui::Modal::new(egui::Id::unique("report-bug")).show(ctx, |ui| {
            ui.set_width(600.0);
            ui.heading(tr!("Report a Bug"));
            ui.label(tr!(
                "dnp adds facts about your system to what you write: versions, desktop, graphics, settings, and the size and encoding of the open files. It leaves out file names, paths, your text, and user and computer names."
            ));
            ui.add_space(6.0);
            ui.label(tr!("What happened?"));
            ui.add(
                egui::TextEdit::multiline(&mut form.what)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            ui.label(tr!("Steps to make it happen again:"));
            ui.add(
                egui::TextEdit::multiline(&mut form.steps)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(tr!("1. Open a file\n2. …")),
            );
            if form.crash.is_some() {
                ui.checkbox(
                    &mut form.include_crash,
                    tr!("Include the error that stopped dnp last time"),
                );
            }
            egui::CollapsingHeader::new(tr!("The report"))
                .id_salt("report-preview")
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(report.markdown()).monospace())
                                .selectable(true),
                        );
                    });
                });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(tr!(
                    "Nothing is sent from here. Open on GitHub shows the issue in your browser, where you can still change it before you submit it (a GitHub account is needed)."
                ))
                .weak(),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                send = ui.button(tr!("Open on GitHub")).clicked();
                copy = ui.button(tr!("Copy Report")).clicked();
                close = ui.button(tr!("Close")).clicked();
            });
        });
        if copy {
            ctx.copy_text(report.markdown());
            self.notify(tr!("Report copied"));
        }
        if send {
            let body = report.markdown();
            let mut url = report::issue_url(&report.title(), &body);
            if url.len() > report::MAX_URL {
                // Too long for a link: the report goes by the clipboard.
                ctx.copy_text(body);
                url = report::issue_url(
                    &report.title(),
                    "_(Paste the report from dnp here: it is on the clipboard.)_",
                );
                self.notify(tr!(
                    "The report is too long for a link: it is on the clipboard, paste it into the issue"
                ));
            } else {
                self.notify(tr!("The issue form is open in your browser"));
            }
            ctx.open_url(egui::OpenUrl::new_tab(url));
            if report.crash.is_some() {
                crate::crash::forget();
            }
            close = true;
        }
        // Esc closes it only while nothing is written; a click beside it
        // never does, so the text is not lost by accident.
        let empty = form.what.trim().is_empty() && form.steps.trim().is_empty();
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let _ = modal;
        if close || (esc && empty) {
            self.tab().view.focus();
        } else {
            self.report = Some(form);
        }
    }
}
