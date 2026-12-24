//! `serfa dump` and `serfa restore`: the whole base, as a SQLite file
//! (`docs/cli.md`). The CLI never opens the base serfa serves; it only reads
//! the copy it was sent, to count what it holds.

use std::io::Write;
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
/// which becomes `file` only once whole: a transfer cut short, `Ctrl-C`,
/// `SIGTERM` or `SIGHUP` leave no partial copy behind.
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
        // A link, unlike a rename, never replaces a file made meanwhile.
        std::fs::hard_link(&partial, file)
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
    match std::fs::remove_file(&partial) {
        // Gone already, or removed: nothing partial is left.
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("serfa: cannot remove {}: {e}", partial.display()),
    }
    result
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
