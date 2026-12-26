//! serfa behind an HTTPS proxy of its machine (`serve --public-url`,
//! contracts v8 and v9). The proxy ends TLS and passes `Host` and `Origin` on: these
//! tests send what it sends.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use reqwest::{Client, Method, RequestBuilder, Response};
use serde_json::{Value, json};
use serfa::public::PublicUrl;

mod bounded;

const HOST: &str = "box.example.ts.net:8443";
const ORIGIN: &str = "https://box.example.ts.net:8443";

struct Server {
    /// Its loopback address, `127.0.0.1:<port>`.
    addr: String,
    token: String,
    http: Client,
}

async fn start(db: &Path, public: Option<&str>) -> Server {
    let mut app = serfa::App::open(db);
    app.public = public.map(|url| PublicUrl::parse(url).unwrap());
    let token = app.token.to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, app.service()).await.unwrap() });
    let http = Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    Server { addr, token, http }
}

impl Server {
    /// A request for `host`, without the token.
    fn anon(&self, method: Method, host: &str, path: &str) -> RequestBuilder {
        let url = format!("http://{}{path}", self.addr);
        self.http.request(method, url).header("Host", host)
    }

    /// The same from the owner of this serfa, with the token.
    fn owner(&self, method: Method, host: &str, path: &str) -> RequestBuilder {
        self.anon(method, host, path).bearer_auth(&self.token)
    }

    /// The form `id` with a page, made from this machine; the page link.
    async fn form(&self, id: &str) -> String {
        let body = json!({"id": id, "schema": {"type": "object"}}).to_string();
        let made = self.owner(Method::POST, &self.addr, "/forms").body(body);
        assert_eq!(made.send().await.unwrap().status(), 201);
        let put = self
            .owner(Method::PUT, &self.addr, &format!("/forms/{id}/page"))
            .body("<p>Form</p>");
        url(put.send().await.unwrap()).await
    }

    /// A standalone page, published from this machine; its link.
    async fn page(&self, id: &str) -> String {
        let html = b"<p>Report</p>";
        let mut header = tar::Header::new_ustar();
        header.set_size(html.len() as u64);
        header.set_mode(0o644);
        let mut tar = tar::Builder::new(Vec::new());
        tar.append_data(&mut header, "index.html", &html[..])
            .unwrap();
        let put = self
            .owner(Method::PUT, &self.addr, &format!("/pages/{id}"))
            .header("Content-Type", "application/x-tar")
            .body(tar.into_inner().unwrap());
        url(put.send().await.unwrap()).await
    }
}

async fn url(res: Response) -> String {
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.unwrap();
    body["url"].as_str().unwrap().to_owned()
}

/// The path and query of a link that must start with the public address.
fn path(link: &str) -> &str {
    let path = link.strip_prefix(ORIGIN).unwrap_or_default();
    assert!(path.starts_with('/'), "{link}");
    path
}

/// The cookie a page link sets, and its attributes.
async fn cookie(res: Response) -> (String, String) {
    assert_eq!(res.status(), 200);
    let set = res.headers()["set-cookie"].to_str().unwrap().to_owned();
    let (cookie, attributes) = set.split_once("; ").unwrap();
    (cookie.to_owned(), attributes.to_owned())
}

/// An agent beside serfa asks on loopback, and gives its links to a person
/// on a phone: they all start with the public address.
#[tokio::test]
async fn every_link_starts_with_the_public_address() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let (form, page) = (srv.form("q").await, srv.page("report").await);
    path(&form);
    path(&page);
    for (route, field, link) in [("/forms", "page_url", &form), ("/pages", "url", &page)] {
        let res = srv.owner(Method::GET, &srv.addr, route).send().await;
        let body: Value = res.unwrap().json().await.unwrap();
        assert_eq!(body[0][field], **link, "{body}");
    }
    let proof = format!("/proof?challenge={}", "ab".repeat(32));
    let res = srv.anon(Method::GET, &srv.addr, &proof).send().await;
    let body: Value = res.unwrap().json().await.unwrap();
    assert_eq!(body["public_url"], ORIGIN, "{body}");
}

