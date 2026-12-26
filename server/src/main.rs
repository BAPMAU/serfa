//! serfa: a tiny server where an agent asks questions (id + JSON Schema) and
//! a person answers them on a page. `serfa` alone runs it; the other
//! commands are its command line (`docs/cli.md`).

// #11: no panic outside tests. An exception is written where it is, with
// its reason (#[allow(..., reason = "...")]).
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::arithmetic_side_effects,
        clippy::let_underscore_must_use
    )
)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serfa::cli::Invocation;
use serfa::public::PublicUrl;

#[tokio::main]
async fn main() {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let parsed = serfa::cli::args(std::env::args_os().skip(1))
        .and_then(|args| serfa::cli::parse(args, std::env::var("SERFA_ADDR").ok(), home.clone()));
    let code = match parsed {
        Ok(Invocation::Serve { addr, data, public }) => {
            prepare();
            serve(&addr, &data, &home, public, serfa::cli::resolve).await
        }
        Ok(Invocation::Print(text)) => {
            println!("{text}");
            0
        }
        Ok(Invocation::Command(command)) => command.run().await,
        Err(failure) => failure.report(),
    };
    std::process::exit(code.into())
}

/// What the server sets for its process before serving; not in `serve`,
/// which a test calls (#114).
fn prepare() {
    // The log of brew services is created open to every account (#17).
    serfa::log::close();
    // A panic's message goes through the log too: counted against its
    // bound, and never in the middle of another line.
    std::panic::set_hook(Box::new(|info| serfa::log!("{info}")));
}

/// `resolve` names what `addr` resolves to: a test gives a `localhost` that
/// `/etc/hosts` sends elsewhere (#112).
async fn serve(
    addr: &str,
    data: &std::path::Path,
    home: &std::path::Path,
    public: Option<PublicUrl>,
    resolve: impl AsyncFnOnce(&str) -> std::io::Result<Vec<std::net::SocketAddr>>,
) -> u8 {
    if data == home.join(".serfa").join("serfa.db") {
        // The POC created ~/.serfa readable by every account: close it.
        // A folder that does not exist yet is created in 0700 by the store.
        let dir = home.join(".serfa");
        match std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                serfa::log!("serfa: cannot close {} to 0700: {e}", dir.display())
            }
            _ => {}
        }
    }
    let (public, from) = match public {
        Some(public) => (Some(public), "--public-url".to_owned()),
        None => match serfa::public::kept(data) {
            Ok(kept) => (kept, serfa::public::file(data).display().to_string()),
            Err(why) => return fail(&why),
        },
    };
    // Listen first: a wrong address creates no base.
    let addrs = match serfa::cli::listen_addrs(addr, resolve).await {
        Ok(addrs) => addrs,
        Err(e) => return fail(&format!("cannot listen on {addr}: {e}")),
    };
    let listener = match tokio::net::TcpListener::bind(addrs.as_slice()).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            return fail(&format!(
                "cannot listen on {addr}: {e} (another serfa, or another program, on this port?)"
            ));
        }
        Err(e) => return fail(&format!("cannot listen on {addr}: {e}")),
    };
    let mut app = serfa::App::open(data);
    app.public = public;
    serfa::log!(
        "serfa {} listening on http://{addr} (data in {})",
        serfa::VERSION,
        data.display()
    );
    if let Some(public) = &app.public {
        serfa::log!("serfa links start with {} (from {from})", public.origin());
    }
    let stopping = app.stopping.clone();
    let server = axum::serve(listener, app.service()).with_graceful_shutdown(async move {
        stop_signal().await;
        serfa::log!("serfa stopping: no new connection; events streams end");
        stopping.cancel();
    });
    // The requests still running get a few seconds, one held open by a
    // client included; then serfa goes, its last writes done or
    // rolled back by SQLite.
    let grace = async {
        app.stopping.cancelled().await;
        tokio::time::sleep(GRACE).await;
    };
    tokio::select! {
        served = server => match served {
            Ok(()) => 0,
            Err(e) => fail(&e.to_string()),
        },
        () = grace => {
            serfa::log!("serfa stopped after {GRACE:?}, with requests still open");
            0
        }
    }
}

