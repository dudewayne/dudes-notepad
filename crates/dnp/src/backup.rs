//! Unsaved text kept between runs, like Notepad++'s session snapshot.
//!
//! Each tab with unsaved changes has a backup in
//! `~/.local/share/dnp/backup/`: `NAME.txt` holds the text (UTF-8, as in
//! the editor) and `NAME.ron` the [`Meta`]. Backups are written every few
//! seconds and on exit, so text survives a crash too.
//!
//! Names start with the process id of the dnp that owns them; each dnp
//! holds a lock on `PID.lock` while it runs. Backups whose owner is gone
//! can be taken over by the next dnp, even if no session mentions them
//! (dnp crashed before saving its session).
//!
//! The folder and its files are readable by the user alone: unsaved text
//! is often something nobody else should see.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dnp_core::piece_table::Snapshot;
use dnp_core::{LineEnding, TextEncoding};
use serde::{Deserialize, Serialize};

/// Larger documents are not backed up: they are asked about on exit.
pub const MAX_SIZE: usize = 64 << 20;
/// How often changed tabs are backed up (Notepad++'s default).
pub const INTERVAL: Duration = Duration::from_secs(7);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    /// The file the text belongs to; `None` for a new, never saved file.
    pub path: Option<PathBuf>,
    /// Encoding name for the next save, e.g. "windows-1252".
    pub encoding: String,
    pub bom: bool,
    pub line_ending: String,
    pub cursor: usize,
    pub top_line: usize,
    /// Size and modification time (ns) of the file when backed up.
    pub disk: Option<(u64, u128)>,
}

impl Meta {
    pub fn new(
        path: Option<&Path>,
        encoding: TextEncoding,
        line_ending: LineEnding,
        cursor: usize,
        top_line: usize,
    ) -> Self {
        Self {
            path: path.map(ToOwned::to_owned),
            encoding: encoding.encoding.name().to_owned(),
            bom: encoding.has_bom,
            line_ending: line_ending_name(line_ending).to_owned(),
            cursor,
            top_line,
            disk: path.and_then(disk_stamp),
        }
    }

    pub fn encoding(&self) -> Option<TextEncoding> {
        TextEncoding::by_name(&self.encoding, self.bom)
    }

    pub fn line_ending(&self) -> LineEnding {
        match self.line_ending.as_str() {
            "crlf" => LineEnding::CrLf,
            "cr" => LineEnding::Cr,
            _ => LineEnding::Lf,
        }
    }

    /// The file changed (or appeared, or vanished) since the backup.
    pub fn disk_changed(&self) -> bool {
        self.path.as_deref().and_then(disk_stamp) != self.disk
    }
}

fn line_ending_name(le: LineEnding) -> &'static str {
    match le {
        LineEnding::Lf => "lf",
        LineEnding::CrLf => "crlf",
        LineEnding::Cr => "cr",
    }
}

fn disk_stamp(path: &Path) -> Option<(u64, u128)> {
    let m = fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((m.len(), mtime.as_nanos()))
}

enum Job {
    Write {
        name: String,
        meta: Box<Meta>,
        text: Snapshot,
    },
    Remove(String),
    Flush(mpsc::Sender<()>),
}

pub struct Store {
    dir: PathBuf,
    owner: String,
    /// Held while this dnp runs; closing it releases the lock.
    _lock: File,
    counter: u64,
    jobs: mpsc::Sender<Job>,
    /// Backups whose last write failed.
    failed: Arc<Mutex<HashSet<String>>>,
}