/// The journey of a person on another machine: the page link, the page, its
/// answer, the inbox, a closure and a standalone page.
#[tokio::test]
async fn a_person_answers_through_the_public_address() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let link = srv.form("q").await;

    let opened = srv.anon(Method::GET, HOST, path(&link)).send().await;
    let (key, attributes) = cookie(opened.unwrap()).await;
    assert!(
        attributes.split("; ").any(|a| a == "Secure"),
        "{attributes}"
    );
    let events = srv.anon(Method::GET, HOST, "/forms/q/events");
    let mut events = events.header("Cookie", &key).send().await.unwrap();
    assert_eq!(events.status(), 200);
    let page = srv.anon(Method::GET, HOST, "/forms/q/page");
    let page = page.header("Cookie", &key).send().await.unwrap();
    assert_eq!(page.text().await.unwrap(), "<p>Form</p>");
    let answer = srv
        .anon(Method::POST, HOST, "/forms/q/answers")
        .header("Cookie", &key)
        .header("Origin", ORIGIN)
        .body(r#"{"comment":"from the phone"}"#);
    assert_eq!(answer.send().await.unwrap().status(), 201);
    let event = events.chunk().await.unwrap().unwrap();
    assert!(
        String::from_utf8_lossy(&event).contains("from the phone"),
        "{event:?}"
    );

    let inbox = srv.anon(Method::GET, HOST, "/").send().await.unwrap();
    assert_eq!(inbox.status(), 200);
    let key = serfa::token::dashboard_key(&srv.token);
    let list = srv.anon(Method::GET, HOST, "/forms").bearer_auth(&key);
    let list: Value = list.send().await.unwrap().json().await.unwrap();
    assert_eq!(list[0]["page_url"], *link, "{list}");
    let close = srv
        .anon(Method::POST, HOST, "/closures")
        .bearer_auth(&key)
        .header("Origin", ORIGIN)
        .body(r#"{"ids":["q"],"reason":"cancelled"}"#);
    assert_eq!(close.send().await.unwrap().status(), 200);
    // The link of a closed form opens on a banner, which sets the cookie too.
    let opened = srv.anon(Method::GET, HOST, path(&link)).send().await;
    let (_, attributes) = cookie(opened.unwrap()).await;
    assert!(attributes.contains("Secure"), "{attributes}");

    let page = srv.page("report").await;
    let page = srv.anon(Method::GET, HOST, path(&page)).send().await;
    assert_eq!(page.unwrap().text().await.unwrap(), "<p>Report</p>");
}

/// The public address opens one more `Host`: that very one.
#[tokio::test]
async fn a_host_close_to_the_public_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    srv.form("q").await;
    let routes = |host: &str| {
        [
            srv.owner(Method::GET, host, "/forms"),
            srv.owner(Method::POST, host, "/forms/q/answers")
                .body(r#"{"comment":"x"}"#),
            srv.anon(Method::GET, host, "/"),
        ]
    };
    for host in [
        "evil.example",
        "evil.example:8443",
        // Another port, or none.
        "box.example.ts.net",
        "box.example.ts.net:443",
        "box.example.ts.net:84430",
        "box.example.ts.net:844",
        "box.example.ts.net:08443",
        // Another name around it.
        "box.example.ts.net.evil.example:8443",
        "evil-box.example.ts.net:8443",
        "evil.box.example.ts.net:8443",
        "example.ts.net:8443",
        "box.example.ts.net.:8443",
        "me@box.example.ts.net:8443",
        "box.example.ts.net:8443@evil.example",
        "box.example.ts.net:8443/",
        "https://box.example.ts.net:8443",
        // Neither loopback nor the public address.
        "192.0.2.1:8443",
        "",
    ] {
        for req in routes(host) {
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), 403, "{host}");
            let body: Value = res.json().await.unwrap();
            assert_eq!(body["error"]["code"], "forbidden_origin", "{host}: {body}");
            // A site whose name points here reads this answer as its own.
            let message = body["error"]["message"].as_str().unwrap();
            assert!(!message.replace(host, "").contains("box."), "{message}");
        }
    }
    // The host of a URL has no case, and loopback still answers.
    for host in [HOST, "Box.Example.TS.net:8443", &srv.addr, "localhost:7777"] {
        for req in routes(host) {
            let status = req.send().await.unwrap().status();
            assert!(status.is_success(), "{host}: {status}");
        }
    }
    let twice = srv.owner(Method::GET, HOST, "/forms");
    let twice = twice.header("Host", HOST).send().await.unwrap();
    assert_eq!(twice.status(), 403);
}

