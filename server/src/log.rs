//! serfa's log: its standard error, which `brew services` sends to
//! `var/log/serfa.log`, a file launchd creates open to every account (#17).
//! When the log is a file, serfa closes it to 0600 at start; past
//! `MAX_LOG`, it copies it to `serfa.log.1` (0600) and starts it empty, so
//! another account cannot fill the disk with refused requests.

use std::fs::File;
use std::io::{Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

/// The size past which the log is turned over: at most twice this on disk.
pub const MAX_LOG: u64 = 10 << 20;

/// Writes one line to the log, `serfa::log!` style.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::line(format_args!($($arg)*)) };
}

/// Set once the log could not be emptied: turning it over again at every
/// line would copy 10 MiB each time, for nothing.
static GAVE_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Writes one line, then turns the log over if it grew past `MAX_LOG`. The
/// standard error stays locked meanwhile: no line lands in the middle.
/// `writeln!` rather than `eprintln!`, which panics when it cannot write (a
/// full disk); the price: `cargo test` does not capture these lines.
pub fn line(args: std::fmt::Arguments<'_>) {
    let mut err = std::io::stderr().lock();
    // Nowhere to report a log that cannot be written.
    _ = writeln!(err, "{args}");
    if !GAVE_UP.load(std::sync::atomic::Ordering::Relaxed)
        && let Some(log) = file()
        && log.metadata().is_ok_and(|m| m.len() > MAX_LOG)
    {
        turn_over(&log, &mut err);
    }
}

/// At start: a log open to other accounts is closed to 0600, and one
/// already past `MAX_LOG` is turned over.
pub fn close() {
    let Some(log) = file() else { return };
    let mut err = std::io::stderr().lock();
    match log.metadata() {
        Ok(m) if m.permissions().mode() & 0o077 != 0 => {
            if let Err(e) = log.set_permissions(std::fs::Permissions::from_mode(0o600)) {
                _ = writeln!(err, "serfa: cannot close its log to 0600: {e}");
            }
        }
        _ => {}
    }
    if log.metadata().is_ok_and(|m| m.len() > MAX_LOG) {
        turn_over(&log, &mut err);
    }
}

/// The standard error, if it is a regular file: not a terminal nor a pipe.
fn file() -> Option<File> {
    let log = File::from(std::io::stderr().as_fd().try_clone_to_owned().ok()?);
    log.metadata()
        .ok()
        .filter(|m| m.file_type().is_file())
        .map(|_| log)
}

/// Copies the log to `<log>.1`, then empties it, and says so in it.
fn turn_over(log: &File, err: &mut impl Write) {
    let copied = path(log)
        .ok_or_else(|| "its path is unknown".to_owned())
        .and_then(|path| {
            let mut old = path.clone().into_os_string();
            old.push(".1");
            let mut from = File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
                .map_err(|e| e.to_string())?;
            let mut to = File::options()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&old)
                .map_err(|e| e.to_string())?;
            // A file left from before may be open to others.
            to.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
            std::io::copy(&mut from, &mut to).map_err(|e| e.to_string())?;
            Ok(PathBuf::from(old))
        });
    // Emptied even when the copy failed: the disk stays bounded.
    // Back to the start too: a log opened without O_APPEND (`2>`) would
    // otherwise go on writing past a hole.
    let mut handle = log;
    let emptied = log
        .set_len(0)
        .and_then(|()| handle.rewind())
        .map_err(|e| e.to_string());
    let line = match (copied, emptied) {
        (Ok(old), Ok(())) => format!(
            "serfa: log turned over past {MAX_LOG} bytes; the previous one is {}",
            old.display()
        ),
        (Err(why), Ok(())) => {
            format!("serfa: log emptied past {MAX_LOG} bytes, without a copy: {why}")
        }
        (_, Err(why)) => {
            GAVE_UP.store(true, std::sync::atomic::Ordering::Relaxed);
            format!("serfa: cannot empty its log past {MAX_LOG} bytes, and stops trying: {why}")
        }
    };
    _ = writeln!(err, "{line}");
}