impl Store {
    /// Opens (creating) the backup folder inside `data_dir`.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let dir = data_dir.join("backup");
        fs::create_dir_all(&dir)?;
        // Also closes a folder that an older dnp left open to others.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let owner = std::process::id().to_string();
        let lock = private_file(&dir.join(format!("{owner}.lock")))?;
        // SAFETY: flock on a file descriptor we own.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let failed = Arc::new(Mutex::new(HashSet::new()));
        let (jobs, rx) = mpsc::channel();
        let worker_dir = dir.clone();
        let worker_failed = failed.clone();
        std::thread::Builder::new()
            .name("dnp-backup".into())
            .spawn(move || serve(&worker_dir, &rx, &worker_failed))?;
        Ok(Self {
            dir,
            owner,
            _lock: lock,
            counter: 0,
            jobs,
            failed,
        })
    }

    /// A fresh backup name owned by this dnp.
    pub fn new_name(&mut self) -> String {
        self.counter += 1;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("{}-{nanos:x}-{}", self.owner, self.counter)
    }

    /// Writes the backup in the background.
    pub fn write(&self, name: &str, meta: Meta, text: Snapshot) {
        let name = name.to_owned();
        let meta = Box::new(meta);
        let _ = self.jobs.send(Job::Write { name, meta, text });
    }

    pub fn remove(&self, name: &str) {
        let _ = self.jobs.send(Job::Remove(name.to_owned()));
    }

    /// Waits until every queued write and removal is done.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.jobs.send(Job::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }

    pub fn has_failed(&self, name: &str) -> bool {
        self.failed.lock().is_ok_and(|f| f.contains(name))
    }

    pub fn load(&self, name: &str) -> Option<(Meta, Vec<u8>)> {
        let meta = fs::read_to_string(self.file(name, "ron")).ok()?;
        let meta = ron::from_str(&meta).ok()?;
        let text = fs::read(self.file(name, "txt")).ok()?;
        Some((meta, text))
    }

    /// Takes over the backup `name` if its owner no longer runs, giving it
    /// a name of our own. Returns the new name.
    pub fn adopt(&mut self, name: &str) -> Option<String> {
        if name.contains(['/', '\0']) || !self.file(name, "ron").is_file() {
            return None;
        }
        let owner = name.split('-').next()?;
        if owner == self.owner || self.is_alive(owner) {
            return None;
        }
        let new = self.new_name();
        fs::rename(self.file(name, "txt"), self.file(&new, "txt")).ok()?;
        fs::rename(self.file(name, "ron"), self.file(&new, "ron")).ok()?;
        Some(new)
    }

    /// Backups left behind by dnp processes that are gone, oldest first.
    pub fn orphans(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut found: Vec<(SystemTime, String)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let name = name.strip_suffix(".ron")?.to_owned();
                let owner = name.split('-').next()?;
                if owner == self.owner || self.is_alive(owner) {
                    return None;
                }
                Some((e.metadata().ok()?.modified().ok()?, name))
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, n)| n).collect()
    }

    /// Deletes lock files of dnp processes that are gone and own nothing.
    pub fn clean_locks(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        for n in &names {
            let Some(owner) = n.strip_suffix(".lock") else {
                continue;
            };
            let prefix = format!("{owner}-");
            if owner != self.owner
                && !names.iter().any(|m| m.starts_with(&prefix))
                && !self.is_alive(owner)
            {
                let _ = fs::remove_file(self.dir.join(n));
            }
        }
    }

    fn is_alive(&self, owner: &str) -> bool {
        let Ok(f) = File::open(self.dir.join(format!("{owner}.lock"))) else {
            return false;
        };
        // SAFETY: flock on a file descriptor we own; the lock is released
        // when `f` closes.
        unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
    }

    fn file(&self, name: &str, ext: &str) -> PathBuf {
        self.dir.join(format!("{name}.{ext}"))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.flush();
        let _ = fs::remove_file(self.dir.join(format!("{}.lock", self.owner)));
    }
}

