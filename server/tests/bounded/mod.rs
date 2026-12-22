//! Bounded waits on a child process (CODING_STANDARDS.md): past its bound,
//! the child is killed and the test fails, instead of holding the CI until
//! the job's timeout.

use std::io::Read;
use std::process::{Child, ExitStatus, Output};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Room for a debug build on a loaded runner.
pub const LIMIT: Duration = Duration::from_secs(60);

/// The exit status of `child` within `limit`.
pub fn status(child: &mut Child, limit: Duration) -> ExitStatus {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the child still runs after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What `wait_with_output` gives, within `limit`: the pipes are read while
/// the child runs, so a full pipe cannot stop it.
pub fn output(mut child: Child, limit: Duration) -> Output {
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = status(&mut child, limit);
    let read = |pipe: mpsc::Receiver<Vec<u8>>| {
        pipe.recv_timeout(limit)
            .expect("a pipe not read to its end: still open, or unreadable")
    };
    Output {
        status,
        stdout: read(stdout),
        stderr: read(stderr),
    }
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (send, bytes) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut buf).unwrap();
        }
        let _ = send.send(buf);
    });
    bytes
}
