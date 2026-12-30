//! Store adapter: one SQLite file.

use std::fs::{File, TryLockError};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serfa_core::{
    Answer, AnswerProvenance, Closure, ClosureProvenance, Error, Json, LINK_RATE, Link, LinkUse,
    Links, Question, Reason, Relation, Result, SchemaError, State, Store, Timestamp,
};

use crate::SERVICE;
use crate::bounds::{ErrorList, MAX_ERROR_TEXT};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS questions (
    id         TEXT PRIMARY KEY,
    schema     TEXT NOT NULL,
    created_at TEXT NOT NULL,
    page       TEXT
);
CREATE TABLE IF NOT EXISTS answers (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    question_id TEXT NOT NULL REFERENCES questions(id),
    answer      TEXT,
    comment     TEXT NOT NULL DEFAULT '',
    valid       INTEGER NOT NULL DEFAULT 1,
    errors      TEXT NOT NULL DEFAULT '[]',
    created_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS answers_by_question ON answers(question_id, seq);
";

/// The version of the tables, in `PRAGMA user_version`. A base of a newer
/// version is refused: this serfa does not know its tables.
///
/// A new version is one more step, the earlier ones untouched: [`shape`]
/// compares a copy with the text they wrote. The step is a constant,
/// appended to the batch of [`prepare`], with a branch on the version in
/// [`check`], [`shape`] and [`copy_rows`]. Schemas 6 and 7 change no table:
/// 6 what the pages say ([`with_new_addresses`]), 7 how much the errors of
/// an answer take ([`within_bounds`]).
const SCHEMA_VERSION: i64 = 7;

const PAGES_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS standalone_pages (
    id TEXT PRIMARY KEY NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS standalone_files (
    page_id TEXT NOT NULL REFERENCES standalone_pages(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (page_id, path)
);
";

/// Schema 3. An ALTER runs once: the step of a later version runs it on a
/// base older than 3 only.
const ANSWER_PROVENANCE_SCHEMA: &str = "
ALTER TABLE answers ADD COLUMN provenance TEXT NOT NULL DEFAULT 'unknown'
    CHECK (provenance IN ('account_token', 'question_key', 'unknown'));
";

/// Schema 4: closures, the questions each one follows, and late answers.
/// "Supersedes" was the closure's `superseded_by` alone.
const CLOSURES_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS closures (
    question_id   TEXT PRIMARY KEY NOT NULL REFERENCES questions(id),
    reason        TEXT NOT NULL CHECK (reason IN ('superseded', 'cancelled')),
    superseded_by TEXT REFERENCES questions(id),
    comment       TEXT NOT NULL DEFAULT '',
    closed_at     TEXT NOT NULL,
    provenance    TEXT NOT NULL CHECK (provenance IN ('account_token', 'dashboard_key')),
    CHECK ((reason = 'superseded') = (superseded_by IS NOT NULL)),
    CHECK (superseded_by IS NOT question_id)
);
CREATE INDEX IF NOT EXISTS closures_by_successor ON closures(superseded_by);
CREATE TABLE IF NOT EXISTS follows (
    question_id TEXT NOT NULL REFERENCES questions(id),
    follows_id  TEXT NOT NULL REFERENCES questions(id),
    PRIMARY KEY (question_id, follows_id),
    CHECK (follows_id IS NOT question_id)
);
CREATE INDEX IF NOT EXISTS follows_by_target ON follows(follows_id);
ALTER TABLE answers ADD COLUMN late INTEGER NOT NULL DEFAULT 0 CHECK (late IN (0, 1));
";

/// Schema 5: a closed question reopens. "Supersedes" has its own table, as
/// "follows": the link outlives the closure. No answer is late anymore.
const REOPENING_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS supersedes (
    question_id   TEXT NOT NULL REFERENCES questions(id),
    superseded_id TEXT NOT NULL REFERENCES questions(id),
    PRIMARY KEY (question_id, superseded_id),
    CHECK (superseded_id IS NOT question_id)
);
CREATE INDEX IF NOT EXISTS supersedes_by_target ON supersedes(superseded_id);
INSERT INTO supersedes SELECT superseded_by, question_id FROM closures WHERE superseded_by IS NOT NULL;
DROP INDEX closures_by_successor;
ALTER TABLE questions ADD COLUMN reopened_at TEXT;
ALTER TABLE answers DROP COLUMN late;
";

/// How long a write waits for a lock before `storage_unavailable`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// One connection, shared: [`App`](crate::App) keeps a clone for the admin
/// routes (`dump`, `restore`), the use cases another.
#[derive(Clone)]
pub struct SqliteStore(Arc<Inner>);

struct Inner {
    conn: Mutex<Connection>,
    path: PathBuf,
    /// Held as long as the store lives: a second serfa on the same base is
    /// refused. Declared after `conn`, so released once it is closed.
    _lock: Lock,
}

/// The lock of a base, released when dropped, not when the last copy of
/// its descriptor closes: a process spawned at that moment holds one until
/// its exec, and a store opened right after would find the base taken
/// (seen on macOS and Linux).
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        if let Err(e) = self.0.unlock() {
            crate::log!("cannot release the lock of the base: {e:?}");
        }
    }
}

impl SqliteStore {
    /// Opens the base at `path`, creating it (and its folder) if needed.
    /// Fails with [`Error::Unavailable`] when the base cannot be served:
    /// another serfa holds it, it is not a database, it is damaged, or a
    /// newer serfa made it.
    pub fn open(path: &Path) -> Result<Self> {
        let io = |e: std::io::Error| unavailable(path, &e, RIGHTS);
        if let Some(dir) = path.parent() {
            // Other accounts of the machine must not read the database.
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(io)?;
        }
        for suffix in ["", "-wal", "-shm", ".lock"] {
            not_a_link(&beside(path, suffix), suffix)?;
        }
        one_name(path)?;
        let lock = lock(path)?;
        // What a serfa killed mid-dump or mid-restore left: this one holds
        // the base now.
        if let Some(dir) = path.parent() {
            sweep(dir);
        }
        create_private(path).map_err(io)?;
        // SQLite creates -wal and -shm with the base's mode; a base made
        // before this rule, or by hand, may have left them open.
        for suffix in ["", "-wal", "-shm"] {
            restrict(&beside(path, suffix)).map_err(io)?;
        }
        let refused = |(why, remedy): (String, &'static str)| unavailable(path, &why, remedy);
        // Checked read-only first: a read-write connection closing on a
        // refused base would copy its -wal into it.
        let reader = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| unavailable(path, &e, DAMAGED))?;
        check(&reader).map_err(refused)?;
        drop(reader);
        let conn = Connection::open(path).map_err(|e| unavailable(path, &e, DAMAGED))?;
        prepare(&conn).map_err(refused)?;
        Ok(Self(Arc::new(Inner {
            conn: Mutex::new(conn),
            path: path.to_owned(),
            _lock: Lock(lock),
        })))
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves SQLite consistent: its
        // transaction rolls back. The connection stays usable.
        self.0.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The folder of the base: where the temporary files of a dump or a
    /// restore go, so that they stay as private as the base.
    pub fn dir(&self) -> &Path {
        self.0.path.parent().unwrap_or(Path::new("."))
    }

    /// A consistent copy of the base, as a SQLite file: `VACUUM INTO` a
    /// temporary file of the base's folder, opened, then its name removed.
    /// The caller streams it: the copy is never held in memory.
    pub fn dump(&self) -> Result<std::fs::File> {
        let tmp = Temp::new(self.dir(), "dump");
        private_empty(&tmp.0).map_err(io_error)?;
        self.conn()
            .execute("VACUUM INTO ?1", [tmp.0.to_string_lossy()])
            .map_err(db)?;
        std::fs::File::open(&tmp.0).map_err(|e| Error::Store(e.to_string()))
    }

    /// Replaces the whole base by the serfa base at `file`, migrated first,
    /// after a copy of the current one in `<base>.<date>.bak` (0600). The
    /// service keeps running: SQLite's online backup loads the file.
    ///
    /// `loaded` runs once the copy is in, before the base is let go: an
    /// `events` stream that reads next already knows it must close.
    pub fn restore(
        &self,
        file: &Path,
        loaded: impl FnOnce(),
    ) -> std::result::Result<Restored, Refused> {
        let clean = Temp::new(self.dir(), "clean");
        private_empty(&clean.0).map_err(io_refused)?;
        let src = rebuild(file, &clean.0)?;
        let mut live = self.conn();
        // A free name: two restores can fall in the same second.
        let stamp = jiff::ZonedDateTime::now()
            .strftime("%Y%m%d-%H%M%S")
            .to_string();
        let backup = (1..)
            .map(|n| {
                let mut path = self.0.path.clone().into_os_string();
                match n {
                    1 => path.push(format!(".{stamp}.bak")),
                    n => path.push(format!(".{stamp}-{n}.bak")),
                }
                PathBuf::from(path)
            })
            .find(|p| !p.exists())
            .ok_or_else(|| Refused::Store("no free name for the .bak".into()))?;
        // Written under a temporary name, then linked into place: a .bak
        // cut short (disk full, serfa killed) never passes for a whole one.
        let partial = Temp::new(self.dir(), "bak");
        private_empty(&partial.0).map_err(io_refused)?;
        live.execute("VACUUM INTO ?1", [partial.0.to_string_lossy()])
            .map_err(refused)?;
        std::fs::hard_link(&partial.0, &backup).map_err(io_refused)?;
        drop(partial);
        let loaded_in = rusqlite::backup::Backup::new(&src, &mut live)
            .and_then(|b| b.run_to_completion(1024, std::time::Duration::ZERO, None));
        if let Err(e) = loaded_in {
            // The base is as it was: its copy would only take room.
            forget(&backup);
            return Err(refused(e));
        }
        loaded();
        let counts = counts(&live).map_err(refused)?;
        Ok(Restored { counts, backup })
    }

    pub fn publish_page(&self, id: &str, files: &crate::pages::Files) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(db)?;
        tx.execute("DELETE FROM standalone_pages WHERE id = ?1", [id])
            .map_err(db)?;
        let now = format!("{:.9}", jiff::Timestamp::now());
        tx.execute(
            "INSERT INTO standalone_pages VALUES (?1, ?2)",
            params![id, now],
        )
        .map_err(db)?;
        {
            let mut insert = tx
                .prepare("INSERT INTO standalone_files VALUES (?1, ?2, ?3)")
                .map_err(db)?;
            for (path, data) in files {
                insert.execute(params![id, path, data]).map_err(db)?;
            }
        }
        tx.commit().map_err(db)
    }

    pub fn standalone_pages(&self) -> Result<Vec<crate::pages::Listing>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.updated_at, count(*), sum(length(f.data))
             FROM standalone_pages p JOIN standalone_files f ON f.page_id = p.id
             GROUP BY p.id",
            )
            .map_err(db)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(crate::pages::Listing {
                    id: r.get(0)?,
                    updated_at: r.get(1)?,
                    files: r.get(2)?,
                    bytes: r.get(3)?,
                    url: String::new(),
                })
            })
            .map_err(db)?;
        let mut entries = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)?;
        entries.sort_by_cached_key(|p| {
            (
                std::cmp::Reverse(p.updated_at.parse::<jiff::Timestamp>().ok()),
                p.id.clone(),
            )
        });
        Ok(entries)
    }

    pub fn delete_page(&self, id: &str) -> Result<bool> {
        self.conn()
            .execute("DELETE FROM standalone_pages WHERE id = ?1", [id])
            .map(|count| count != 0)
            .map_err(db)
    }

    pub fn page_file(&self, id: &str, path: &str) -> Result<Option<Vec<u8>>> {
        self.conn()
            .query_row(
                "SELECT data FROM standalone_files WHERE page_id = ?1 AND path = ?2",
                params![id, path],
                |row| row.get(0),
            )
            .optional()
            .map_err(db)
    }

    fn answers(conn: &Connection, id: &str) -> Result<Vec<Answer>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT answer, comment, valid, errors, created_at, provenance FROM answers
                 WHERE question_id = ?1 ORDER BY seq",
            )
            .map_err(db)?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(Answer {
                    answer: r.get::<_, Option<String>>(0)?.map(Json),
                    comment: r.get(1)?,
                    valid: r.get(2)?,
                    errors: decode_errors(&r.get::<_, String>(3)?),
                    created_at: Timestamp(r.get(4)?),
                    provenance: answer_provenance(r)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db)
    }

    /// What `id` keeps from its link, for an answer sent `at`. Read from the
    /// answers themselves: a base that was already over a limit, or restored,
    /// needs no counter brought up to date. An `unknown` answer is not
    /// counted: nothing says it came from the link.
    fn link_use_in(conn: &Connection, id: &str, at: &Timestamp) -> Result<LinkUse> {
        let (answers, bytes) = conn
            .prepare_cached(
                "SELECT count(*), coalesce(sum(
                     coalesce(octet_length(answer), 0) + octet_length(comment) + octet_length(errors)
                 ), 0) FROM answers WHERE question_id = ?1 AND provenance = ?2",
            )
            .and_then(|mut stmt| {
                stmt.query_row([id, STORED_FORM_KEY], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })
            })
            .map_err(db)?;
        let burst: Option<String> = conn
            .prepare_cached(
                "SELECT created_at FROM answers WHERE question_id = ?1 AND provenance = ?2
                 ORDER BY seq DESC LIMIT 1 OFFSET ?3 - 1",
            )
            .and_then(|mut stmt| {
                stmt.query_row(params![id, STORED_FORM_KEY, LINK_RATE as i64], |r| r.get(0))
                    .optional()
            })
            .map_err(db)?;
        let burst_age_ms = match burst {
            Some(burst) => Some(age_ms(&burst, &at.0).map_err(Error::Store)?),
            None => None,
        };
        Ok(LinkUse {
            answers: answers.unsigned_abs(),
            bytes: bytes.unsigned_abs(),
            burst_age_ms,
        })
    }

    fn exists(conn: &Connection, id: &str) -> Result<bool> {
        conn.query_row("SELECT 1 FROM questions WHERE id = ?1", [id], |_| Ok(()))
            .optional()
            .map(|r| r.is_some())
            .map_err(db)
    }

    /// [`Error::UnknownQuestion`] unless `id` exists.
    fn known(conn: &Connection, id: &str) -> Result<()> {
        match Self::exists(conn, id)? {
            true => Ok(()),
            false => Err(Error::UnknownQuestion(id.to_owned())),
        }
    }

    fn closure(conn: &Connection, id: &str) -> Result<Option<Closure>> {
        conn.prepare_cached(
            "SELECT reason, superseded_by, comment, closed_at, provenance FROM closures
             WHERE question_id = ?1",
        )
        .and_then(|mut stmt| {
            stmt.query_row([id], |r| {
                let reason = match r.get::<_, Option<String>>(1)? {
                    Some(by) => Reason::SupersededBy(by),
                    None => Reason::Cancelled,
                };
                let provenance = r.get::<_, String>(4)?;
                Ok(Closure {
                    reason,
                    comment: r.get(2)?,
                    closed_at: Timestamp(r.get(3)?),
                    provenance: ClosureProvenance::parse(&provenance)
                        .ok_or_else(|| invalid_text(4, "invalid closure provenance"))?,
                })
            })
            .optional()
        })
        .map_err(db)
    }

    /// The links of `id`, both ways, each with the state of the question it
    /// names: what replaces it, what it replaces, what it follows, what
    /// follows it, each in the order the questions were created.
    fn links(conn: &Connection, id: &str) -> Result<Vec<Link>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT l.other, l.relation, c.reason FROM (
                     SELECT question_id AS other, 'superseded_by' AS relation, 0 AS rank
                         FROM supersedes WHERE superseded_id = ?1
                     UNION ALL SELECT superseded_id, 'supersedes', 1 FROM supersedes WHERE question_id = ?1
                     UNION ALL SELECT follows_id, 'follows', 2 FROM follows WHERE question_id = ?1
                     UNION ALL SELECT question_id, 'followed_by', 3 FROM follows WHERE follows_id = ?1
                 ) l
                 JOIN questions q ON q.id = l.other
                 LEFT JOIN closures c ON c.question_id = l.other
                 ORDER BY l.rank, q.rowid",
            )
            .map_err(db)?;
        let rows = stmt
            .query_map([id], |r| {
                let relation = r.get::<_, String>(1)?;
                let state = match r.get::<_, Option<String>>(2)?.as_deref() {
                    None => State::Open,
                    Some("superseded") => State::Superseded,
                    Some(_) => State::Cancelled,
                };
                Ok(Link {
                    id: r.get(0)?,
                    relation: Relation::parse(&relation)
                        .ok_or_else(|| invalid_text(1, "invalid relation"))?,
                    state,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db)
    }

    /// A question as it is read: its answers, closure and links.
    fn read(
        conn: &Connection,
        id: String,
        schema: String,
        created_at: String,
        has_page: bool,
        reopened_at: Option<String>,
    ) -> Result<Question> {
        Ok(Question {
            answers: Self::answers(conn, &id)?,
            closure: Self::closure(conn, &id)?,
            links: Self::links(conn, &id)?,
            id,
            schema: Json(schema),
            created_at: Timestamp(created_at),
            has_page,
            reopened_at: reopened_at.map(Timestamp),
        })
    }

    /// Closes each of `ids` with `closure`, and records what supersedes it, in
    /// the transaction of the caller.
    fn close_in(conn: &Connection, ids: &[String], closure: &Closure) -> Result<()> {
        let by = match &closure.reason {
            Reason::SupersededBy(by) => {
                Self::known(conn, by)?;
                Some(by)
            }
            Reason::Cancelled => None,
        };
        for id in ids {
            Self::known(conn, id)?;
            let inserted = conn
                .execute(
                    "INSERT INTO closures (question_id, reason, superseded_by, comment, closed_at, provenance)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(question_id) DO NOTHING",
                    params![
                        id,
                        closure.reason.as_str(),
                        by,
                        closure.comment,
                        closure.closed_at.0,
                        closure.provenance.as_str()
                    ],
                )
                .map_err(db)?;
            if inserted == 0 {
                return Err(Error::Closed(id.clone()));
            }
            if let Some(by) = by {
                conn.execute(
                    "INSERT INTO supersedes (question_id, superseded_id) VALUES (?1, ?2)
                     ON CONFLICT DO NOTHING",
                    params![by, id],
                )
                .map_err(db)?;
            }
        }
        Ok(())
    }

    /// Records that `id` follows each of `follows`, in the transaction of
    /// the caller.
    fn follow_in(conn: &Connection, id: &str, follows: &[String]) -> Result<()> {
        for to in follows {
            Self::known(conn, to)?;
            conn.execute(
                "INSERT INTO follows (question_id, follows_id) VALUES (?1, ?2)
                 ON CONFLICT DO NOTHING",
                params![id, to],
            )
            .map_err(db)?;
        }
        Ok(())
    }
}

/// A text column that holds no value of the contract.
fn invalid_text(index: usize, why: &'static str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        std::io::Error::new(std::io::ErrorKind::InvalidData, why).into(),
    )
}

