//! `serfa dump` and `serfa restore`: the whole base, as a SQLite file
//! (`docs/cli.md`). The CLI never opens the base serfa serves; it only reads
//! the copy it was sent, to count what it holds.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;

use tokio::signal::unix::{SignalKind, signal};

use super::client::{Client, Failure};

pub struct Counts {
    pub questions: i64,
    pub answers: i64,
    pub pages: i64,
}

/// What `POST /admin/restore` answers.
#[derive(Deserialize)]
pub struct Restored {
    /// `questions` from a serfa not restarted since its update to v7.
    #[serde(rename = "forms", alias = "questions")]
    pub questions: i64,
    pub answers: i64,
    pub pages: i64,
    pub backup: String,
}

/// Writes the copy to `file`, created 0600 (it holds everything) and never
/// over an existing one. The bytes go to a hidden file beside it first,
/// which becomes `file` only once whole ([`place`]): a transfer cut short,
/// `Ctrl-C`, `SIGTERM` or `SIGHUP` leave no partial copy behind.
pub async fn dump(client: &Client, file: &Path) -> Result<Counts, Failure> {
    let shown = file.display();
    if file.as_os_str() == "-" {
        return Err(Failure::argument(
            "dump writes a file, not the standard output: name one".into(),
        ));
    }
    if file.symlink_metadata().is_ok() {
        return Err(Failure::argument(format!(
            "{shown} exists: not overwriting it"
        )));
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let partial = file.with_file_name(format!(".{name}.serfa-partial-{}", std::process::id()));
    let mut stream = client.stream("/admin/dump").await?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .map_err(|e| Failure::argument(format!("cannot create a file beside {shown}: {e}")))?;
    let handler = |kind| {
        signal(kind).map_err(|e| {
            Failure::cli(
                crate::error::Code::Internal,
                1,
                format!("cannot catch signals: {e}"),
            )
        })
    };
    let mut interrupt = handler(SignalKind::interrupt())?;
    let mut terminate = handler(SignalKind::terminate())?;
    // The terminal closing: the same as Ctrl-C.
    let mut hangup = handler(SignalKind::hangup())?;
    let written = async {
        let mut bytes = 0u64;
        while let Some(chunk) = stream.next().await? {
            out.write_all(&chunk).map_err(Failure::output)?;
            bytes = bytes.saturating_add(chunk.len() as u64);
        }
        out.sync_all().map_err(Failure::output)?;
        let counts = count(&partial)?;
        place(&partial, file, |from, to| std::fs::hard_link(from, to))
            .await
            .map_err(|e| Failure::argument(format!("cannot write {shown}: {e}")))?;
        if let Some(warning) = restore_warning(bytes) {
            writeln!(std::io::stderr().lock(), "{warning}").map_err(Failure::output)?;
        }
        Ok(counts)
    };
    let result = tokio::select! {
        result = written => result,
        _ = interrupt.recv() => Err(Failure::interrupted("interrupted: no copy written")),
        _ = terminate.recv() => Err(Failure::interrupted("interrupted: no copy written")),
        _ = hangup.recv() => Err(Failure::interrupted("interrupted: no copy written")),
    };
    remove(&partial);
    result
}

/// How much [`place`] copies before it lets a signal stop it.
const CHUNK: u64 = 1 << 20;

/// Makes `partial`, whole, appear as `file`. `link` is a hard link: unlike a
/// rename, it never replaces a file made meanwhile. exFAT and FAT32 have
/// none (a USB stick): there `file` is created, never opened over another,
/// and the bytes are copied, twice the space for that time.
async fn place(
    partial: &Path,
    file: &Path,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    match link(partial, file) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {}
        linked => return linked,
    }
    let from = std::fs::File::open(partial)?;
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)?;
    let mut unfinished = Unfinished(Some(file));
    while std::io::copy(&mut (&from).take(CHUNK), &mut to)? > 0 {
        tokio::task::yield_now().await;
    }
    to.sync_all()?;
    unfinished.0 = None;
    Ok(())
}

/// A file being copied: removed if the copy fails, or stops at a signal.
struct Unfinished<'a>(Option<&'a Path>);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.0 {
            remove(file);
        }
    }
}

/// Removes a partial copy, and says so when it cannot.
fn remove(file: &Path) {
    match std::fs::remove_file(file) {
        // Gone already, or removed: nothing partial is left.
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("serfa: cannot remove {}: {e}", file.display()),
    }
}

/// What the copy holds, read from the copy itself.
fn count(file: &Path) -> Result<Counts, Failure> {
    let read = || -> rusqlite::Result<Counts> {
        let conn = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.query_row(
            "SELECT (SELECT count(*) FROM questions), (SELECT count(*) FROM answers),
                    (SELECT count(*) FROM questions WHERE page IS NOT NULL)",
            [],
            |r| {
                Ok(Counts {
                    questions: r.get(0)?,
                    answers: r.get(1)?,
                    pages: r.get(2)?,
                })
            },
        )
    };
    read().map_err(|e| super::client::unexpected(&format!("a copy that is not a serfa base: {e}")))
}

fn restore_warning(bytes: u64) -> Option<&'static str> {
    (bytes > crate::http::MAX_RESTORE_BODY as u64)
        .then_some("serfa: copy saved, but it exceeds the 1 GiB limit for serfa restore")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What exFAT and FAT32 answer to a hard link.
    fn no_link(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    /// Without hard links, the copy is whole, private, and never written
    /// over a file that is there: this one is not removed either.
    #[tokio::test]
    async fn without_hard_links_the_copy_is_copied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (partial, file) = (dir.path().join("partial"), dir.path().join("copy.db"));
        let bytes: Vec<u8> = (0..CHUNK * 5 / 2).map(|n| (n % 251) as u8).collect();
        std::fs::write(&partial, &bytes).unwrap();
        place(&partial, &file, no_link).await.unwrap();
        assert!(std::fs::read(&file).unwrap() == bytes);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        std::fs::write(&file, "mine").unwrap();
        for taken in [
            place(&partial, &file, no_link).await,
            place(&partial, &file, |a, b| std::fs::hard_link(a, b)).await,
        ] {
            assert_eq!(taken.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        }
    }

    /// A copy that fails, or that a signal stops between two chunks, leaves
    /// no file.
    #[tokio::test]
    async fn a_copy_cut_short_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copy.db");
        // A folder opens, then does not read.
        assert!(place(dir.path(), &file, no_link).await.is_err());
        assert!(!file.exists());

        let partial = dir.path().join("partial");
        std::fs::write(&partial, vec![1; CHUNK as usize * 2]).unwrap();
        let begun = std::cell::Cell::new(false);
        tokio::select! {
            biased;
            _ = place(&partial, &file, no_link) => panic!("nothing stopped it"),
            () = async { begun.set(file.exists()) } => {}
        }
        assert!(begun.get(), "stopped before the file was there");
        assert!(!file.exists());
    }

    #[test]
    fn dump_warns_only_above_the_restore_limit() {
        let limit = crate::http::MAX_RESTORE_BODY as u64;
        assert_eq!(restore_warning(limit - 1), None);
        assert_eq!(restore_warning(limit), None);
        assert!(
            restore_warning(limit + 1)
                .unwrap()
                .contains("serfa restore")
        );
    }
}