/// The path of the open log.
#[cfg(target_os = "macos")]
fn path(log: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut buf = [0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes a NUL-terminated path of at most MAXPATHLEN
    // (PATH_MAX) bytes into the buffer, which has that size.
    let done = unsafe { libc::fcntl(log.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
    if done == -1 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0)?;
    Some(std::ffi::OsStr::from_bytes(buf.get(..end)?).into())
}

/// The path of the open log.
#[cfg(not(target_os = "macos"))]
fn path(log: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", log.as_raw_fd())).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::MAX_LOG;
    use std::fs::File;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// Set in the child that `in_a_child` starts.
    pub(crate) const CHILD: &str = "SERFA_TEST_CHILD";

    /// Runs the test `name` of this binary in a child whose stderr is
    /// `log`: the stderr of `cargo test` is never the one turned over.
    pub(crate) fn in_a_child(name: &str, log: File) {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture"])
            .env(CHILD, "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(log)
            .spawn()
            .unwrap();
        // A bounded wait (CODING_STANDARDS.md); libtest's report fits in the pipe.
        let started = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed().as_secs() > 60 {
                let _ = child.kill();
                panic!("{name}: still running after 60 s");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut ran = String::new();
        std::io::Read::read_to_string(child.stdout.as_mut().unwrap(), &mut ran).unwrap();
        // A renamed test: the child runs none, and says so here.
        assert!(ran.contains("test result: ok. 1 passed"), "{ran}");
    }

    /// `dir/log`, `len` bytes long, opened for appending as launchd opens
    /// the log of brew services.
    fn log_of(dir: &Path, len: u64) -> File {
        let log = File::options()
            .append(true)
            .create(true)
            .open(dir.join("log"))
            .unwrap();
        log.set_len(len).unwrap();
        log
    }

    fn len(path: &Path) -> u64 {
        std::fs::metadata(path).unwrap().len()
    }

    /// A line that brings the log to `MAX_LOG` keeps it; the next one,
    /// past the bound, turns it over.
    #[test]
    fn a_line_turns_the_log_over_past_the_bound_not_at_it() {
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            in_a_child(
                "log::tests::a_line_turns_the_log_over_past_the_bound_not_at_it",
                log_of(dir.path(), MAX_LOG - 2),
            );
            let old = dir.path().join("log.1");
            assert_eq!(len(&old), MAX_LOG + 2);
            let text = std::fs::read_to_string(dir.path().join("log")).unwrap();
            assert!(text.starts_with("serfa: log turned over"), "{text}");
            assert!(!text.contains("\nb"), "{text}");
            return;
        }
        crate::log!("a");
        crate::log!("b");
    }

    /// At start, a log of `MAX_LOG` bytes is kept; one byte more, and it
    /// is turned over.
    #[test]
    fn close_turns_the_log_over_past_the_bound_not_at_it() {
        use std::io::Write;
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            in_a_child(
                "log::tests::close_turns_the_log_over_past_the_bound_not_at_it",
                log_of(dir.path(), MAX_LOG),
            );
            assert_eq!(len(&dir.path().join("log.1")), MAX_LOG + 1);
            let text = std::fs::read_to_string(dir.path().join("log")).unwrap();
            assert!(text.starts_with("serfa: log turned over"), "{text}");
            return;
        }
        super::close();
        std::io::stderr().write_all(b"\n").unwrap();
        super::close();
    }

    /// `close` only takes from other accounts: a log already closed to
    /// them keeps the mode its owner gave it.
    #[test]
    fn close_leaves_a_private_log_as_it_is() {
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let log = log_of(dir.path(), 0);
            let path = dir.path().join("log");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
            in_a_child("log::tests::close_leaves_a_private_log_as_it_is", log);
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o400);
            return;
        }
        super::close();
    }

    /// A symlink in place of `log.1` is not followed: the file it names is
    /// left alone, and the log is emptied without a copy.
    #[test]
    fn the_turn_over_does_not_follow_a_symlink_to_the_copy() {
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let log = log_of(dir.path(), MAX_LOG + 1);
            let elsewhere = dir.path().join("elsewhere");
            std::fs::write(&elsewhere, "untouched").unwrap();
            std::os::unix::fs::symlink(&elsewhere, dir.path().join("log.1")).unwrap();
            in_a_child(
                "log::tests::the_turn_over_does_not_follow_a_symlink_to_the_copy",
                log,
            );
            assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "untouched");
            let text = std::fs::read_to_string(dir.path().join("log")).unwrap();
            assert!(
                text.starts_with("serfa: log emptied past") && text.contains("without a copy"),
                "{text}"
            );
            return;
        }
        super::close();
    }

    /// A log deleted, its name then taken by a symlink: the file the
    /// symlink names is not copied, and the log is emptied without a copy.
    /// The name of a deleted file is its old one on macOS, `<name>
    /// (deleted)` on Linux: both are taken.
    #[test]
    fn the_turn_over_does_not_follow_a_symlink_from_the_log() {
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let log = log_of(dir.path(), MAX_LOG + 1);
            let mut kept = File::open(dir.path().join("log")).unwrap();
            std::fs::remove_file(dir.path().join("log")).unwrap();
            let secret = dir.path().join("secret");
            std::fs::write(&secret, "not the log").unwrap();
            for name in ["log", "log (deleted)"] {
                std::os::unix::fs::symlink(&secret, dir.path().join(name)).unwrap();
            }
            in_a_child(
                "log::tests::the_turn_over_does_not_follow_a_symlink_from_the_log",
                log,
            );
            // Emptied, its path known: the copy was tried, and refused.
            let mut text = String::new();
            std::io::Read::read_to_string(&mut kept, &mut text).unwrap();
            assert!(
                text.starts_with("serfa: log emptied past") && !text.contains("path is unknown"),
                "{text}"
            );
            let copies: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .filter(|n| n.to_string_lossy().ends_with(".1"))
                .collect();
            assert!(copies.is_empty(), "{copies:?}");
            return;
        }
        super::close();
    }
}