/// How the base writes the provenance the contract calls `form_key` since v7:
/// its first name, which the tables check.
const STORED_FORM_KEY: &str = "question_key";

fn answer_provenance(row: &rusqlite::Row<'_>) -> rusqlite::Result<AnswerProvenance> {
    let index = row.as_ref().column_index("provenance")?;
    let value: String = row.get(index)?;
    let parsed = if value == STORED_FORM_KEY {
        Some(AnswerProvenance::QuestionKey)
    } else {
        AnswerProvenance::parse(&value)
    };
    parsed.ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid answer provenance")
                .into(),
        )
    })
}

impl Store for SqliteStore {
    fn insert_question(&self, q: &Question, links: &Links, closure: &Closure) -> Result<()> {
        let mut conn = self.conn();
        // Dropped without a commit, it rolls everything back.
        let tx = conn.transaction().map_err(db)?;
        let inserted = tx
            .execute(
                "INSERT INTO questions (id, schema, created_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO NOTHING",
                params![q.id, q.schema.0, q.created_at.0],
            )
            .map_err(db)?;
        if inserted == 0 {
            return Err(Error::Exists);
        }
        Self::close_in(&tx, &links.supersedes, closure)?;
        Self::follow_in(&tx, &q.id, &links.follows)?;
        tx.commit().map_err(db)
    }