/// How long a stopping serfa waits for the requests still running.
const GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// `SIGTERM` (`brew services stop`, launchd) or `Ctrl-C`. A handler that
/// cannot be set says so and waits for the other: never a stop at once.
async fn stop_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let terminate = async {
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(e) => {
                serfa::log!("serfa: cannot catch SIGTERM: {e}");
                std::future::pending::<()>().await;
            }
        }
    };
    let interrupt = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            serfa::log!("serfa: cannot catch Ctrl-C: {e}");
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = terminate => {}
        () = interrupt => {}
    }
}

/// The server stops: `serfa: <msg>`, the form of the CLI's errors (#112).
fn fail(msg: &str) -> u8 {
    serfa::log!("serfa: {msg}");
    2
}

#[cfg(test)]
mod tests {
    use super::serve;

    /// A `localhost` that `/etc/hosts` sends off loopback (#112): `serve`
    /// stops in 2, no base nor token created. A `serve` that does not
    /// resolve through `listen_addrs` listens on the real `localhost`,
    /// loopback, and is still serving when the bound runs out. The check
    /// itself is `serve_listens_on_loopback_addresses_only`'s: without it,
    /// `bind` on 192.0.2.1 fails and this test stays green.
    #[tokio::test]
    async fn serve_listens_on_what_it_checked() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let off_loopback =
            async |_: &str| Ok(vec![std::net::SocketAddr::from(([192, 0, 2, 1], port))]);
        let addr = format!("localhost:{port}");
        let served = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            serve(&addr, &db, dir.path(), None, off_loopback),
        )
        .await;
        assert_eq!(served, Ok(2));
        assert!(!db.exists() && !db.with_file_name("token").exists());
    }

    /// Set in the child that `in_a_child` starts.
    const CHILD: &str = "SERFA_TEST_CHILD";

    /// Runs the test `name` of this binary in a child, its stderr a file in
    /// 0644: that file's mode and text after. The stderr of `cargo test`
    /// is not the one changed (#114).
    fn in_a_child(name: &str) -> (u32, String) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let file = std::fs::File::create(&log).unwrap();
        file.set_permissions(std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture"])
            .env(CHILD, "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(file)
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
        let text = std::fs::read_to_string(&log).unwrap();
        // A renamed test: the child runs none, and says so here.
        assert!(ran.contains("test result: ok. 1 passed"), "{ran}: {text}");
        let mode = std::fs::metadata(&log).unwrap().permissions().mode() & 0o777;
        (mode, text)
    }

    /// `serve`, on the path `serve_listens_on_what_it_checked` takes,
    /// leaves the log of the process alone and its panic hook too: they
    /// are `main`'s (#114). Bounded: a `serve` that served would hold the
    /// child, and `cargo test` with it.
    #[tokio::test]
    async fn serve_leaves_the_process_alone() {
        if std::env::var_os(CHILD).is_none() {
            let (mode, text) = in_a_child("tests::serve_leaves_the_process_alone");
            assert_eq!(mode, 0o644, "{text}");
            assert!(
                text.contains("thread '") && text.contains("after serve"),
                "{text}"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let off_loopback =
            async |_: &str| Ok(vec![std::net::SocketAddr::from(([192, 0, 2, 1], 1))]);
        let served = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            serve(
                "localhost:1",
                &dir.path().join("serfa.db"),
                dir.path(),
                None,
                off_loopback,
            ),
        )
        .await;
        assert_eq!(served, Ok(2));
        // The default hook says which thread panicked; serfa's does not.
        assert!(std::panic::catch_unwind(|| panic!("after serve")).is_err());
    }

    /// What `main` sets before serving: the log closed to 0600, and a
    /// panic's message in it by serfa's hook, not the default one. On the
    /// binary, `the_log_is_private_and_bounded` sees the 0600 and the
    /// turn-over at start; a panic, it cannot cause.
    #[test]
    fn prepare_closes_the_log_and_logs_a_panic() {
        if std::env::var_os(CHILD).is_none() {
            let (mode, text) = in_a_child("tests::prepare_closes_the_log_and_logs_a_panic");
            assert_eq!(mode, 0o600, "{text}");
            assert!(
                text.starts_with("panicked at ") && text.contains("after prepare"),
                "{text}"
            );
            return;
        }
        super::prepare();
        assert!(std::panic::catch_unwind(|| panic!("after prepare")).is_err());
    }

    /// A `serve` stopped before it listens: `localhost` off loopback.
    async fn stopped(data: &std::path::Path, home: &std::path::Path) -> u8 {
        let off_loopback =
            async |_: &str| Ok(vec![std::net::SocketAddr::from(([192, 0, 2, 1], 1))]);
        bounded(serve("localhost:1", data, home, None, off_loopback)).await
    }

    /// `served`, bounded as in `serve_leaves_the_process_alone`.
    async fn bounded(served: impl Future<Output = u8>) -> u8 {
        tokio::time::timeout(std::time::Duration::from_secs(5), served)
            .await
            .unwrap()
    }

    fn mode(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// `serve` closes `~/.serfa` to 0700 when it serves the base there,
    /// even with a wrong address; another `--data` leaves that folder
    /// alone.
    #[tokio::test]
    async fn serve_closes_the_default_folder_only() {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os(CHILD).is_none() {
            in_a_child("tests::serve_closes_the_default_folder_only");
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join(".serfa");
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        assert_eq!(
            stopped(&elsewhere.path().join("serfa.db"), home.path()).await,
            2
        );
        assert_eq!(mode(&folder), 0o755);
        assert_eq!(stopped(&folder.join("serfa.db"), home.path()).await, 2);
        assert_eq!(mode(&folder), 0o700);
    }

    /// A `~/.serfa` that cannot be closed to 0700 (here a symlink to
    /// itself) is said in the log; one that does not exist yet is not: the
    /// store creates it in 0700.
    #[tokio::test]
    async fn serve_says_when_it_cannot_close_the_default_folder() {
        if std::env::var_os(CHILD).is_none() {
            let (_, text) = in_a_child("tests::serve_says_when_it_cannot_close_the_default_folder");
            assert!(text.contains("/looped/.serfa to 0700: "), "{text}");
            assert!(!text.contains("/absent/.serfa"), "{text}");
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let (absent, looped) = (base.path().join("absent"), base.path().join("looped"));
        std::fs::create_dir(&absent).unwrap();
        std::fs::create_dir(&looped).unwrap();
        std::os::unix::fs::symlink(".serfa", looped.join(".serfa")).unwrap();
        for home in [absent, looped] {
            assert_eq!(
                stopped(&home.join(".serfa").join("serfa.db"), &home).await,
                2
            );
        }
    }

    /// A port already taken says who may hold it (#112); another failure
    /// to listen, here a name that resolves to nothing, does not guess.
    #[tokio::test]
    async fn serve_names_another_serfa_on_a_taken_port_only() {
        if std::env::var_os(CHILD).is_none() {
            let (_, text) = in_a_child("tests::serve_names_another_serfa_on_a_taken_port_only");
            let lines: Vec<&str> = text
                .lines()
                .filter(|l| l.starts_with("serfa: cannot listen on "))
                .collect();
            assert_eq!(lines.len(), 2, "{text}");
            assert!(lines[0].contains("another serfa"), "{text}");
            assert!(!lines[1].contains("another serfa"), "{text}");
            return;
        }
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = taken.local_addr().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let addr = at.to_string();
        let taken_at = async |_: &str| Ok(vec![at]);
        assert_eq!(
            bounded(serve(&addr, &db, dir.path(), None, taken_at)).await,
            2
        );
        let nowhere = async |_: &str| Ok(vec![]);
        assert_eq!(
            bounded(serve("localhost:1", &db, dir.path(), None, nowhere)).await,
            2
        );
        assert!(!db.exists());
    }
}