fn serve(dir: &Path, rx: &mpsc::Receiver<Job>, failed: &Mutex<HashSet<String>>) {
    for job in rx {
        match job {
            Job::Write { name, meta, text } => {
                let ok = write_backup(dir, &name, &meta, &text).is_ok();
                if let Ok(mut f) = failed.lock() {
                    if ok {
                        f.remove(&name);
                    } else {
                        f.insert(name);
                    }
                }
            }
            Job::Remove(name) => {
                let _ = fs::remove_file(dir.join(format!("{name}.ron")));
                let _ = fs::remove_file(dir.join(format!("{name}.txt")));
                if let Ok(mut f) = failed.lock() {
                    f.remove(&name);
                }
            }
            Job::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

/// Creates or empties a file that only the user can read.
fn private_file(path: &Path) -> io::Result<File> {
    let f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // The mode applies to new files only.
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(f)
}

/// Text first, then the metadata, each replaced atomically: a `.ron` file
/// always comes with complete text.
fn write_backup(dir: &Path, name: &str, meta: &Meta, text: &Snapshot) -> io::Result<()> {
    let txt = dir.join(format!("{name}.txt"));
    let tmp = dir.join(format!("{name}.txt.tmp"));
    let mut out = BufWriter::new(private_file(&tmp)?);
    let mut buf = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let end = (pos + (1 << 20)).min(text.len());
        buf.clear();
        text.read(pos..end, &mut buf);
        out.write_all(&buf)?;
        pos = end;
    }
    out.into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()?;
    fs::rename(&tmp, &txt)?;

    let ron = ron::to_string(meta).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{name}.ron.tmp"));
    let mut f = private_file(&tmp)?;
    f.write_all(ron.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join(format!("{name}.ron")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dnp_core::Document;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dnp-backup-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn doc_with(text: &str) -> Document {
        let mut doc = Document::new_empty();
        while !doc.is_ready() {
            doc.poll();
            std::thread::yield_now();
        }
        doc.replace(0..0, text.as_bytes()).unwrap();
        doc
    }

    #[test]
    fn write_load_remove() {
        let dir = temp_dir("rw");
        let mut store = Store::open(&dir).unwrap();
        let name = store.new_name();
        let meta = Meta::new(None, TextEncoding::UTF8, LineEnding::CrLf, 3, 0);
        store.write(&name, meta.clone(), doc_with("héllo\r\nworld").snapshot());
        store.flush();
        let (m, text) = store.load(&name).unwrap();
        assert_eq!(m, meta);
        assert_eq!(m.line_ending(), LineEnding::CrLf);
        assert_eq!(text, "héllo\r\nworld".as_bytes());
        assert!(!store.has_failed(&name));
        // Only the user can read the backups.
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(dir.join("backup")), 0o700);
        for ext in ["txt", "ron"] {
            assert_eq!(
                mode(dir.join("backup").join(format!("{name}.{ext}"))),
                0o600
            );
        }
        // Our own backups are neither orphans nor adoptable.
        assert!(store.orphans().is_empty());
        assert!(store.adopt(&name).is_none());
        store.remove(&name);
        store.flush();
        assert!(store.load(&name).is_none());
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn backups_of_a_gone_dnp_are_adopted() {
        let dir = temp_dir("adopt");
        let store = Store::open(&dir).unwrap();
        // A dnp with pid 1 never runs; one that holds its lock still does.
        let meta = Meta::new(None, TextEncoding::UTF8, LineEnding::Lf, 0, 0);
        write_backup(&store.dir, "1-aa-1", &meta, &doc_with("lost").snapshot()).unwrap();
        let live = File::create(store.dir.join("2.lock")).unwrap();
        unsafe { libc::flock(live.as_raw_fd(), libc::LOCK_EX) };
        write_backup(&store.dir, "2-bb-1", &meta, &doc_with("busy").snapshot()).unwrap();
        // Separate open file descriptions, so the locks conflict in-process.
        let mut store = store;
        assert_eq!(store.orphans(), ["1-aa-1"]);
        assert!(store.adopt("2-bb-1").is_none());
        let new = store.adopt("1-aa-1").unwrap();
        assert!(new.starts_with(&format!("{}-", std::process::id())));
        assert_eq!(store.load(&new).unwrap().1, b"lost");
        assert!(store.orphans().is_empty());
        assert!(store.adopt("../x").is_none());
        drop(live);
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn disk_changes_are_noticed() {
        let dir = temp_dir("disk");
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        fs::write(&f, "one").unwrap();
        let meta = Meta::new(Some(&f), TextEncoding::UTF8, LineEnding::Lf, 0, 0);
        assert!(!meta.disk_changed());
        fs::write(&f, "three").unwrap();
        assert!(meta.disk_changed());
        let new_file = Meta::new(None, TextEncoding::UTF8, LineEnding::Lf, 0, 0);
        assert!(!new_file.disk_changed());
        fs::remove_dir_all(&dir).unwrap();
    }
}