    fn link_use(&self, id: &str, at: &Timestamp) -> Result<LinkUse> {
        Self::link_use_in(&self.conn(), id, at)
    }

    fn append_answer(&self, id: &str, a: &Answer) -> Result<()> {
        let conn = self.conn();
        if !Self::exists(&conn, id)? {
            return Err(Error::NotFound);
        }
        let errors = encode_errors(&a.errors);
        if a.provenance == AnswerProvenance::QuestionKey {
            // The connection stays locked until the insert: answers sent at
            // once are counted one after the other.
            let value = a.answer.as_ref().map_or(0, |j| j.0.len());
            let bytes = [value, a.comment.len(), errors.len()].iter().sum::<usize>();
            Self::link_use_in(&conn, id, &a.created_at)?.admit(bytes as u64)?;
        }
        conn.execute(
            "INSERT INTO answers (question_id, answer, comment, valid, errors, created_at, provenance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                a.answer.as_ref().map(|j| &j.0),
                a.comment,
                a.valid,
                errors,
                a.created_at.0,
                match a.provenance {
                    AnswerProvenance::QuestionKey => STORED_FORM_KEY,
                    other => other.as_str(),
                },
            ],
        )
        .map(|_| ())
        .map_err(db)
    }

    fn close(&self, ids: &[String], closure: &Closure) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(db)?;
        Self::close_in(&tx, ids, closure)?;
        tx.commit().map_err(db)
    }

    fn reopen(&self, ids: &[String], at: &Timestamp) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(db)?;
        for id in ids {
            Self::known(&tx, id)?;
            let closed = tx
                .execute("DELETE FROM closures WHERE question_id = ?1", [id])
                .map_err(db)?;
            if closed == 0 {
                return Err(Error::Open(id.clone()));
            }
            tx.execute(
                "UPDATE questions SET reopened_at = ?2 WHERE id = ?1",
                params![id, at.0],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)
    }

    fn follow(&self, id: &str, follows: &[String]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(db)?;
        Self::known(&tx, id)?;
        Self::follow_in(&tx, id, follows)?;
        tx.commit().map_err(db)
    }

    fn question(&self, id: &str) -> Result<Option<Question>> {
        let conn = self.conn();
        let head = conn
            .query_row(
                "SELECT schema, created_at, page IS NOT NULL, reopened_at FROM questions WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(db)?;
        let Some((schema, created_at, has_page, reopened_at)) = head else {
            return Ok(None);
        };
        Self::read(
            &conn,
            id.to_owned(),
            schema,
            created_at,
            has_page,
            reopened_at,
        )
        .map(Some)
    }

    fn schema(&self, id: &str) -> Result<Option<Json>> {
        self.conn()
            .query_row("SELECT schema FROM questions WHERE id = ?1", [id], |r| {
                r.get(0).map(Json)
            })
            .optional()
            .map_err(db)
    }

    fn questions(&self) -> Result<Vec<Question>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, schema, created_at, page IS NOT NULL, reopened_at FROM questions
                 ORDER BY rowid DESC",
            )
            .map_err(db)?;
        let heads = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                ))
            })
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)?;
        heads
            .into_iter()
            .map(|(id, schema, created_at, has_page, reopened_at)| {
                Self::read(&conn, id, schema, created_at, has_page, reopened_at)
            })
            .collect()
    }

    fn set_page(&self, id: &str, html: &str) -> Result<()> {
        let conn = self.conn();
        let updated = conn
            .execute(
                "UPDATE questions SET page = ?2 WHERE id = ?1",
                params![id, html],
            )
            .map_err(db)?;
        if updated == 0 {
            Err(Error::NotFound)
        } else {
            Ok(())
        }
    }

    fn page(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn();
        conn.query_row("SELECT page FROM questions WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(db)?
        .ok_or(Error::NotFound)
    }
}

/// What a restore loaded, and where the previous base went.
pub struct Restored {
    pub counts: Counts,
    pub backup: PathBuf,
}

pub struct Counts {
    pub questions: i64,
    pub answers: i64,
    pub pages: i64,
}

/// Why a restore did not happen.
#[derive(Debug)]
pub enum Refused {
    /// Not a serfa base, or one of a newer schema: nothing was touched.
    Invalid(String),
    /// The disk is full or the base busy: worth a retry later.
    Unavailable(String),
    /// The disk or the database failed.
    Store(String),
}

/// No room left: a full disk (`ENOSPC`) or quota (`EDQUOT`). Worth a retry
/// once room is made, as SQLite's own `SQLITE_FULL`.
pub(crate) fn no_room(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    matches!(e.kind(), StorageFull | QuotaExceeded)
        || matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT))
}

/// A file serfa could not create or write, for a dump.
fn io_error(e: std::io::Error) -> Error {
    if no_room(&e) {
        Error::Unavailable(e.to_string())
    } else {
        Error::Store(e.to_string())
    }
}

/// A file serfa could not create or write, for a restore.
fn io_refused(e: std::io::Error) -> Refused {
    if no_room(&e) {
        Refused::Unavailable(e.to_string())
    } else {
        Refused::Store(e.to_string())
    }
}

/// A failure of the store, sorted as [`db`] sorts it.
fn refused(e: rusqlite::Error) -> Refused {
    match db(e) {
        Error::Unavailable(why) => Refused::Unavailable(why),
        other => Refused::Store(other.to_string()),
    }
}

