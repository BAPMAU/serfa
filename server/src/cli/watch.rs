//! `serfa watch`: the answers of a question as they come, one line each,
//! read from `GET /forms/{id}/events` (Server-Sent Events).

use jiff::tz::TimeZone;
use tokio::signal::unix::{SignalKind, signal};

use super::client::{Client, Failure, parse_body};
use super::{out, text};
use crate::bounds::MAX_ERRORS_BYTES;
use crate::http::MAX_ANSWER_BODY;

/// A closure is the last line on stdout, not an error.
pub const CLOSED: i32 = 8;

/// Each invocation waits once. The caller carries the cycle number across
/// calls, independently of the cursor into the stored answers.
#[derive(Debug, PartialEq)]
pub struct Cycle {
    number: u64,
    interval: u64,
    remaining: u64,
}

impl Cycle {
    const BUDGET: u64 = 12 * 60 * 60;

    pub(super) fn parse(number: &str, interval: Option<&str>) -> Result<Self, &'static str> {
        let interval = interval
            .unwrap_or("3300")
            .parse::<u64>()
            .ok()
            .filter(|s| (60..=Self::BUDGET).contains(s))
            .ok_or("--interval-seconds must be between 60 and 43200")?;
        let number = number
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=Self::BUDGET.div_ceil(interval)).contains(n))
            .ok_or("--cycle must start at 1 and fit within 12 hours")?;
        let elapsed = number.saturating_sub(1).saturating_mul(interval);
        Ok(Self {
            number,
            interval,
            remaining: Self::BUDGET.saturating_sub(elapsed),
        })
    }

    fn duration(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.remaining.min(self.interval))
    }

    fn checkpoint(
        &self,
        id: &str,
        after: usize,
        waiting: bool,
    ) -> Result<serde_json::Value, Failure> {
        // Never report silence during a status check or partial replay.
        if !waiting {
            return Err(Failure::unreachable(format!(
                "timed out checking the closure of {}",
                text::visible(id, false)
            )));
        }
        let more = self.remaining > self.interval;
        Ok(serde_json::json!({
            "watch": if more { "waiting" } else { "expired" },
            "id": id, "after": after, "cycle": self.number,
            "interval_seconds": self.interval,
            "next_cycle": more.then(|| self.number.saturating_add(1))
        }))
    }
}

/// A cycle ends on the first answer to an open question or its deadline.
/// Both modes stop on closure ([`CLOSED`]), `SIGTERM` or a closed pipe (0),
/// `Ctrl-C` (130) or disconnect (6).
pub async fn run(
    client: &Client,
    id: &str,
    after: usize,
    json: bool,
    cycle: Option<Cycle>,
) -> Result<(), Failure> {
    let mut waiting = cycle.is_some();
    let follow = follow(client, id, after, json, &mut waiting);
    let Some(cycle) = cycle else {
        return follow.await;
    };
    // One deadline for the entire stream, including SSE keep-alive comments.
    match tokio::time::timeout(cycle.duration(), follow).await {
        Ok(result) => result,
        Err(_) => out(&text::json_safe(
            &cycle.checkpoint(id, after, waiting)?.to_string(),
        )),
    }
}

async fn follow(
    client: &Client,
    id: &str,
    after: usize,
    json: bool,
    waiting: &mut bool,
) -> Result<(), Failure> {
    let mut stream = client.events(id, after).await?;
    leave_when_nobody_reads();
    end_on_signal()?;
    let tz = TimeZone::system();
    let mut events = Events::default();
    let closed = |why: Option<Failure>| {
        let mut message = format!("serfa closed the stream of {id}");
        if let Some(why) = why {
            message.push_str(&format!(": {}", why.message()));
        }
        Failure::unreachable(text::visible(&message, false))
    };
    loop {
        // Stopped or gone, the server closed the stream either way.
        let chunk = match stream.next().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => return Err(closed(None)),
            Err(why) => return Err(closed(Some(why))),
        };
        for (position, data) in events.push(&chunk)? {
            if json {
                // Valid JSON holds no raw newline but between its tokens:
                // a data on several lines goes out on one.
                let data = super::client::check_body(data)?.replace('\n', " ");
                if *waiting {
                    *waiting = false;
                    // A closed question replays answers before its final
                    // event, which can be several chunks away. Check once
                    // before deciding whether to drain the stream.
                    #[derive(serde::Deserialize)]
                    struct State {
                        closure: Option<serde::de::IgnoredAny>,
                    }
                    let body = client.get(&super::client::question_path(id, "")).await?;
                    if parse_body::<State>(&body)?.closure.is_none() {
                        return out(&text::json_safe(&data));
                    }
                }
                out(&text::json_safe(&data))?;
            } else {
                out(&text::watched(
                    &position,
                    &parse_body::<text::Answer>(&data)?,
                    &tz,
                ))?;
            }
        }
        // The last event of a stream: its answers came before it.
        if let Some(data) = events.closed.take() {
            if json {
                let data = super::client::check_body(data)?.replace('\n', " ");
                out(&text::json_safe(&data))?;
            } else {
                let closed = parse_body::<text::Closed>(&data)?;
                out(&text::closed(&closed.closure, &tz))?;
            }
            std::process::exit(CLOSED);
        }
    }
}