/// A write from a browser comes from a page serfa served at the same
/// address: the scheme, the host and the port.
#[tokio::test]
async fn a_write_from_another_origin_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    srv.form("q").await;
    let local = format!("http://{}", srv.addr);
    let write = async |host: &str, origin: &str| {
        let post = srv
            .owner(Method::POST, host, "/forms/q/answers")
            .header("Origin", origin)
            .body(r#"{"comment":"x"}"#);
        post.send().await.unwrap().status().as_u16()
    };
    for (host, origin) in [
        (HOST, "null"),
        (HOST, ""),
        (HOST, "https://evil.example"),
        // Another machine of the private network, another port of this one.
        (HOST, "https://other.example.ts.net:8443"),
        (HOST, "https://box.example.ts.net"),
        (HOST, "https://box.example.ts.net:84430"),
        (HOST, "https://box.example.ts.net:8443.evil.example"),
        (HOST, "http://box.example.ts.net:8443"),
        (HOST, "https://box.example.ts.net:8443/"),
        (HOST, &local),
        // The public address opens nothing more on loopback.
        (&srv.addr, ORIGIN),
        (&srv.addr, "null"),
    ] {
        assert_eq!(write(host, origin).await, 403, "{origin} to {host}");
    }
    assert_eq!(write(HOST, ORIGIN).await, 201);
    assert_eq!(write(&srv.addr, &local).await, 201);
}

/// Any account of the machine reaches the loopback port and writes the
/// headers of a proxy: they open nothing, whatever they say.
#[tokio::test]
async fn the_headers_of_a_proxy_open_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let link = srv.form("q").await;
    let proxied = |req: RequestBuilder| {
        req.header("X-Forwarded-Host", HOST)
            .header("X-Forwarded-Proto", "https")
            .header("X-Forwarded-For", "127.0.0.1")
            .header("Forwarded", format!("host=\"{HOST}\";proto=https"))
            .header("Tailscale-User-Login", "me@example.com")
            .header("Tailscale-User-Name", "Me")
    };
    // Not another `Host`.
    let req = proxied(srv.owner(Method::GET, "evil.example", "/forms"));
    assert_eq!(req.send().await.unwrap().status(), 403);
    // Not another `Origin`.
    let req = proxied(srv.owner(Method::POST, &srv.addr, "/forms/q/answers"))
        .header("Origin", ORIGIN)
        .body(r#"{"comment":"x"}"#);
    assert_eq!(req.send().await.unwrap().status(), 403);
    // Not the token, nor a key.
    for host in [HOST, &srv.addr] {
        for route in ["/forms", "/forms/q", "/forms/q/page", "/pages"] {
            let req = proxied(srv.anon(Method::GET, host, route));
            assert_eq!(req.send().await.unwrap().status(), 401, "{host}{route}");
        }
    }
    // `Secure` follows `Host`: over http, a browser would drop the cookie.
    let req = proxied(srv.anon(Method::GET, &srv.addr, path(&link)));
    let (_, attributes) = cookie(req.send().await.unwrap()).await;
    assert!(!attributes.contains("Secure"), "{attributes}");
}

/// `GET /proof` signs the public address in a field of its own (contract v9).
/// `proof` stays what a CLI of 0.2.0 computes: it goes on working.
#[tokio::test]
async fn the_proof_covers_the_public_address() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let challenge = "ab".repeat(32);
    let path = format!("/proof?challenge={challenge}");
    let res = srv.anon(Method::GET, &srv.addr, &path).send().await;
    let body: Value = res.unwrap().json().await.unwrap();
    let mac = |message: String| {
        let mac = hmac_sha256::HMAC::mac(message, format!("serfa-proof:{}", srv.token));
        mac.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let addr = &srv.addr;
    assert_eq!(
        body,
        json!({
            "proof": mac(format!("{challenge} {addr}")),
            "public_url": ORIGIN,
            "public_proof": mac(format!("{challenge} {addr} {ORIGIN}")),
        })
    );
}