/// The serfa base at `file`, copied row by row into a new base at `clean`,
/// made by this serfa's own schema with its foreign keys on. The copy is
/// read only, and must have exactly the tables and index serfa makes: no
/// generated column, view, trigger or other object of its own can run here.
/// Each row is checked on the way ([`question_row`], [`answer_row`]). The
/// new base also has this SQLite's page size.
fn rebuild(file: &Path, clean: &Path) -> std::result::Result<Connection, Refused> {
    let invalid = |e: rusqlite::Error| Refused::Invalid(format!("not a serfa base: {e}"));
    // The copy is a file serfa made in its own 0700 folder (O_EXCL): the
    // same rules as the base all the same, one name and no link.
    not_a_link(file, "")
        .and_then(|()| one_name(file))
        .map_err(|e| Refused::Store(e.to_string()))?;
    whole(file)?;
    // Read only, from here to the end: the copy is never written, accepted
    // or not. Older copies gain missing tables and columns during rebuild.
    let src =
        Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(invalid)?;
    // Before anything reads its tables: what is defined there runs there.
    shape(&src)?;
    // serfa writes UTF-8; read from UTF-16, a lone surrogate would turn
    // into another character without a word.
    let encoding: String = src
        .query_row("PRAGMA encoding", [], |r| r.get(0))
        .map_err(invalid)?;
    if encoding != "UTF-8" {
        return Err(Refused::Invalid(format!(
            "this copy is in {encoding}: serfa writes UTF-8"
        )));
    }
    check(&src).map_err(|(why, remedy)| Refused::Invalid(format!("{why}; {remedy}")))?;
    let new = Connection::open(clean).map_err(refused)?;
    // The same opening as the live base: WAL, durability, foreign keys,
    // and the migration that makes serfa's schema in this empty file.
    // A new empty file of serfa's own: only the disk can make it fail.
    prepare(&new).map_err(|(why, _)| Refused::Unavailable(why))?;
    copy_rows(&src, &new)?;
    Ok(new)
}

/// A copy in WAL mode may hold its last writes in a `-wal` file that did
/// not come with it: restored, they would be lost without a word. Refused
/// (header bytes 18 and 19 are 2 in WAL mode).
fn whole(file: &Path) -> std::result::Result<(), Refused> {
    let mut header = [0u8; 20];
    let read =
        std::fs::File::open(file).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut header));
    if read.is_ok() && (header[18] == 2 || header[19] == 2) {
        return Err(Refused::Invalid(
            "this copy is in WAL mode, its last writes maybe in a -wal file that did not come with it: make it whole first (sqlite3 <copy> 'PRAGMA journal_mode=DELETE')".into(),
        ));
    }
    Ok(())
}

/// The copy defines exactly the schema serfa wrote for its version.
/// A table rebuilt by hand, a generated column, a virtual table, a view,
/// a trigger or an index of its own is refused before anything reads it.
/// A copy of a newer serfa is refused as such.
fn shape(src: &Connection) -> std::result::Result<(), Refused> {
    let objects = |conn: &Connection| -> rusqlite::Result<Vec<(String, String, Option<String>)>> {
        let mut stmt =
            conn.prepare("SELECT type, name, sql FROM sqlite_schema ORDER BY type, name")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    };
    let format = version(src).map_err(|(why, _)| Refused::Invalid(why))?;
    let expected = Connection::open_in_memory()
        .and_then(|c| {
            c.execute_batch(SCHEMA)?;
            if format >= 2 {
                c.execute_batch(PAGES_SCHEMA)?;
            }
            if format >= 3 {
                c.execute_batch(ANSWER_PROVENANCE_SCHEMA)?;
            }
            if format >= 4 {
                c.execute_batch(CLOSURES_SCHEMA)?;
            }
            if format >= 5 {
                c.execute_batch(REOPENING_SCHEMA)?;
            }
            Ok(c)
        })
        .and_then(|c| objects(&c))
        .map_err(|e| Refused::Store(e.to_string()))?;
    let found = objects(src).map_err(|e| Refused::Invalid(format!("not a serfa base: {e}")))?;
    // Before the comparison: a newer serfa's tables are not damage. The number
    // alone proves nothing, any SQLite file can carry one.
    let has = |table: &str| found.iter().any(|(_, name, _)| name == table);
    if format > SCHEMA_VERSION && has("questions") && has("answers") {
        let (why, remedy) = newer(format);
        return Err(Refused::Invalid(format!("{why}; {remedy}")));
    }
    if let Some((kind, name, _)) = found.iter().find(|o| !expected.contains(o)) {
        return Err(Refused::Invalid(format!(
            "this copy defines what serfa does not: {kind} {name:?}"
        )));
    }
    if let Some((kind, name, _)) = expected.iter().find(|o| !found.contains(o)) {
        return Err(Refused::Invalid(format!(
            "not a serfa base: {kind} {name:?} is missing"
        )));
    }
    Ok(())
}