/// `SIGTERM` ends the watch with `0`, `Ctrl-C` with `130`, from a task of
/// their own: the loop may sit in a write to a full pipe, where it would
/// never see them. `_exit`, because the blocked writer holds the standard
/// output that `exit` would flush.
fn end_on_signal() -> Result<(), Failure> {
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
    tokio::spawn(async move {
        let code = tokio::select! {
            _ = interrupt.recv() => 130,
            _ = terminate.recv() => 0,
        };
        // SAFETY: ends the process at once; nothing is left to clean up.
        unsafe { libc::_exit(code) }
    });
    Ok(())
}

/// `serfa watch … | head -n 1` must end once `head` has its line, not at
/// the next answer, which may never come: a thread polls the standard
/// output and leaves when its reader is gone (`POLLHUP` on macOS, `POLLERR`
/// on Linux).
fn leave_when_nobody_reads() {
    std::thread::spawn(|| {
        loop {
            let mut fd = libc::pollfd {
                fd: libc::STDOUT_FILENO,
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: one valid pollfd, no timeout.
            let ready = unsafe { libc::poll(&mut fd, 1, 0) };
            if ready > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                std::process::exit(0);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
}

/// The largest event the CLI holds. Past it, the stream is not serfa's
/// (another process on the port), and the watch stops.
const MAX_EVENT: usize = 8 << 20;

/// Every answer serfa takes fits: the stream writes each line break of its
/// JSON as `\n` and `data: `, seven bytes for one; then come its errors, and
/// a KiB for the rest (its instant, its provenance, the names of its fields).
const _: () = assert!(7 * MAX_ANSWER_BODY + MAX_ERRORS_BYTES + 1024 <= MAX_EVENT);

/// Server-Sent Events, cut into events as the bytes come. Lines may end in
/// `\n`, `\r\n` or `\r`, as SSE allows: all become `\n`. An answer is an
/// event without a name; the `closed` event is kept aside, and an event of
/// another name is skipped, as `EventSource.onmessage` does.
#[derive(Default)]
struct Events {
    /// The data of the `closed` event, once it came.
    closed: Option<String>,
    pending: Vec<u8>,
    /// How far `pending` was searched for the end of an event already.
    searched: usize,
    /// The last byte was a `\r`: a `\n` right after belongs to it.
    after_cr: bool,
}

impl Events {
    /// Each complete event of the stream so far: its `id` (the answer's
    /// position) and its `data`.
    fn push(&mut self, bytes: &[u8]) -> Result<Vec<(String, String)>, Failure> {
        for &b in bytes {
            if std::mem::take(&mut self.after_cr) && b == b'\n' {
                continue;
            }
            self.after_cr = b == b'\r';
            self.pending.push(if b == b'\r' { b'\n' } else { b });
        }
        let mut events = Vec::new();
        loop {
            // Resume where the last search stopped: one byte back, in case
            // the separator straddles two chunks.
            let from = self.searched.saturating_sub(1);
            let Some(at) = find(self.pending.get(from..).unwrap_or_default(), b"\n\n") else {
                self.searched = self.pending.len();
                break;
            };
            // Found in pending[from..]: the end is within pending.
            let end = from.saturating_add(at).saturating_add(2);
            let block: Vec<u8> = self.pending.drain(..end).collect();
            self.searched = 0;
            let block = String::from_utf8_lossy(&block);
            let (mut id, mut name, mut data) = (String::new(), "", Vec::new());
            for line in block.lines() {
                let (field, value) = line.split_once(':').unwrap_or((line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "id" => id = value.to_owned(),
                    "event" => name = value,
                    "data" => data.push(value),
                    _ => {}
                }
            }
            match name {
                _ if data.is_empty() => {}
                "" | "message" => events.push((id, data.join("\n"))),
                "closed" => self.closed = Some(data.join("\n")),
                _ => {}
            }
        }
        if self.pending.len() > MAX_EVENT {
            return Err(super::client::unexpected(&format!(
                "an event larger than {MAX_EVENT} bytes"
            )));
        }
        Ok(events)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_and_cycle_limits_are_inclusive() {
        for (interval, last) in [("60", 720), ("3300", 14), ("43200", 1)] {
            let first = Cycle::parse("1", Some(interval)).unwrap();
            assert_eq!(first.duration().as_secs(), interval.parse::<u64>().unwrap());
            assert!(Cycle::parse("0", Some(interval)).is_err());
            assert!(Cycle::parse(&last.to_string(), Some(interval)).is_ok());
            assert!(Cycle::parse(&(last + 1).to_string(), Some(interval)).is_err());
        }
        for interval in ["59", "43201"] {
            assert!(Cycle::parse("1", Some(interval)).is_err());
        }
    }

    #[test]
    fn silence_preserves_the_cursor_and_stops_after_twelve_hours() {
        let first = Cycle::parse("1", None).unwrap();
        assert_eq!(first.duration().as_secs(), 55 * 60);
        assert_eq!(first.checkpoint("logo", 3, false).unwrap_err().exit(), 6);
        assert_eq!(
            first.checkpoint("logo", 3, true).unwrap(),
            serde_json::json!({
                "watch": "waiting", "id": "logo", "after": 3, "cycle": 1,
                "interval_seconds": 3300, "next_cycle": 2
            })
        );
        let last = Cycle::parse("14", None).unwrap();
        assert_eq!(last.duration().as_secs(), 5 * 60);
        assert_eq!(
            last.checkpoint("logo", 3, true).unwrap()["watch"],
            "expired"
        );
        assert!(Cycle::parse("15", None).is_err());
        let exact = Cycle::parse("24", Some("1800")).unwrap();
        assert_eq!(
            exact.checkpoint("q", 0, true).unwrap()["next_cycle"],
            serde_json::Value::Null
        );
        assert!(Cycle::parse("25", Some("1800")).is_err());
    }

    #[test]
    fn events_are_cut_as_the_bytes_come() {
        let mut events = Events::default();
        assert!(events.push(b"id: 1\ndata: {\"a\"").unwrap().is_empty());
        assert_eq!(
            events
                .push(b":1}\n\n: keep-alive\n\nid: 2\ndata: {}\n\nid: 3")
                .unwrap(),
            [("1".into(), "{\"a\":1}".into()), ("2".into(), "{}".into())]
        );
        assert_eq!(
            events.push(b"\ndata: x\ndata: y\n\n").unwrap(),
            [("3".into(), "x\ny".into())]
        );
    }

    #[test]
    fn crlf_and_cr_end_lines_too() {
        let mut events = Events::default();
        // A \r\n split across two chunks, then \r alone.
        assert!(events.push(b"id: 1\r").unwrap().is_empty());
        assert_eq!(
            events
                .push(b"\ndata: {}\r\n\r\nid: 2\rdata: []\r\r")
                .unwrap(),
            [("1".into(), "{}".into()), ("2".into(), "[]".into())]
        );
    }

    #[test]
    fn every_chunk_boundary_preserves_events() {
        let lines = [
            "id: 1",
            "data: été",
            "data: suite",
            "",
            ": keep-alive",
            "",
            "id: 2",
            "data: fin",
            "",
            "",
        ];
        let expected = vec![
            ("1".to_owned(), "été\nsuite".to_owned()),
            ("2".to_owned(), "fin".to_owned()),
        ];
        for ending in ["\n", "\r", "\r\n"] {
            let wire = lines.join(ending);
            let bytes = wire.as_bytes();
            assert_eq!(Events::default().push(bytes).unwrap(), expected);
            for cut in 0..=bytes.len() {
                let mut decoder = Events::default();
                let mut events = decoder.push(&bytes[..cut]).unwrap();
                events.extend(decoder.push(&bytes[cut..]).unwrap());
                assert_eq!(events, expected, "{ending:?}, split at {cut}");
            }
            let mut decoder = Events::default();
            let mut events = Vec::new();
            for byte in bytes.chunks(1) {
                events.extend(decoder.push(byte).unwrap());
            }
            assert_eq!(events, expected);
        }
    }

    #[test]
    fn the_closed_event_is_kept_aside() {
        let mut events = Events::default();
        let wire = b"id: 1\ndata: {}\n\nevent: other\ndata: x\n\nevent: closed\ndata: {\"closure\":\r\ndata: {}}\n\n";
        assert_eq!(events.push(wire).unwrap(), [("1".into(), "{}".into())]);
        assert_eq!(events.closed.as_deref(), Some("{\"closure\":\n{}}"));
    }

    #[test]
    fn an_event_past_the_bound_stops_the_watch() {
        let mut events = Events::default();
        let chunk = vec![b'x'; 1 << 20];
        for _ in 0..8 {
            assert!(events.push(&chunk).is_ok());
        }
        assert_eq!(events.push(b"x").unwrap_err().exit(), 1);
    }
}