/// Tailscale marks what Funnel brings from the Internet: serfa refuses it
/// whole, the token and the open routes included, on any address.
#[tokio::test]
async fn what_funnel_brings_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let (form, page) = (srv.form("q").await, srv.page("report").await);
    let proof = format!("/proof?challenge={}", "ab".repeat(32));
    let routes = |host: &str| {
        [
            srv.anon(Method::GET, host, "/"),
            srv.anon(Method::GET, host, &proof),
            srv.anon(Method::GET, host, path(&form)),
            srv.anon(Method::GET, host, path(&page)),
            srv.owner(Method::GET, host, "/forms"),
            srv.owner(Method::POST, host, "/forms/q/answers")
                .body(r#"{"comment":"x"}"#),
        ]
    };
    let refused = async |req: RequestBuilder, mark: &str| {
        let req = req.header("Tailscale-Funnel-Request", mark);
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 403, "{mark}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "forbidden_funnel", "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("docs/tailscale.md"), "{message}");
    };
    for host in [HOST, &srv.addr] {
        // `?1` is what Tailscale writes; no other value opens.
        for mark in ["?1", "?0", ""] {
            for req in routes(host) {
                refused(req, mark).await;
            }
        }
        for req in routes(host) {
            let status = req.send().await.unwrap().status();
            assert!(status.is_success(), "{host}: {status}");
        }
    }
    // Without a public address too: Funnel is what to turn off, not the name.
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), None).await;
    refused(srv.anon(Method::GET, HOST, "/"), "?1").await;
}

/// One `Origin`, as one `Host`: serfa does not choose between two.
#[tokio::test]
async fn a_repeated_origin_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    srv.form("q").await;
    let local = format!("http://{}", srv.addr);
    for (host, own) in [(HOST, ORIGIN), (&srv.addr, &local)] {
        let write = || {
            srv.owner(Method::POST, host, "/forms/q/answers")
                .body(r#"{"comment":"x"}"#)
                .header("Origin", own)
        };
        for other in ["https://evil.example", own] {
            let read = srv.owner(Method::GET, host, "/forms").header("Origin", own);
            for req in [write(), read] {
                let res = req.header("Origin", other).send().await.unwrap();
                assert_eq!(res.status(), 403, "{other} to {host}");
                let body: Value = res.json().await.unwrap();
                assert_eq!(body["error"]["code"], "forbidden_origin", "{body}");
                let message = body["error"]["message"].as_str().unwrap();
                assert!(message.contains("one Origin header"), "{message}");
            }
        }
        assert_eq!(write().send().await.unwrap().status(), 201, "{host}");
    }
}

/// At the public address, the key of a form opens that form alone.
#[tokio::test]
async fn a_form_key_opens_no_other_form() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let (link, _) = (srv.form("mine").await, srv.form("other").await);
    let opened = srv.anon(Method::GET, HOST, path(&link)).send().await;
    let (cookie, _) = cookie(opened.unwrap()).await;
    let key = cookie.strip_prefix("serfa_key=").unwrap();
    let send = async |method: Method, route: &str| {
        let req = srv
            .anon(method, HOST, route)
            .header("Cookie", &cookie)
            .header("Origin", ORIGIN)
            .body(r#"{"comment":"x"}"#);
        req.send().await.unwrap().status().as_u16()
    };
    for (route, opens) in [("/forms/mine", 200), ("/forms/other", 401)] {
        assert_eq!(send(Method::GET, route).await, opens, "{route}");
        for (method, sub) in [(Method::GET, "page"), (Method::GET, "events")] {
            let route = format!("{route}/{sub}");
            assert_eq!(send(method, &route).await, opens, "{route}");
        }
        let link = format!("{route}/page?key={key}");
        let res = srv.anon(Method::GET, HOST, &link).send().await.unwrap();
        assert_eq!(res.status(), opens, "a link to {route}");
    }
    assert_eq!(send(Method::POST, "/forms/other/answers").await, 401);
    assert_eq!(send(Method::POST, "/forms/mine/answers").await, 201);
    for route in ["/forms", "/pages", "/admin/dump"] {
        assert_eq!(send(Method::GET, route).await, 401, "{route}");
    }
}

/// At the public address, the key of the inbox lists, closes and reopens:
/// it neither copies nor replaces the base, nor touches standalone pages.
#[tokio::test]
async fn the_inbox_key_opens_no_admin_route_and_no_page() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), Some(ORIGIN)).await;
    let page = srv.page("report").await;
    let key = serfa::token::dashboard_key(&srv.token);
    let send = async |method: Method, route: &str| {
        let req = srv.anon(method, HOST, route).header("Origin", ORIGIN);
        let req = req.bearer_auth(&key).body("x");
        req.send().await.unwrap().status().as_u16()
    };
    assert_eq!(send(Method::GET, "/forms").await, 200);
    for (method, route) in [
        (Method::GET, "/admin/dump"),
        (Method::POST, "/admin/restore"),
        (Method::GET, "/pages"),
        (Method::PUT, "/pages/report"),
        (Method::DELETE, "/pages/report"),
    ] {
        assert_eq!(send(method.clone(), route).await, 401, "{method} {route}");
    }
    let page = srv.anon(Method::GET, HOST, path(&page)).send().await;
    assert_eq!(page.unwrap().text().await.unwrap(), "<p>Report</p>");
}