/// Copies the rows, questions then answers, in the order of the list, each
/// checked on the way, in one transaction of the new base.
fn copy_rows(src: &Connection, new: &Connection) -> std::result::Result<(), Refused> {
    let unreadable = |e: rusqlite::Error| Refused::Invalid(format!("unreadable row: {e}"));
    let format = version(src).map_err(|(why, _)| Refused::Invalid(why))?;
    // A key or a constraint the copy breaks is the copy's fault; a full
    // disk or a busy base is not.
    let write = |e: rusqlite::Error| match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::ConstraintViolation) => {
            Refused::Invalid(format!("this copy breaks serfa's schema: {e}"))
        }
        _ => refused(e),
    };
    let tx = new.unchecked_transaction().map_err(refused)?;
    {
        let reopened_column = if format >= 5 { "reopened_at" } else { "NULL" };
        let mut read = src
            .prepare(&format!(
                "SELECT id, schema, created_at, page, {reopened_column} FROM questions ORDER BY rowid"
            ))
            .map_err(unreadable)?;
        let mut insert = tx
            .prepare(
                "INSERT INTO questions (id, schema, created_at, page, reopened_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(refused)?;
        let mut rows = read.query([]).map_err(unreadable)?;
        while let Some(r) = rows.next().map_err(unreadable)? {
            let id: String = r.get(0).map_err(unreadable)?;
            let schema: String = r.get(1).map_err(unreadable)?;
            let created_at: String = r.get(2).map_err(unreadable)?;
            let page: Option<String> = r.get(3).map_err(unreadable)?;
            let reopened_at: Option<String> = r.get(4).map_err(unreadable)?;
            let page = page.map(|p| {
                if format < 6 {
                    with_new_addresses(&p)
                } else {
                    p
                }
            });
            question_row(&id, &schema, &created_at, page.as_deref())
                .and_then(|()| reopened_at.as_deref().map_or(Ok(()), instant))
                .map_err(|why| Refused::Invalid(format!("form {id:?}: {why}")))?;
            insert
                .execute(params![id, schema, created_at, page, reopened_at])
                .map_err(write)?;
        }
    }
    {
        let provenance_column = if format >= 3 {
            "provenance"
        } else {
            "'unknown'"
        };
        let mut read = src
            .prepare(&format!(
                "SELECT seq, question_id, answer, comment, valid, errors, created_at, {provenance_column}
                 FROM answers ORDER BY seq",
            ))
            .map_err(unreadable)?;
        let mut insert = tx
            .prepare(
                "INSERT INTO answers (seq, question_id, answer, comment, valid, errors, created_at, provenance)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(refused)?;
        let mut rows = read.query([]).map_err(unreadable)?;
        while let Some(r) = rows.next().map_err(unreadable)? {
            let seq: i64 = r.get(0).map_err(unreadable)?;
            let question_id: String = r.get(1).map_err(unreadable)?;
            let answer: Option<String> = r.get(2).map_err(unreadable)?;
            let comment: String = r.get(3).map_err(unreadable)?;
            let valid: i64 = r.get(4).map_err(unreadable)?;
            let errors: String = r.get(5).map_err(unreadable)?;
            let created_at: String = r.get(6).map_err(unreadable)?;
            let provenance: String = r.get(7).map_err(unreadable)?;
            answer_row(
                seq,
                answer.as_deref(),
                &comment,
                valid,
                &errors,
                &created_at,
            )
            .map_err(|why| {
                Refused::Invalid(format!("answer {seq} of form {question_id:?}: {why}"))
            })?;
            // Whatever the version: a copy may have been edited.
            let errors = within_bounds(&decode_errors(&errors));
            insert
                .execute(params![
                    seq,
                    question_id,
                    answer,
                    comment,
                    valid,
                    errors,
                    created_at,
                    provenance,
                ])
                .map_err(write)?;
        }
    }
    if format >= 2 {
        copy_pages(src, &tx)?;
    }
    if format >= 4 {
        copy_closures(src, &tx, write)?;
        copy_links(src, &tx, "follows", "follows_id", write)?;
    }
    if format >= 5 {
        copy_links(src, &tx, "supersedes", "superseded_id", write)?;
    }
    // Schema 4 kept the link in the closure alone.
    tx.execute(
        "INSERT INTO supersedes SELECT superseded_by, question_id FROM closures
         WHERE superseded_by IS NOT NULL ON CONFLICT DO NOTHING",
        [],
    )
    .map_err(&write)?;
    tx.commit().map_err(refused)
}

/// Copies the closures, each checked on the way; the schema's own
/// constraints and foreign keys check the rest, with `write` sorting their
/// failures.
fn copy_closures(
    src: &Connection,
    dst: &Connection,
    write: impl Fn(rusqlite::Error) -> Refused,
) -> std::result::Result<(), Refused> {
    let unreadable = |e: rusqlite::Error| Refused::Invalid(format!("unreadable closure: {e}"));
    let mut read = src
        .prepare(
            "SELECT question_id, reason, superseded_by, comment, closed_at, provenance
             FROM closures ORDER BY rowid",
        )
        .map_err(unreadable)?;
    let mut insert = dst
        .prepare(
            "INSERT INTO closures (question_id, reason, superseded_by, comment, closed_at, provenance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .map_err(refused)?;
    let mut rows = read.query([]).map_err(unreadable)?;
    while let Some(r) = rows.next().map_err(unreadable)? {
        let id: String = r.get(0).map_err(unreadable)?;
        let reason: String = r.get(1).map_err(unreadable)?;
        let by: Option<String> = r.get(2).map_err(unreadable)?;
        let comment: String = r.get(3).map_err(unreadable)?;
        let closed_at: String = r.get(4).map_err(unreadable)?;
        let provenance: String = r.get(5).map_err(unreadable)?;
        instant(&closed_at)
            .map_err(|why| Refused::Invalid(format!("closure of form {id:?}: {why}")))?;
        insert
            .execute(params![id, reason, by, comment, closed_at, provenance])
            .map_err(&write)?;
    }
    Ok(())
}

/// Copies the links of `table`, each from its question to the one in the
/// column `target`; the schema checks them, as for closures.
fn copy_links(
    src: &Connection,
    dst: &Connection,
    table: &str,
    target: &str,
    write: impl Fn(rusqlite::Error) -> Refused,
) -> std::result::Result<(), Refused> {
    let unreadable = |e: rusqlite::Error| Refused::Invalid(format!("unreadable link: {e}"));
    let mut read = src
        .prepare(&format!(
            "SELECT question_id, {target} FROM {table} ORDER BY rowid"
        ))
        .map_err(unreadable)?;
    let mut insert = dst
        .prepare(&format!(
            "INSERT INTO {table} (question_id, {target}) VALUES (?1, ?2)"
        ))
        .map_err(refused)?;
    let mut rows = read.query([]).map_err(unreadable)?;
    while let Some(r) = rows.next().map_err(unreadable)? {
        let id: String = r.get(0).map_err(unreadable)?;
        let to: String = r.get(1).map_err(unreadable)?;
        insert.execute(params![id, to]).map_err(&write)?;
    }
    Ok(())
}

fn copy_pages(src: &Connection, dst: &Connection) -> std::result::Result<(), Refused> {
    use crate::pages::{MAX_BYTES, MAX_FILES, content_type, valid_id, valid_path};

    let invalid = |e: rusqlite::Error| Refused::Invalid(format!("unreadable page: {e}"));
    let mut pages = src
        .prepare("SELECT id, updated_at FROM standalone_pages")
        .map_err(invalid)?;
    let mut files = src
        .prepare("SELECT path, length(data) FROM standalone_files WHERE page_id = ?1")
        .map_err(invalid)?;
    let mut read_data = src
        .prepare("SELECT data FROM standalone_files WHERE page_id = ?1 AND path = ?2")
        .map_err(invalid)?;
    let mut insert = dst
        .prepare("INSERT INTO standalone_files VALUES (?1, ?2, ?3)")
        .map_err(refused)?;
    let mut pages = pages.query([]).map_err(invalid)?;
    while let Some(page) = pages.next().map_err(invalid)? {
        let id: String = page.get(0).map_err(invalid)?;
        let at: String = page.get(1).map_err(invalid)?;
        let bad = |why| Refused::Invalid(format!("standalone page {id:?}: {why}"));
        if !valid_id(&id) {
            return Err(bad("invalid id"));
        }
        instant(&at).map_err(Refused::Invalid)?;
        dst.execute(
            "INSERT INTO standalone_pages VALUES (?1, ?2)",
            params![id, at],
        )
        .map_err(refused)?;
        let mut rows = files.query([&id]).map_err(invalid)?;
        let (mut count, mut size, mut index) = (0usize, 0i64, false);
        while let Some(row) = rows.next().map_err(invalid)? {
            let path: String = row.get(0).map_err(invalid)?;
            if !valid_path(&path) || content_type(&path).is_none() {
                return Err(Refused::Invalid(format!(
                    "standalone page {id:?}: invalid file {path:?}"
                )));
            }
            count = count.saturating_add(1);
            size = size.saturating_add(row.get::<_, i64>(1).map_err(invalid)?);
            if count > MAX_FILES || size > MAX_BYTES as i64 {
                return Err(bad("file or byte limit exceeded"));
            }
            let data: Vec<u8> = read_data
                .query_row(params![id, path], |r| r.get(0))
                .map_err(invalid)?;
            index |= path == "index.html";
            insert.execute(params![id, path, data]).map_err(refused)?;
        }
        if !index {
            return Err(bad("missing index.html"));
        }
    }
    let orphan: bool = src.query_row(
        "SELECT EXISTS (SELECT 1 FROM standalone_files f LEFT JOIN standalone_pages p ON p.id = f.page_id WHERE p.id IS NULL)",
        [], |r| r.get(0)
    ).map_err(invalid)?;
    if orphan {
        return Err(Refused::Invalid("standalone file without a page".into()));
    }
    Ok(())
}

/// A question row as some version of serfa wrote it. The id and comment
/// rules of #46 are not applied: rows older than them restore as they are,
/// reachable as they were.
fn question_row(
    id: &str,
    schema: &str,
    created_at: &str,
    page: Option<&str>,
) -> std::result::Result<(), String> {
    // SQLite's own length() and GLOB stop at the first NUL: checked here.
    if id.is_empty() || id.contains('\0') {
        return Err("the id is empty or holds a NUL".into());
    }
    // A schema serfa can compile, tolerantly: what any version accepted
    // (Baptou's choice: a restore takes what a serfa may have written, so
    // that the .bak of an older base restores). Not the strict check of a
    // new question: a keyword of its own, older than that rule, passes; a
    // schema no version ever compiled ({"type": 12}) does not, or each
    // answer to it would fail.
    let value: serde_json::Value =
        serde_json::from_str(schema).map_err(|e| format!("the schema is not JSON: {e}"))?;
    // Costed before it compiles: a compilation is unbounded, and a few KiB
    // of $refs can take minutes and gigabytes (#58).
    let broken = |why: String| format!("the schema does not compile: {why}");
    let (cost, dangling) = crate::schema::cost(&value).map_err(broken)?;
    // Past the bound, possible before #58 set it: kept, not compiled; each
    // answer to it gets the verdict "not checked", as on the base in place.
    // A reference to nothing that nothing leads to compiles: 0.2.1 took some.
    if cost <= crate::schema::MAX_SCHEMA_COST {
        jsonschema::validator_for(&value)
            .map_err(|e| broken(dangling.unwrap_or_else(|| e.to_string())))?;
    }
    instant(created_at)?;
    match page {
        Some("") => Err("the page is empty".into()),
        Some(p) if p.len() > serfa_core::MAX_PAGE_BYTES => Err(format!(
            "the page is larger than {} bytes",
            serfa_core::MAX_PAGE_BYTES
        )),
        _ => Ok(()),
    }
}

/// The largest answer number a restored copy may hold.
const MAX_SEQ: i64 = (1 << 32) - 1;

/// An answer row as serfa writes it: its verdict and its errors agree.
fn answer_row(
    seq: i64,
    answer: Option<&str>,
    comment: &str,
    valid: i64,
    errors: &str,
    created_at: &str,
) -> std::result::Result<(), String> {
    // AUTOINCREMENT counts from 1, one by one, across all answers: no serfa
    // came near 2^32. A seq past the bound would leave the next answer no
    // number (SQLITE_FULL, at every answer until the next restore).
    if !(1..=MAX_SEQ).contains(&seq) {
        return Err(format!("its seq {seq} is not between 1 and {MAX_SEQ}"));
    }
    if let Some(answer) = answer {
        serde_json::from_str::<serde::de::IgnoredAny>(answer)
            .map_err(|e| format!("the answer is not JSON: {e}"))?;
    }
    if answer.is_none() && comment.is_empty() {
        return Err("neither an answer nor a comment".into());
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Flaw {
        path: String,
        message: String,
    }
    let errors: Vec<Flaw> = serde_json::from_str(errors)
        .map_err(|e| format!("errors is not a list of {{path, message}}: {e}"))?;
    match (valid, errors.is_empty()) {
        (1, true) | (0, false) => {}
        (0 | 1, _) => return Err("valid and errors disagree".into()),
        _ => return Err(format!("valid is {valid}, not 0 or 1")),
    }
    instant(created_at)
}

/// An RFC 3339 instant, as serfa's clock writes them.
fn instant(at: &str) -> std::result::Result<(), String> {
    at.parse::<jiff::Timestamp>()
        .map(drop)
        .map_err(|_| format!("{at:?} is not an RFC 3339 instant"))
}

/// How long after `earlier` the instant `later` comes, in milliseconds.
fn age_ms(earlier: &str, later: &str) -> std::result::Result<i64, String> {
    let ms = |at: &str| {
        at.parse::<jiff::Timestamp>()
            .map(jiff::Timestamp::as_millisecond)
            .map_err(|_| format!("{at:?} is not an RFC 3339 instant"))
    };
    Ok(ms(later)?.saturating_sub(ms(earlier)?))
}

fn counts(conn: &Connection) -> rusqlite::Result<Counts> {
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
}

/// Creates `path` empty, 0600: SQLite then writes into it, and nothing it
/// holds is ever open to other accounts.
fn private_empty(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

/// Removes the temporary files a serfa killed mid-dump or mid-restore left
/// in the base's folder: nobody else writes there.
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if ["dump", "restore", "clean", "bak"]
            .iter()
            .any(|what| name.starts_with(&format!(".serfa-{what}-")))
        {
            forget(&entry.path());
        }
    }
}

/// Removes a file of serfa's own, missing or not; a failure goes to the
/// log, and the next start sweeps what is left.
fn forget(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => crate::log!("cannot remove {}: {e:?}", path.display()),
    }
}

/// A file of the base's folder that does not outlive its use: `.<what>-<pid>-<n>`.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(dir: &Path, what: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(dir.join(format!(".serfa-{what}-{}-{n}.db", std::process::id())))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = self.0.clone().into_os_string();
            path.push(suffix);
            forget(Path::new(&path));
        }
    }
}

