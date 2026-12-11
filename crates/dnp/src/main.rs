//! dnp — Dude's Notepad.

mod app;
mod appearance;
mod backup;
mod cli;
mod crash;
mod desktop;
mod editor;
mod i18n;
mod instance;
mod print;
mod report;
mod settings;
mod wayland_dnd;

/// Shown in the title bar and the About dialog.
pub const APP_TITLE: &str = "dnp - Dude's Notepad";

fn main() -> anyhow::Result<()> {
    env_logger::init();

    let args = match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Command::Run(args)) => args,
        Ok(cli::Command::Help) => {
            print!("{}", cli::help());
            return Ok(());
        }
        Ok(cli::Command::Version) => {
            println!("dnp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Err(e) => {
            eprintln!("dnp: {e}\nTry 'dnp --help' for more information.");
            std::process::exit(2);
        }
    };
    let mut open = args.open;
    if args.read_stdin {
        use std::io::Read;
        let mut text = Vec::new();
        if let Err(e) = std::io::stdin().read_to_end(&mut text) {
            eprintln!("dnp: cannot read standard input: {e}");
            std::process::exit(1);
        }
        open.stdin = Some(text);
    }

    // A running dnp on this display opens the files instead, unless its
    // settings allow more than one window (then it declines).
    let socket = instance::socket_path();
    if !args.new_instance
        && let Some(socket) = &socket
        && instance::hand_over(socket, &open)
    {
        return Ok(());
    }
    let no_session = args.no_session;
    crash::install();

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_app_id("dnp")
            .with_inner_size([1100.0, 750.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/dnp.png"))
                    .expect("built-in icon is a valid PNG"),
            ),
        ..Default::default()
    };

    eframe::run_native(
        "dnp",
        options,
        Box::new(move |cc| Ok(Box::new(app::DnpApp::new(cc, open, no_session, socket)))),
    )
    .map_err(|e| anyhow::anyhow!("failed to start dnp: {e}"))
}