/// Without the setting, serfa knows loopback only.
#[tokio::test]
async fn without_a_public_address_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db"), None).await;
    let link = srv.form("q").await;
    assert!(link.starts_with(&format!("http://{}/", srv.addr)), "{link}");
    let req = srv.owner(Method::GET, HOST, "/forms");
    assert_eq!(req.send().await.unwrap().status(), 403);
    let proof = format!("/proof?challenge={}", "ab".repeat(32));
    let res = srv.anon(Method::GET, &srv.addr, &proof).send().await;
    let body: Value = res.unwrap().json().await.unwrap();
    assert_eq!(body.as_object().unwrap().len(), 1, "{body}");
}

fn serfa(args: &[&str], data: &Path) -> Command {
    let mut serfa = Command::new(env!("CARGO_BIN_EXE_serfa"));
    serfa
        .args(args)
        .arg("--data")
        .arg(data)
        .env_remove("SERFA_ADDR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    serfa
}

fn free_port() -> u16 {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    probe.local_addr().unwrap().port()
}

/// The public address changes where browsers go, never where serfa listens.
/// 192.0.2.1 first: a serfa that does not check fails on it, and the test
/// stops there, without listening on every interface.
#[test]
fn a_public_address_does_not_open_the_network() {
    let port = free_port();
    for addr in ["192.0.2.1", "box.example.ts.net", "0.0.0.0", "[::]"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let addr = format!("{addr}:{port}");
        let args = ["serve", "--addr", &addr, "--public-url", ORIGIN];
        let out = bounded::output(serfa(&args, &db).spawn().unwrap(), bounded::LIMIT);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{addr}: {stderr}");
        assert!(stderr.contains("not a loopback address"), "{stderr}");
        assert!(!db.exists() && !db.with_file_name("token").exists());
    }
}

/// A public address serfa cannot use stops it before it listens; the other
/// commands do not take the option.
#[test]
fn a_wrong_public_address_creates_nothing() {
    let addr = format!("127.0.0.1:{}", free_port());
    for args in [
        [
            "serve",
            "--addr",
            &addr,
            "--public-url",
            "http://box.example",
        ],
        [
            "serve",
            "--addr",
            &addr,
            "--public-url",
            "https://box.example/",
        ],
        ["list", "--addr", &addr, "--public-url", ORIGIN],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let out = bounded::output(serfa(&args, &db).spawn().unwrap(), bounded::LIMIT);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains("--public-url"), "{args:?}: {stderr}");
        assert!(!db.exists() && !db.with_file_name("token").exists());
    }
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    #[allow(
        clippy::disallowed_methods,
        reason = "after a kill, the wait only reaps the child"
    )]
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