/// The remedy for a base this account cannot reach.
const RIGHTS: &str = "check that this account can read and write it and its folder";
/// The remedy for a base SQLite cannot read.
const DAMAGED: &str = "if it is damaged, move it aside or restore a copy";
/// The remedy for a base another program holds.
const LOCKED: &str = "another program holds it locked (a sqlite3 shell?): close it";
/// The remedy for a SQLite base that is not serfa's.
const FOREIGN: &str = "point -data at a serfa base, or move this file aside";
/// The remedy for a symbolic link where a file of the base should be.
const LINK: &str = "serfa does not follow symbolic links: point -data at the real file";

/// The error of a statement, with its remedy: a lock held by another
/// program is not damage.
fn failed(e: rusqlite::Error) -> (String, &'static str) {
    let remedy = match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => LOCKED,
        _ => DAMAGED,
    };
    (e.to_string(), remedy)
}

/// Reads the base without writing to it: readable, whole (`quick_check`),
/// of a version this serfa knows, with serfa's tables (an empty base is a
/// new one).
fn check(conn: &Connection) -> std::result::Result<(), (String, &'static str)> {
    conn.busy_timeout(BUSY_TIMEOUT).map_err(failed)?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(failed)?;
    if check != "ok" {
        return Err((format!("damaged base: {check}"), DAMAGED));
    }
    let version = version(conn)?;
    if version > SCHEMA_VERSION {
        return Err(newer(version));
    }
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .map_err(failed)?;
    if version == SCHEMA_VERSION || tables > 0 {
        for shape in [
            "SELECT id, schema, created_at, page FROM questions LIMIT 0",
            "SELECT seq, question_id, answer, comment, valid, errors, created_at FROM answers LIMIT 0",
        ] {
            conn.prepare(shape)
                .map_err(|e| (format!("not a serfa base: {e}"), FOREIGN))?;
        }
    }
    if version >= 2 {
        for shape in [
            "SELECT id, updated_at FROM standalone_pages LIMIT 0",
            "SELECT page_id, path, data FROM standalone_files LIMIT 0",
        ] {
            conn.prepare(shape)
                .map_err(|e| (format!("not a serfa base: {e}"), FOREIGN))?;
        }
    }
    if version >= 3 {
        conn.prepare("SELECT provenance FROM answers LIMIT 0")
            .map_err(|e| (format!("not a serfa base: {e}"), FOREIGN))?;
    }
    if version >= 4 {
        for shape in [
            "SELECT question_id, reason, superseded_by, comment, closed_at, provenance FROM closures LIMIT 0",
            "SELECT question_id, follows_id FROM follows LIMIT 0",
        ] {
            conn.prepare(shape)
                .map_err(|e| (format!("not a serfa base: {e}"), FOREIGN))?;
        }
    }
    if version >= 5 {
        for shape in [
            "SELECT reopened_at FROM questions LIMIT 0",
            "SELECT question_id, superseded_id FROM supersedes LIMIT 0",
        ] {
            conn.prepare(shape)
                .map_err(|e| (format!("not a serfa base: {e}"), FOREIGN))?;
        }
    }
    Ok(())
}

/// Why a base of a later `version` is refused, with its remedy.
fn newer(version: i64) -> (String, &'static str) {
    (
        format!("made by a newer serfa (schema {version}, this one knows {SCHEMA_VERSION})"),
        "upgrade serfa",
    )
}

fn version(conn: &Connection) -> std::result::Result<i64, (String, &'static str)> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(failed)
}

/// Makes a checked base durable on macOS (`fullfsync`), waits for a busy
/// base, and brings an older one to [`SCHEMA_VERSION`] in one transaction:
/// a migration cut short leaves the base as it was.
fn prepare(conn: &Connection) -> std::result::Result<(), (String, &'static str)> {
    conn.busy_timeout(BUSY_TIMEOUT).map_err(failed)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(failed)?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(failed)?;
    conn.pragma_update(None, "fullfsync", "ON")
        .map_err(failed)?;
    conn.pragma_update(None, "checkpoint_fullfsync", "ON")
        .map_err(failed)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(failed)?;
    let version = version(conn)?;
    if version < SCHEMA_VERSION {
        // Each ALTER runs once: only on a base older than its version.
        let mut steps = format!("{SCHEMA} {PAGES_SCHEMA}");
        if version < 3 {
            steps.push_str(ANSWER_PROVENANCE_SCHEMA);
        }
        if version < 4 {
            steps.push_str(CLOSURES_SCHEMA);
        }
        if version < 5 {
            steps.push_str(REOPENING_SCHEMA);
        }
        let migrate = || {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(&steps)?;
            if version < 6 {
                move_pages(&tx)?;
            }
            shorten_errors(&tx)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()
        };
        migrate().map_err(failed)?;
    }
    Ok(())
}

/// Schema 6: the stored pages call the addresses of contract v7.
fn move_pages(conn: &Connection) -> rusqlite::Result<()> {
    let rows: Vec<i64> = conn
        .prepare("SELECT rowid FROM questions WHERE page IS NOT NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut read = conn.prepare("SELECT page FROM questions WHERE rowid = ?1")?;
    let mut write = conn.prepare("UPDATE questions SET page = ?2 WHERE rowid = ?1")?;
    for row in rows {
        let page: String = read.query_row([row], |r| r.get(0))?;
        let moved = with_new_addresses(&page);
        if moved != page {
            write.execute(params![row, moved])?;
        }
    }
    Ok(())
}

/// Schema 7: the errors stored before they were bounded take the bounds of
/// the others.
fn shorten_errors(conn: &Connection) -> rusqlite::Result<()> {
    // A list no longer than one text holds nothing to shorten.
    let rows: Vec<i64> = conn
        .prepare("SELECT seq FROM answers WHERE octet_length(errors) > ?1")?
        .query_map([MAX_ERROR_TEXT as i64], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut read = conn.prepare("SELECT errors FROM answers WHERE seq = ?1")?;
    let mut write = conn.prepare("UPDATE answers SET errors = ?2 WHERE seq = ?1")?;
    for row in rows {
        let errors: String = read.query_row([row], |r| r.get(0))?;
        let bounded = within_bounds(&decode_errors(&errors));
        // An unreadable list reads as empty: left as it is.
        if bounded != "[]" && bounded != errors {
            write.execute(params![row, bounded])?;
        }
    }
    Ok(())
}

/// Moves a page made before contract v7 to its addresses: in its scripts,
/// `/questions/`, written as text or as a regular expression, becomes
/// `/forms/`. What the page says outside its scripts stays, and so does the
/// address of another site, such as `https://stackoverflow.com/questions/1`.
pub(crate) fn with_new_addresses(page: &str) -> String {
    // Lowering ASCII keeps every length: both are cut at the same places.
    let lower = page.to_ascii_lowercase();
    let (mut rest, mut lower) = (page, lower.as_str());
    let mut out = String::with_capacity(page.len());
    while !rest.is_empty() {
        for (next, in_script) in [("<script", false), ("</script", true)] {
            let at = lower.find(next).unwrap_or(lower.len());
            let (part, after) = rest.split_at(at);
            if in_script {
                let part = move_address(part, "/questions/", "/forms/");
                out.push_str(&move_address(&part, r"\/questions\/", r"\/forms\/"));
            } else {
                out.push_str(part);
            }
            (rest, lower) = (after, lower.split_at(at).1);
        }
    }
    out
}

/// `text` with `old` replaced by `new`, except after a host or a folder.
fn move_address(text: &str, old: &str, new: &str) -> String {
    let mut parts = text.split(old);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let inside = out.ends_with(|c: char| c.is_alphanumeric() || "-_.".contains(c));
        out.push_str(if inside { old } else { new });
        out.push_str(part);
    }
    out
}

/// The lock file beside the base, locked for the life of the process.
fn lock(path: &Path) -> Result<File> {
    let name = beside(path, ".lock");
    let file = create_private(&name)
        .and_then(|f| restrict(&name).map(|()| f))
        .map_err(|e| unavailable(path, &e, RIGHTS))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(unavailable(
            path,
            &"another serfa uses this base",
            "stop it, or give this one another -data",
        )),
        Err(TryLockError::Error(e)) => Err(unavailable(path, &e, RIGHTS)),
    }
}

/// `path` with `suffix` appended to its file name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Opens `path` for writing, creating it in 0600 if it is missing. A
/// symbolic link is refused, dangling or not (`O_NOFOLLOW`).
fn create_private(path: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// Fails if `path` is a symbolic link: serfa would act on its target,
/// and two links to one base would each get their own lock.
fn not_a_link(path: &Path, suffix: &str) -> Result<()> {
    let remedy = if suffix.is_empty() {
        LINK
    } else {
        "serfa does not follow symbolic links: replace it with the file, or delete it while no serfa runs"
    };
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(Error::Unavailable(format!(
            "{}: is a symbolic link; {remedy}, then restart serfa ({SERVICE} restart serfa)",
            path.display()
        ))),
        _ => Ok(()),
    }
}

/// Fails if the base has another name (a hard link): the lock is taken on
/// a name, so a serfa on each name would both write, each to its own -wal.
fn one_name(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.nlink() > 1 => Err(unavailable(
            path,
            &format!("has {} names (hard links)", m.nlink()),
            "keep one: a serfa on each name would both write to it",
        )),
        _ => Ok(()),
    }
}