/// The commands, run beside serfa on loopback, print public links too.
#[test]
fn the_commands_print_public_links() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let addr = format!("127.0.0.1:{}", free_port());
    let serve = ["serve", "--addr", &addr, "--public-url", ORIGIN];
    let _serfa = KillOnDrop(serfa(&serve, &db).stderr(Stdio::null()).spawn().unwrap());
    let run = |args: &[&str]| {
        let args = [args, &["--addr", &addr]].concat();
        let out = bounded::output(serfa(&args, &db).spawn().unwrap(), bounded::LIMIT);
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let started = std::time::Instant::now();
    while run(&["list"]).0 != Some(0) {
        assert!(started.elapsed() < bounded::LIMIT, "not serving");
        std::thread::sleep(Duration::from_millis(50));
    }
    let (schema, page) = (dir.path().join("q.json"), dir.path().join("index.html"));
    std::fs::write(&schema, r#"{"type":"object"}"#).unwrap();
    std::fs::write(&page, "<p>Form</p>").unwrap();
    let (schema, page) = (schema.to_str().unwrap(), page.to_str().unwrap());
    for args in [
        &["ask", "q", "--schema", schema, "--page", page][..],
        &["upload", "q", page],
        &["show", "q"],
        &["list", "--json"],
        &["publish", "report", page],
        &["pages"],
        &["dashboard"],
    ] {
        let (code, stdout) = run(args);
        assert_eq!(code, Some(0), "{args:?}: {stdout}");
        assert!(stdout.contains(&format!("{ORIGIN}/")), "{args:?}: {stdout}");
        assert!(
            !stdout.contains("127.0.0.1") && !stdout.contains("http://"),
            "{args:?}: {stdout}"
        );
    }
}

/// serfa started on `db`, once it answers: its log, and the start of its links.
fn started(args: &[&str], db: &Path) -> (KillOnDrop, String, String) {
    let addr = format!("127.0.0.1:{}", free_port());
    let log = db.with_file_name("log");
    let mut serve = serfa(&[&["serve", "--addr", &addr], args].concat(), db);
    let serve = serve.stderr(std::fs::File::create(&log).unwrap());
    let serve = KillOnDrop(serve.spawn().unwrap());
    let started = std::time::Instant::now();
    loop {
        let link = serfa(&["dashboard", "--addr", &addr], db).spawn().unwrap();
        let link = bounded::output(link, bounded::LIMIT);
        let log = std::fs::read_to_string(&log).unwrap();
        if link.status.success() {
            let link = String::from_utf8(link.stdout).unwrap();
            let (origin, _) = link.split_once("/#key=").unwrap();
            return (serve, log, origin.replace(&addr, "ADDR"));
        }
        assert!(started.elapsed() < bounded::LIMIT, "not serving: {log}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `serfa public-url`, then `serve` as a service runs it, without the option:
/// at each start, until `off`. The option wins, and the log says which one.
#[test]
fn a_service_starts_with_the_address_kept() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let set = |args: &[&str]| {
        let set = serfa(&[&["public-url"], args].concat(), &db);
        let out = bounded::output({ set }.spawn().unwrap(), bounded::LIMIT);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let said = set(&[ORIGIN]);
    assert!(
        said.contains(ORIGIN) && said.contains("restart serfa"),
        "{said}"
    );
    let file = dir.path().join("public-url");
    let from = format!("links start with {ORIGIN} (from {})", file.display());
    for _ in 0..2 {
        let (_serfa, log, origin) = started(&[], &db);
        assert_eq!(origin, ORIGIN);
        assert!(log.contains(&from), "{log}");
    }

    // Whatever the file holds: it is not even read.
    let other = "https://other.example";
    std::fs::write(&file, "nonsense").unwrap();
    let (serve, log, origin) = started(&["--public-url", other], &db);
    assert_eq!(origin, other);
    let from = format!("links start with {other} (from --public-url)");
    assert!(log.contains(&from), "{log}");
    drop(serve);

    let json: Value = serde_json::from_str(&set(&[ORIGIN, "--json"])).unwrap();
    assert_eq!(json, json!({"public_url": ORIGIN}));
    let json: Value = serde_json::from_str(&set(&["off", "--json"])).unwrap();
    assert_eq!(json, json!({"public_url": null}));
    let (_serfa, log, origin) = started(&[], &db);
    assert_eq!(origin, "http://ADDR");
    assert!(!log.contains("links start with"), "{log}");
}

/// A file serfa cannot use stops it as the option does, for the same reason:
/// never a serfa that runs without the address it was given.
#[test]
fn a_wrong_address_kept_stops_serve_as_the_option_does() {
    let addr = format!("127.0.0.1:{}", free_port());
    let refused = |args: &[&str], db: &Path, source: &str| {
        let args = [&["serve", "--addr", &addr], args].concat();
        let out = bounded::output(serfa(&args, db).spawn().unwrap(), bounded::LIMIT);
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(!db.exists() && !db.with_file_name("token").exists());
        let why = stderr.split_once(&format!("{source}: "));
        why.unwrap_or_else(|| panic!("{stderr}")).1.to_owned()
    };
    for wrong in ["", "http://box.example", "https://box.example/"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let option = refused(&["--public-url", wrong], &db, "--public-url");
        let file = dir.path().join("public-url");
        std::fs::write(&file, format!("{wrong}\n")).unwrap();
        assert_eq!(refused(&[], &db, file.to_str().unwrap()), option);
    }
}