/// Takes group and other rights off a file, if it exists.
fn restrict(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.permissions().mode() & 0o077 != 0 => {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A base serfa cannot serve: what, why, and what to do. A degraded serfa
/// stays so until it restarts.
fn unavailable(path: &Path, why: &dyn std::fmt::Display, remedy: &str) -> Error {
    Error::Unavailable(format!(
        "{}: {why}; {remedy}, then restart serfa ({SERVICE} restart serfa)",
        path.display()
    ))
}

/// A busy or full base is worth a retry later; anything else is a fault.
fn db(e: rusqlite::Error) -> Error {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked, DiskFull};
    match e.sqlite_error_code() {
        Some(DatabaseBusy | DatabaseLocked | DiskFull) => Error::Unavailable(e.to_string()),
        _ => Error::Store(e.to_string()),
    }
}

fn encode_errors(errors: &[SchemaError]) -> String {
    let list: Vec<_> = errors
        .iter()
        .map(|e| serde_json::json!({"path": e.path, "message": e.message}))
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// A stored list of errors, within the bounds of a new one.
fn within_bounds(errors: &[SchemaError]) -> String {
    let mut list = ErrorList::new();
    for e in errors {
        if !list.push(&e.path, &e.message) {
            break;
        }
    }
    encode_errors(&list.into_errors())
}

fn decode_errors(text: &str) -> Vec<SchemaError> {
    let list: Vec<serde_json::Value> = serde_json::from_str(text).unwrap_or_default();
    list.iter()
        .map(|e| SchemaError {
            path: e["path"].as_str().unwrap_or_default().to_owned(),
            message: e["message"].as_str().unwrap_or_default().to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full disk or quota is worth a retry (503); anything else is a fault.
    #[test]
    fn no_room_is_unavailable() {
        use std::io::{Error as Io, ErrorKind};
        for full in [
            Io::from(ErrorKind::StorageFull),
            Io::from(ErrorKind::QuotaExceeded),
            Io::from_raw_os_error(libc::ENOSPC),
            Io::from_raw_os_error(libc::EDQUOT),
        ] {
            assert!(no_room(&full), "{full:?}");
            assert!(matches!(io_refused(full), Refused::Unavailable(_)));
        }
        let denied = Io::from(ErrorKind::PermissionDenied);
        assert!(!no_room(&denied));
        assert!(matches!(io_error(denied), Error::Store(_)));
        assert!(matches!(
            io_error(Io::from_raw_os_error(libc::ENOSPC)),
            Error::Unavailable(_)
        ));
    }
    use rusqlite::ffi;

    #[test]
    fn a_busy_or_full_base_is_unavailable_the_rest_a_fault() {
        let failure = |code| rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
        for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED, ffi::SQLITE_FULL] {
            assert!(matches!(db(failure(code)), Error::Unavailable(_)), "{code}");
        }
        for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_CONSTRAINT] {
            assert!(matches!(db(failure(code)), Error::Store(_)), "{code}");
        }
    }

    /// A store in a folder of its own, removed with it.
    fn a_store() -> (tempfile::TempDir, SqliteStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(&dir.path().join("serfa.db")).unwrap();
        let created_at = Timestamp("2026-11-29T10:00:00Z".into());
        let question = Question {
            id: "q".into(),
            schema: Json("{}".into()),
            created_at: created_at.clone(),
            answers: Vec::new(),
            has_page: false,
            closure: None,
            links: Vec::new(),
            reopened_at: None,
        };
        let closure = Closure {
            reason: Reason::Cancelled,
            comment: String::new(),
            closed_at: created_at,
            provenance: ClosureProvenance::AccountToken,
        };
        store
            .insert_question(&question, &Links::default(), &closure)
            .unwrap();
        (dir, store)
    }

    /// A file open to others is closed to its owner, one that is not there
    /// is nothing to close, and rights serfa cannot read are an error: it
    /// must not serve a base others may read as if it were closed.
    #[test]
    fn a_file_is_closed_to_others_or_the_error_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        restrict(&file).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        restrict(&dir.path().join("missing")).unwrap();
        // A name under a file: neither there, nor missing.
        let unreadable = restrict(&file.join("under")).unwrap_err();
        assert_eq!(unreadable.kind(), std::io::ErrorKind::NotADirectory);
    }

    /// The files a killed serfa leaves beside its base hold content too:
    /// those open to others are closed when it starts again. They are not
    /// empty here: SQLite itself closes an empty one.
    #[test]
    fn the_files_left_beside_a_base_are_closed_to_others() {
        let (dir, _running) = a_store();
        let killed = tempfile::tempdir().unwrap();
        let base = killed.path().join("serfa.db");
        for suffix in ["", "-wal", "-shm", ".lock"] {
            let file = beside(&base, suffix);
            std::fs::copy(beside(&dir.path().join("serfa.db"), suffix), &file).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert!(std::fs::metadata(beside(&base, "-wal")).unwrap().len() > 0);
        let store = SqliteStore::open(&base).unwrap();
        assert!(store.question("q").unwrap().is_some());
        for suffix in ["", "-wal", "-shm", ".lock"] {
            let file = beside(&base, suffix);
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", file.display());
        }
    }

    /// The `Store` contract: an answer is kept with its question; one for
    /// a question that does not exist is `NotFound`.
    #[test]
    fn an_answer_is_kept_with_its_question() {
        let (_dir, store) = a_store();
        let answer = Answer {
            answer: None,
            comment: "kept".into(),
            valid: true,
            errors: Vec::new(),
            created_at: Timestamp("2026-11-29T10:01:00Z".into()),
            provenance: AnswerProvenance::Unknown,
        };
        store.append_answer("q", &answer).unwrap();
        let answers = store.question("q").unwrap().unwrap().answers;
        let comments: Vec<_> = answers.iter().map(|a| a.comment.as_str()).collect();
        assert_eq!(comments, ["kept"]);
        assert!(matches!(
            store.append_answer("missing", &answer),
            Err(Error::NotFound)
        ));
    }

    /// What was stored before the bounds takes them once, when a base opens
    /// or a copy restores; the rest of the row stays, and so does a list
    /// within them.
    #[test]
    fn stored_errors_take_the_bounds() {
        let (dir, store) = a_store();
        let error = |path: String, message: String| SchemaError { path, message };
        let long = error(
            format!("/{}/end", "n".repeat(50_000)),
            "m".repeat(50_000) + " is wrong",
        );
        let within = vec![error("/a".into(), "x".repeat(MAX_ERROR_TEXT))];
        for errors in [vec![long; 60], within.clone()] {
            let mut answer = an_answer(
                AnswerProvenance::QuestionKey,
                "kept".into(),
                "2026-11-29T10:01:00Z",
            );
            (answer.answer, answer.valid, answer.errors) =
                (Some(Json("[ 1 ]".into())), false, errors);
            store.append_answer("q", &answer).unwrap();
        }
        // As an earlier serfa left it, a page of contract v7 included.
        let page = "<script>'/questions/'</script>";
        store.set_page("q", page).unwrap();
        store.conn().pragma_update(None, "user_version", 6).unwrap();
        let path = dir.path().join("serfa.db");
        let copy = dir.path().join("copy.db");
        store
            .conn()
            .execute("VACUUM INTO ?1", [copy.to_string_lossy()])
            .unwrap();
        drop(store);

        let bounded = |store: &SqliteStore| {
            let answers = store.question("q").unwrap().unwrap().answers;
            assert_eq!(answers[1].errors, within);
            let old = &answers[0];
            assert_eq!(
                (old.answer.clone(), old.comment.as_str(), old.valid),
                (Some(Json("[ 1 ]".into())), "kept", false)
            );
            assert!(old.errors[0].path.starts_with("/nn") && old.errors[0].path.ends_with("/end"));
            assert!(old.errors[0].message.ends_with(" is wrong"));
            assert!(
                old.errors
                    .last()
                    .unwrap()
                    .message
                    .starts_with("more errors are not listed")
            );
            let size: i64 = store
                .conn()
                .query_row("SELECT max(octet_length(errors)) FROM answers", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert!(size <= crate::bounds::MAX_ERRORS_BYTES as i64, "{size}");
            assert_eq!(version(&store.conn()).unwrap(), SCHEMA_VERSION);
            assert_eq!(store.page("q").unwrap().as_deref(), Some(page));
        };
        let store = SqliteStore::open(&path).unwrap();
        bounded(&store);
        store.restore(&copy, || ()).unwrap();
        bounded(&store);
        // A copy of this version, edited by hand.
        let edited = Connection::open(&copy).unwrap();
        edited
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        drop(edited);
        store.restore(&copy, || ()).unwrap();
        bounded(&store);
    }

    /// A list serfa cannot read has nothing to shorten: the migration leaves
    /// it, rather than an answer that breaks its schema for no reason.
    #[test]
    fn an_unreadable_list_of_errors_stays() {
        let (dir, store) = a_store();
        let answer = an_answer(
            AnswerProvenance::QuestionKey,
            "kept".into(),
            "2026-11-29T10:01:00Z",
        );
        store.append_answer("q", &answer).unwrap();
        let unreadable = "?".repeat(MAX_ERROR_TEXT + 1);
        store
            .conn()
            .execute("UPDATE answers SET errors = ?1, valid = 0", [&unreadable])
            .unwrap();
        store.conn().pragma_update(None, "user_version", 6).unwrap();
        drop(store);
        let store = SqliteStore::open(&dir.path().join("serfa.db")).unwrap();
        let kept: String = store
            .conn()
            .query_row("SELECT errors FROM answers", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, unreadable);
    }

    fn an_answer(provenance: AnswerProvenance, comment: String, at: &str) -> Answer {
        Answer {
            answer: None,
            comment,
            valid: true,
            errors: Vec::new(),
            created_at: Timestamp(at.into()),
            provenance,
        }
    }

    /// The size a link may fill counts what each of its answers takes in the
    /// base: value, comment and schema errors, in bytes. The answer that
    /// reaches the limit passes, one more byte does not; what came another
    /// way does not count.
    #[test]
    fn a_link_fills_its_bytes_and_no_more() {
        use AnswerProvenance::{AccountToken, QuestionKey, Unknown};
        let (_dir, store) = a_store();
        let max = serfa_core::MAX_LINK_BYTES as usize;
        let at = "2026-11-29T10:01:00Z";
        // Not counted: more than the limit by the token, and of unknown origin.
        for other in [AccountToken, Unknown] {
            let big = an_answer(other, "x".repeat(max + 1), at);
            store.append_answer("q", &big).unwrap();
        }
        let flagged = Answer {
            // Two bytes each: characters are not what fills a disk.
            answer: Some(Json("\"éé\"".into())),
            valid: false,
            errors: vec![SchemaError {
                path: "/a".into(),
                message: "no".into(),
            }],
            ..an_answer(QuestionKey, "é".into(), at)
        };
        store.append_answer("q", &flagged).unwrap();
        let taken = 6 + 2 + r#"[{"path":"/a","message":"no"}]"#.len();
        // An answer without a flaw keeps an empty list: two bytes.
        let room = max - taken - 2;
        let send = |n: usize| store.append_answer("q", &an_answer(QuestionKey, "x".repeat(n), at));
        assert_eq!(send(room + 1), Err(Error::TooManyBytes));
        assert_eq!(send(room), Ok(()));
        assert_eq!(send(1), Err(Error::TooManyBytes));
        let token = an_answer(AccountToken, "still open".into(), at);
        assert_eq!(store.append_answer("q", &token), Ok(()));
    }

    /// The minute slides: the 31st answer waits until the first of the last
    /// thirty is a minute old, to the millisecond, and a refusal does not
    /// push it back. A clock set back does not lock the form.
    #[test]
    fn a_link_sends_thirty_answers_a_minute() {
        use AnswerProvenance::{AccountToken, QuestionKey, Unknown};
        let (_dir, store) = a_store();
        let send = |from, at: &str| store.append_answer("q", &an_answer(from, "x".into(), at));
        for second in 0..30 {
            let at = format!("2026-11-29T10:00:{second:02}.5Z");
            assert_eq!(send(QuestionKey, &at), Ok(()), "{at}");
            for other in [AccountToken, Unknown] {
                assert_eq!(send(other, &at), Ok(()), "{at}");
            }
        }
        let too_fast = |retry_after| Err(Error::TooFast { retry_after });
        assert_eq!(send(QuestionKey, "2026-11-29T10:00:30Z"), too_fast(31));
        assert_eq!(send(QuestionKey, "2026-11-29T10:01:00.499Z"), too_fast(1));
        assert_eq!(send(QuestionKey, "2026-11-29T10:01:00.5Z"), Ok(()));
        // The second of the thirty is now the one to wait for.
        assert_eq!(send(QuestionKey, "2026-11-29T10:01:00.6Z"), too_fast(1));
        assert_eq!(send(AccountToken, "2026-11-29T10:01:00.6Z"), Ok(()));
        assert_eq!(send(QuestionKey, "2026-11-29T08:00:00Z"), Ok(()));
    }

    /// A restore ends, and leaves its `.bak`. Bounded:
    /// a restore that never ends fails here, in the first test binary.
    #[test]
    fn a_restore_ends_with_its_backup() {
        let (dir, store) = a_store();
        let copy = dir.path().join("copy.db");
        std::io::copy(
            &mut store.dump().unwrap(),
            &mut File::create(&copy).unwrap(),
        )
        .unwrap();
        let (done, ended) = std::sync::mpsc::channel();
        let restoring = store.clone();
        std::thread::spawn(move || {
            done.send(restoring.restore(&copy, || {}).map(|r| r.backup))
                .unwrap();
        });
        let backup = ended
            .recv_timeout(Duration::from_secs(10))
            .expect("the restore ends")
            .unwrap();
        assert!(backup.exists(), "{}", backup.display());
    }
}
