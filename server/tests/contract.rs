//! Contract v2, end to end: the tests of the Go POC's `main_test.go`, ported,
//! plus the token.

use std::path::Path;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};

mod bounded;

struct Server {
    url: String,
    token: String,
    /// Sends the token as `Authorization: Bearer`, like an agent.
    http: Client,
    /// Sends nothing.
    anon: Client,
}

async fn start(db: &Path) -> Server {
    serve(serfa::App::open(db)).await
}

async fn serve(app: serfa::App) -> Server {
    let token = app.token.to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app.service()).await.unwrap() });
    let mut bearer = HeaderMap::new();
    // A degraded serfa without a token has one no header can carry.
    if let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}")) {
        bearer.insert(AUTHORIZATION, value);
    }
    Server {
        url,
        http: Client::builder().default_headers(bearer).build().unwrap(),
        anon: Client::new(),
        token,
    }
}

impl Server {
    async fn post(&self, id: &str, body: &'static str) -> StatusCode {
        let url = format!("{}/forms/{id}/answers", self.url);
        self.http
            .post(url)
            .body(body)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn put_page(&self, id: &str, body: String) -> StatusCode {
        let url = format!("{}/forms/{id}/page", self.url);
        self.http.put(url).body(body).send().await.unwrap().status()
    }

    /// `POST` with the token: the status, and the JSON answered.
    async fn post_json(&self, path: &str, body: Value) -> (u16, Value) {
        let url = format!("{}{path}", self.url);
        let res = self.http.post(url).body(body.to_string()).send().await;
        let res = res.unwrap();
        (res.status().as_u16(), res.json().await.unwrap())
    }

    /// `GET` with the token: the status, and the JSON answered.
    async fn get_json(&self, path: &str) -> (u16, Value) {
        let url = format!("{}{path}", self.url);
        let res = self.http.get(url).send().await.unwrap();
        (res.status().as_u16(), res.json().await.unwrap())
    }
}

#[tokio::test]
async fn answer_provenance_comes_from_the_verified_credential() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let page = srv
        .http
        .put(format!("{}/forms/q/page", srv.url))
        .body("<p>Question</p>")
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let relay = srv
        .anon
        .get(page["url"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    let cookie = relay.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let answers_url = format!("{}/forms/q/answers", srv.url);
    let reply = srv
        .anon
        .post(&answers_url)
        .header("Cookie", cookie)
        .body(r#"{"comment":"question key","provenance":"account_token"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), 400);
    let error: Value = reply.json().await.unwrap();
    assert_eq!(error["error"]["details"][0]["path"], "/provenance");

    for (client, with_cookie, expected) in [
        (&srv.anon, true, "form_key"),
        (&srv.http, false, "account_token"),
        (&srv.http, true, "account_token"),
    ] {
        let post = client.post(&answers_url);
        let post = if with_cookie {
            post.header("Cookie", cookie)
        } else {
            post
        };
        let res = post
            .body(r#"{"comment":"an answer"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
        let answer: Value = res.json().await.unwrap();
        assert_eq!(answer["provenance"], expected);
    }
    // A wrong token beside the cookie: the key alone authorized the write.
    let res = srv
        .anon
        .post(&answers_url)
        .header("Cookie", cookie)
        .bearer_auth("not-the-token")
        .body(r#"{"comment":"an answer"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let answer: Value = res.json().await.unwrap();
    assert_eq!(answer["provenance"], "form_key");
    // The dashboard key opens the listing only, never a write.
    let res = srv
        .anon
        .post(&answers_url)
        .bearer_auth(serfa::token::dashboard_key(&srv.token))
        .body(r#"{"comment":"an answer"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let expected = ["form_key", "account_token", "account_token", "form_key"];
    let read: Value = srv
        .http
        .get(format!("{}/forms/q", srv.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let read: Vec<_> = read["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["provenance"].clone())
        .collect();
    assert_eq!(read, expected);
    let mut stream = Events::open(&srv, "").await;
    for expected in expected {
        let (_, a) = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("an event");
        assert_eq!(a["provenance"], expected);
    }
    drop(stream);
    // An empty id is outside the page routes: the token still authorizes it.
    let res = srv
        .http
        .post(format!("{}/forms//answers", srv.url))
        .body(r#"{"comment":"an answer"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404, "{}", res.text().await.unwrap());

    let dump = srv
        .http
        .get(format!("{}/admin/dump", srv.url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let legacy = dir.path().join("legacy.db");
    std::fs::write(&legacy, &dump).unwrap();
    let base = rusqlite::Connection::open(&legacy).unwrap();
    // The base keeps the name it had before contract v7: no migration, and
    // a copy made by an earlier serfa restores.
    let stored: String = base
        .query_row("SELECT provenance FROM answers ORDER BY seq", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(stored, "question_key");
    base.execute_batch(
        "DROP TABLE closures; DROP TABLE follows; DROP TABLE supersedes;
             ALTER TABLE questions DROP COLUMN reopened_at;
             ALTER TABLE answers DROP COLUMN provenance; PRAGMA user_version = 2;",
    )
    .unwrap();
    let legacy_dump = std::fs::read(&legacy).unwrap();
    let res = srv
        .http
        .post(format!("{}/admin/restore", srv.url))
        .body(dump)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);

    let provenances = async |srv: &Server| {
        let (status, q) = srv.get_json("/forms/q").await;
        assert_eq!(status, 200, "{q}");
        q["answers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|answer| answer["provenance"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        provenances(&srv).await,
        ["form_key", "account_token", "account_token", "form_key"]
    );
    let res = srv
        .http
        .post(format!("{}/admin/restore", srv.url))
        .body(legacy_dump)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
    assert_eq!(
        provenances(&srv).await,
        ["unknown", "unknown", "unknown", "unknown"]
    );

    let migrated = start(&legacy).await;
    assert_eq!(
        provenances(&migrated).await,
        ["unknown", "unknown", "unknown", "unknown"]
    );
}

#[tokio::test]
async fn question_answer_flow() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;

    let ask = async |id: &str, schema: Value| {
        let body = json!({"id": id, "schema": schema});
        srv.post_json("/forms", body).await
    };
    let refused = async |id: &str, schema: Value, status: u16, code: &str| {
        let (got, e) = ask(id, schema.clone()).await;
        assert_eq!(got, status, "{id:?} {schema}: {e}");
        assert_eq!(e["error"]["code"], code, "{id:?} {schema}: {e}");
    };
    let schema = json!({
        "type": "object",
        "properties": {"color": {"type": "string"}},
        "required": ["color"]
    });

    let (status, q) = ask("q1", schema.clone()).await;
    assert_eq!(status, 201, "{q}");
    // The fields of a new question, and nothing more.
    let created_at = q["created_at"].clone();
    assert_eq!(
        q,
        json!({"id": "q1", "schema": schema, "created_at": created_at, "answers": []})
    );
    // Questions are immutable: same id is refused.
    refused("q1", json!({}), 409, "form_exists").await;
    // An invalid schema is refused.
    refused("q2", json!({"type": 42}), 422, "schema_invalid").await;
    // A schema cannot reach the server's files nor the network.
    for r in ["file:///etc/hosts", "http://127.0.0.1:9/x.json"] {
        refused("ref", json!({"$ref": r}), 422, "schema_invalid").await;
    }
    // An empty id is refused.
    refused("", json!({}), 400, "request_invalid").await;

    assert_eq!(
        srv.post("q1", r#"{"answer":{"color":"blue"},"comment":"first"}"#)
            .await,
        201
    );
    assert_eq!(srv.post("q1", r#"{"answer":{"color":"red"}}"#).await, 201);
    assert_eq!(srv.post("q1", r#"{"comment":"comment only"}"#).await, 201);
    // Flag mode: an answer that violates the schema is kept, marked valid=false.
    assert_eq!(srv.post("q1", r#"{"answer":{"color":3}}"#).await, 201);
    assert_eq!(srv.post("nope", r#"{"comment":"x"}"#).await, 404);
    // Neither answer nor comment (a null answer counts as absent), unreadable body.
    assert_eq!(srv.post("q1", r#"{"answer":null}"#).await, 422);
    assert_eq!(srv.post("q1", "not json").await, 400);

    // Read everything back.
    let (status, q) = srv.get_json("/forms/q1").await;
    assert_eq!(status, 200, "{q}");
    let answers = q["answers"].as_array().unwrap();
    assert_eq!(answers.len(), 4, "{q}");
    assert_eq!(answers[0]["comment"], "first");
    assert!(answers[0]["created_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(answers[0]["valid"], true);
    assert_eq!(answers[2]["valid"], true);
    assert!(answers[0].get("errors").is_none());
    let bad = &answers[3];
    assert_eq!(bad["valid"], false, "{bad}");
    assert_eq!(bad["answer"], json!({"color": 3}));
    let errors = bad["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{bad}");
    assert_eq!(errors[0]["path"], "/color");
    // The fields of a question, of an answer and of an error, and nothing
    // more: what an agent reads.
    let at = |i: usize| answers[i]["created_at"].clone();
    assert_eq!(
        q,
        json!({"id": "q1", "schema": schema, "created_at": created_at, "answers": [
            {"answer": {"color": "blue"}, "comment": "first", "valid": true,
             "created_at": at(0), "provenance": "account_token"},
            {"answer": {"color": "red"}, "valid": true,
             "created_at": at(1), "provenance": "account_token"},
            {"comment": "comment only", "valid": true,
             "created_at": at(2), "provenance": "account_token"},
            {"answer": {"color": 3}, "valid": false,
             "errors": [{"path": "/color", "message": "3 is not of type \"string\""}],
             "created_at": at(3), "provenance": "account_token"},
        ]})
    );
    let (status, e) = srv.get_json("/forms/nope").await;
    assert_eq!(status, 404, "{e}");

    // Property order is kept as sent (the form shows fields in that order).
    let ordered = json!({"type": "object", "properties": {"zeta": {"type": "string"}, "alpha": {"type": "string"}}});
    assert_eq!(ask("ordered", ordered).await.0, 201);
    let body = srv
        .http
        .get(format!("{}/forms/ordered", srv.url))
        .send()
        .await
        .unwrap();
    let body = body.text().await.unwrap();
    assert!(
        body.find("zeta").unwrap() < body.find("alpha").unwrap(),
        "property order lost: {body}"
    );

    // The list gives the same questions, newest first, with the page link.
    let (_, all) = srv.get_json("/forms").await;
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0]["id"], "ordered");
    let mut listed = q.clone();
    listed["page_url"] = Value::Null;
    assert_eq!(all[1], listed);

    // Data is on disk. (A second serfa on the base would be refused: its
    // lock is held while this one runs.)
    let disk = rusqlite::Connection::open(&db).unwrap();
    let (count, valid, errors): (i64, bool, String) = disk
        .query_row(
            "SELECT count(*) OVER (), valid, errors FROM answers
             WHERE question_id = 'q1' ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(count, 4);
    assert!(!valid);
    let errors: Value = serde_json::from_str(&errors).unwrap();
    assert_eq!(errors[0]["path"], "/color");
}

#[tokio::test]
async fn token() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;
    create(&srv, "other").await;

    // Beside the database: 64 hex digits, readable by its owner only, the
    // same after a restart; a file opened to others is closed back.
    let file = dir.path().join("token");
    let mode = || std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(), 0o600);
    assert_eq!(srv.token.len(), 64);
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), srv.token);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(&*serfa::App::open(&db).token, srv.token);
    assert_eq!(mode(), 0o600);

    let send = async |method: &Method, path: &str, header: Option<(&str, String)>| {
        let mut req = srv
            .anon
            .request(method.clone(), format!("{}{path}", srv.url))
            .body(r#"{"comment":"x"}"#);
        if let Some((name, value)) = header {
            req = req.header(name, value);
        }
        req.send().await.unwrap()
    };
    let bearer = |t: &str| Some(("Authorization", format!("Bearer {t}")));
    let wrong = "0".repeat(64);
    let routes = [
        (Method::GET, "/forms"),
        (Method::GET, "/forms/q"),
        (Method::POST, "/forms/q/answers"),
        (Method::PUT, "/forms/q/page"),
        (Method::GET, "/forms/q/page"),
        (Method::GET, "/forms/q/events"),
        (Method::POST, "/forms"),
        (Method::GET, "/nowhere"),
    ];
    for (method, path) in &routes {
        for header in [
            None,
            bearer(&wrong),
            bearer(""),
            Some(("Cookie", format!("serfa_key={wrong}"))),
            Some(("Cookie", format!("serfa_token={}", srv.token))),
            Some(("Cookie", format!("serfa_key={}", srv.token))),
            // An iframe sandboxed by a remote site: no cookie, no Bearer.
            Some(("Origin", "null".into())),
        ] {
            let what = format!("{method} {path} with {header:?}");
            let r = send(method, path, header).await;
            if *method != Method::GET && what.contains("Origin") {
                assert_eq!(r.status(), 403, "{what}");
                continue;
            }
            assert_eq!(r.status(), 401, "{what}");
            assert_eq!(r.headers()["www-authenticate"], "Bearer", "{what}");
            let body: Value = r.json().await.unwrap();
            assert_eq!(body["error"]["code"], "unauthorized", "{what}");
            // The way out is the command, not the token by hand.
            let message = body["error"]["message"].as_str().unwrap();
            assert!(
                message.starts_with("missing or wrong token: use the serfa command"),
                "{message}"
            );
            assert!(message.contains("serfa upload <id> <page.html>"));
        }
        for scheme in ["Bearer", "bearer"] {
            let header = Some(("Authorization", format!("{scheme} {}", srv.token)));
            let r = send(method, path, header).await;
            assert_ne!(
                r.status(),
                401,
                "{method} {path} with {scheme} and the token"
            );
        }
    }

    // The page link comes from the PUT: it carries the key of the question,
    // never the token. A wrong key, or the token itself, is refused; the key
    // sets the cookie, then reloads the page without it in its address.
    let put = async |id: &str| -> String {
        let r = srv
            .http
            .put(format!("{}/forms/{id}/page", srv.url))
            .body("<p>x</p>")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let body: Value = r.json().await.unwrap();
        body["url"].as_str().unwrap().to_owned()
    };
    let url = put("q").await;
    let (page, key) = url.split_once("?key=").unwrap();
    assert_eq!(page, format!("{}/forms/q/page", srv.url));
    assert!(!url.contains(&srv.token), "the token went into the link");
    let link = |k: &str| format!("/forms/q/page?key={k}");
    assert_eq!(send(&Method::GET, &link(&wrong), None).await.status(), 401);
    let token_link = format!("/forms/q/page?token={}", srv.token);
    assert_eq!(send(&Method::GET, &token_link, None).await.status(), 401);
    let r = send(&Method::GET, &link(key), None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    let cookie = r.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert_eq!(
        cookie,
        format!("serfa_key={key}; HttpOnly; SameSite=Strict; Path=/forms/q")
    );
    let relay = r.text().await.unwrap();
    assert!(
        relay.contains(r#"content="0; url=/forms/q/page""#),
        "{relay}"
    );

    // An id that the path encodes: the key is the one of the decoded id,
    // which the handlers read.
    create(&srv, "a-b").await;
    let url = put("a%2Db").await;
    let (page, spaced) = url.split_once("?key=").unwrap();
    assert_eq!(page, format!("{}/forms/a-b/page", srv.url));
    let r = send(
        &Method::GET,
        &format!("/forms/a%2Db/page?key={spaced}"),
        None,
    )
    .await;
    assert_eq!(r.status(), 200);
    let r = send(
        &Method::GET,
        "/forms/a%2Db",
        Some(("Cookie", format!("serfa_key={spaced}"))),
    )
    .await;
    assert_eq!(r.status(), 200);

    // The key opens the routes the page uses, for its question only.
    let with_key = || Some(("Cookie", format!("theme=dark; serfa_key={key}")));
    let r = send(&Method::GET, "/forms/q/page", with_key()).await;
    assert_eq!(r.text().await.unwrap(), "<p>x</p>");
    for (method, path, code) in [
        (Method::GET, "/forms/q", 200),
        (Method::POST, "/forms/q/answers", 201),
        (Method::GET, "/forms/q/events", 200),
        (Method::GET, "/forms/other", 401),
        (Method::POST, "/forms/other/answers", 401),
        (Method::GET, "/forms", 401),
        (Method::PUT, "/forms/q/page", 401),
        (Method::POST, "/forms", 401),
    ] {
        let r = send(&method, path, with_key()).await;
        assert_eq!(r.status(), code, "{method} {path} with the key of q");
    }
    // The page posts from serfa's own origin.
    let r = srv
        .anon
        .post(format!("{}/forms/q/answers", srv.url))
        .header("Cookie", format!("serfa_key={key}"))
        .header("Origin", &srv.url)
        .header("Content-Type", "text/plain;charset=UTF-8")
        .body(r#"{"answer":{"color":"blue"}}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
}

#[tokio::test]
async fn dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;

    // The page opens without token nor key: it holds no data. The Host is
    // still checked.
    let r = srv.anon.get(format!("{}/", srv.url)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/html; charset=utf-8");
    let html = r.text().await.unwrap();
    assert!(html.contains("serfa_dashboard_key"), "{html}");
    assert!(html.contains(r#"<link rel="icon" href="/favicon.ico">"#));
    // Untrusted content goes through textContent: no HTML sink in the page.
    for sink in [
        ".innerHTML",
        ".outerHTML",
        "insertAdjacentHTML",
        "document.write",
    ] {
        assert!(!html.contains(sink), "the dashboard uses {sink}");
    }
    let r = srv
        .anon
        .get(format!("{}/", srv.url))
        .header("Host", "evil.example.com:7777")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // The dashboard key is the key of the empty id, and no question has the
    // empty id: no page key is the dashboard key.
    let key = serfa::token::dashboard_key(&srv.token);
    assert_eq!(key, serfa::token::question_key(&srv.token, ""));
    assert_ne!(key, srv.token);
    let empty = json!({"id": "", "schema": {}});
    let (status, _) = srv.post_json("/forms", empty).await;
    assert_eq!(status, 400, "the empty id must be refused");

    // Newest first, each with its page link, the one the PUT gave, or null.
    for id in ["first", "a-b", "last"] {
        create(&srv, id).await;
    }
    let r = srv
        .http
        .put(format!("{}/forms/a-b/page", srv.url))
        .body("<p>x</p>")
        .send()
        .await
        .unwrap();
    let put: Value = r.json().await.unwrap();
    let list = async |auth: &str| {
        let r = srv
            .anon
            .get(format!("{}/forms", srv.url))
            .header("Authorization", format!("Bearer {auth}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.json::<Vec<Value>>().await.unwrap()
    };
    for auth in [&key, &srv.token] {
        let qs = list(auth).await;
        let ids: Vec<_> = qs.iter().map(|q| q["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["last", "a-b", "first"]);
        assert_eq!(qs[1]["page_url"], put["url"]);
        assert_eq!(qs[0]["page_url"], Value::Null);
        assert!(qs[0].as_object().unwrap().contains_key("page_url"));
        assert_eq!(qs[0]["answers"], json!([]), "the full question");
    }
    // Only GET /forms lists page_url.
    let r = srv
        .http
        .get(format!("{}/forms/a-b", srv.url))
        .send()
        .await
        .unwrap();
    assert!(r.json::<Value>().await.unwrap().get("page_url").is_none());

    // The dashboard key opens GET /forms and nothing else.
    let send = async |method: Method, path: &str, header: (&str, String)| {
        srv.anon
            .request(method, format!("{}{path}", srv.url))
            .header(header.0, header.1)
            .body(r#"{"comment":"x"}"#)
            .send()
            .await
            .unwrap()
            .status()
    };
    let bearer = || ("Authorization", format!("Bearer {key}"));
    for (method, path) in [
        (Method::GET, "/forms/first"),
        (Method::GET, "/forms/a-b/page"),
        (Method::GET, "/forms/first/events"),
        (Method::POST, "/forms/first/answers"),
        (Method::PUT, "/forms/first/page"),
        (Method::POST, "/forms"),
        (Method::GET, "/nowhere"),
    ] {
        assert_eq!(
            send(method.clone(), path, bearer()).await,
            401,
            "{method} {path}"
        );
    }
    let cookie = ("Cookie", format!("serfa_key={key}"));
    assert_eq!(send(Method::GET, "/forms/first", cookie.clone()).await, 401);
    assert_eq!(send(Method::GET, "/forms", cookie).await, 401);
    let link = format!("/forms/a-b/page?key={key}");
    assert_eq!(
        send(Method::GET, &link, ("Accept", "*/*".into())).await,
        401
    );
    let link = format!("/forms//page?key={key}");
    assert_eq!(
        send(Method::GET, &link, ("Accept", "*/*".into())).await,
        401
    );
    // Only the exact GET /forms takes the key, and only the exact GET /
    // opens without anything.
    for (method, path) in [
        (Method::HEAD, "/forms"),
        (Method::GET, "/forms/"),
        (Method::GET, "/%66orms"),
        (Method::GET, "/%71uestions"),
    ] {
        assert_eq!(
            send(method.clone(), path, bearer()).await,
            401,
            "{method} {path}"
        );
    }
    for (method, path) in [
        (Method::HEAD, "/"),
        (Method::GET, "//"),
        (Method::GET, "/index.html"),
    ] {
        let nothing = ("Accept", "*/*".into());
        assert_eq!(
            send(method.clone(), path, nothing).await,
            401,
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn no_cors() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;

    let page = page_link(publish(&srv, "q", page_tar(&[("index.html", b"html")])).await).await;
    // No other origin gets a CORS header, loopback and null included.
    for origin in ["null", "http://127.0.0.1:8765", "http://localhost:3000"] {
        for method in [Method::OPTIONS, Method::GET] {
            for url in [
                format!("{}/forms/q", srv.url),
                format!("{}/pages", srv.url),
                page.clone(),
            ] {
                let r = srv
                    .http
                    .request(method.clone(), url)
                    .header("Origin", origin)
                    .header("Access-Control-Request-Method", "POST")
                    .send()
                    .await
                    .unwrap();
                assert!(
                    r.headers().get("access-control-allow-origin").is_none(),
                    "{method} from {origin}"
                );
            }
        }
    }
}

#[tokio::test]
async fn loopback_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private").join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;

    // The data directory is closed to other accounts.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(db.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);

    // DNS rebinding: a remote host name pointing at 127.0.0.1 is refused.
    let url = format!("{}/forms/q", srv.url);
    let r = srv
        .http
        .get(&url)
        .header("Host", "evil.example.com:7777")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    for host in ["localhost:7777", "127.0.0.1", "[::1]:7777"] {
        assert_eq!(
            srv.http
                .get(&url)
                .header("Host", host)
                .send()
                .await
                .unwrap()
                .status(),
            200,
            "{host}"
        );
    }

    // A write from another origin is refused, even another port of this
    // host (the browser sends it the page key); serfa's own page writes.
    let post = async |origin: &str| {
        let r = srv
            .http
            .post(format!("{url}/answers"))
            .header("Origin", origin)
            .body(r#"{"comment":"x"}"#);
        r.send().await.unwrap().status()
    };
    for origin in [
        "https://example.com",
        "null",
        "http://127.0.0.1:9",
        "http://localhost:3000",
    ] {
        assert_eq!(post(origin).await, 403, "{origin}");
    }
    assert_eq!(post(&srv.url).await, 201);
    for (method, path) in [
        (Method::GET, "/pages"),
        (Method::PUT, "/pages/q"),
        (Method::DELETE, "/pages/q"),
    ] {
        let res = srv
            .http
            .request(method, format!("{}{path}", srv.url))
            .header("Host", "evil.example.com:7777")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 403, "{path}");
    }
    let r = srv
        .http
        .put(format!("{url}/page"))
        .header("Origin", "http://127.0.0.1:9")
        .body("<p>x</p>");
    assert_eq!(r.send().await.unwrap().status(), 403);
}

/// `Host` is a loopback host, and a port if any, nothing else: a user part,
/// a path, an empty or odd port, a space or a second `Host` names another
/// authority, or none (#131). The same for a read and a write.
#[tokio::test]
async fn host_is_a_strict_authority() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let routes = || {
        [
            srv.http.get(format!("{}/forms", srv.url)),
            srv.http
                .post(format!("{}/forms/q/answers", srv.url))
                .body(r#"{"comment":"x"}"#),
        ]
    };
    for host in [
        "localhost:1@example.com",
        "127.0.0.1:7777/x",
        "localhost:7777?x",
        "localhost:7777#x",
        "localhost:",
        "localhost:abc",
        "localhost:0",
        "localhost:07777",
        "localhost:65536",
        "localhost :7777",
        "[::1]x",
    ] {
        for req in routes() {
            let res = req.header("host", host).send().await.unwrap();
            assert_eq!(res.status(), 403, "{host}");
            let body: Value = res.json().await.unwrap();
            assert_eq!(body["error"]["code"], "forbidden_origin", "{host}: {body}");
        }
    }
    for req in routes() {
        let req = req
            .header("host", "localhost")
            .header("host", "example.com");
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 403, "two Host");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "forbidden_origin", "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("one Host header"), "{body}");
    }
    for host in [
        "localhost",
        "localhost:7777",
        "127.0.0.1:7777",
        "[::1]:7777",
    ] {
        for req in routes() {
            let res = req.header("host", host).send().await.unwrap();
            assert!(res.status().is_success(), "{host}: {}", res.status());
        }
    }
}

/// A refused `Host` is quoted cut to 64 characters and escaped: a client
/// does not write what it wants into the answer nor into the log (#135).
#[tokio::test]
async fn a_refused_host_is_cut_and_escaped() {
    let dir = tempfile::tempdir().unwrap();
    let (_serfa, url, _) = binary(dir.path()).await;
    let long = "a".repeat(10 << 10);
    for (host, quoted) in [
        (long.as_str(), format!("host \"{}\"… ", &long[..64])),
        // 64 exactly: whole, without the mark of a cut.
        (&long[..64], format!("host \"{}\" ", &long[..64])),
        (
            "evil\texample.com",
            r#"host "evil\texample.com" "#.to_owned(),
        ),
    ] {
        let res = Client::new()
            .get(format!("{url}/forms"))
            .header("host", HeaderValue::from_str(host).unwrap())
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 403);
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "forbidden_origin", "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        // A failure shows the start: the whole would be 10 KiB.
        let start: String = message.chars().take(150).collect();
        assert!(
            message.starts_with(&quoted) && message.len() < 150,
            "{} bytes: {start}",
            message.len()
        );
    }
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(
        log.contains(" 403 forbidden_origin GET \"/forms\""),
        "{log}"
    );
    assert!(!log.contains(&long[..65]) && !log.contains('\t'), "{log}");
}

/// A target in absolute form names its own host, which RFC 9112 puts
/// before `Host`. serfa is no proxy: it refuses any, its own name included,
/// and still serves the origin form (#135).
#[tokio::test]
async fn a_target_in_absolute_form_is_refused() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let host = srv.url.strip_prefix("http://").unwrap();
    let send = async |target: &str| {
        let mut conn = tokio::net::TcpStream::connect(host).await.unwrap();
        let token = &srv.token;
        conn.write_all(
            format!(
                "GET {target} HTTP/1.1\r\nHost: {host}\r\n\
                 Authorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut response = String::new();
        #[allow(clippy::disallowed_methods, reason = "bounded by the timeout")]
        let read = conn.read_to_string(&mut response);
        tokio::time::timeout(std::time::Duration::from_secs(10), read)
            .await
            .unwrap()
            .unwrap();
        response
    };
    for target in [
        "http://example.com/forms".to_owned(),
        format!("http://{host}/forms"),
    ] {
        let response = send(&target).await;
        assert!(
            response.starts_with("HTTP/1.1 403 "),
            "{target}: {response}"
        );
        assert!(
            response.contains("forbidden_origin"),
            "{target}: {response}"
        );
    }
    let response = send("/forms").await;
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
}

#[tokio::test]
async fn page() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;

    let get = async |id: &str| {
        let r = srv
            .http
            .get(format!("{}/forms/{id}/page", srv.url))
            .send()
            .await
            .unwrap();
        let ctype = r
            .headers()
            .get("content-type")
            .map(|v| v.to_str().unwrap().to_owned());
        (
            r.status(),
            ctype.unwrap_or_default(),
            r.text().await.unwrap(),
        )
    };

    assert_eq!(get("q").await.0, 404, "no page yet");
    assert_eq!(srv.put_page("nope", "<p>x</p>".into()).await, 404);
    assert_eq!(srv.put_page("q", String::new()).await, 400);
    assert_eq!(srv.put_page("q", "<p>v1</p>".into()).await, 200);
    assert_eq!(srv.put_page("q", "<p>v2</p>".into()).await, 200);
    let (code, ctype, body) = get("q").await;
    assert_eq!((code.as_u16(), body.as_str()), (200, "<p>v2</p>"));
    assert_eq!(ctype, "text/html; charset=utf-8");
    assert_eq!(
        srv.put_page("q", "x".repeat(serfa_core::MAX_PAGE_BYTES + 1))
            .await,
        413
    );

    // The page is stored but stays out of the question JSON.
    let q = srv
        .http
        .get(format!("{}/forms/q", srv.url))
        .send()
        .await
        .unwrap();
    assert!(
        !q.text().await.unwrap().contains("v2"),
        "page leaked into question JSON"
    );
    let page: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT page FROM questions WHERE id = 'q'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(page, "<p>v2</p>");
}

#[tokio::test]
async fn events() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    assert_eq!(srv.post("q", r#"{"comment":"before"}"#).await, 201);

    let r = srv
        .http
        .get(format!("{}/forms/nope/events", srv.url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);

    // From the start: answers already posted come first, so none is missed.
    let mut stream = Events::open(&srv, "").await;
    let (id, a) = stream.next().await;
    assert_eq!((id.as_str(), &a["comment"]), ("1", &json!("before")));
    assert_eq!(srv.post("q", r#"{"answer":1}"#).await, 201);
    let (id, a) = stream.next().await;
    assert_eq!(
        (id.as_str(), &a["answer"], &a["valid"]),
        ("2", &json!(1), &json!(true))
    );

    // after=N skips the answers already seen (re-arming a watch).
    let mut stream = Events::open(&srv, "?after=2").await;
    assert_eq!(srv.post("q", r#"{"comment":"third"}"#).await, 201);
    let (id, a) = stream.next().await;
    assert_eq!((id.as_str(), &a["comment"]), ("3", &json!("third")));
}

/// `after=N` (#79): the rest of the history, then the new answers, in
/// order, each once, under its position.
#[tokio::test]
async fn events_after_n_send_the_rest_once() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    for body in [r#"{"answer":1}"#, r#"{"answer":2}"#, r#"{"answer":3}"#] {
        assert_eq!(srv.post("q", body).await, 201);
    }
    let mut stream = Events::open(&srv, "?after=1").await;
    let mut next = async || {
        let (id, a) = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("an event");
        (id, a["answer"].clone())
    };
    assert_eq!(next().await, ("2".into(), json!(2)));
    assert_eq!(next().await, ("3".into(), json!(3)));
    assert_eq!(srv.post("q", r#"{"answer":4}"#).await, 201);
    assert_eq!(next().await, ("4".into(), json!(4)));
    // A repeated answer would come before this one.
    assert_eq!(srv.post("q", r#"{"answer":5}"#).await, 201);
    assert_eq!(next().await, ("5".into(), json!(5)));
}

struct Events {
    res: reqwest::Response,
    buf: String,
}

impl Events {
    async fn open(srv: &Server, query: &str) -> Self {
        let res = srv
            .http
            .get(format!("{}/forms/q/events{query}", srv.url))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-type"], "text/event-stream");
        Self {
            res,
            buf: String::new(),
        }
    }

    /// Reads one event: its id and its decoded data.
    async fn next(&mut self) -> (String, Value) {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let event: String = self.buf.drain(..end + 2).collect();
                let field = |name: &str| {
                    event
                        .lines()
                        .find_map(|l| l.strip_prefix(name))
                        .unwrap_or_default()
                        .to_owned()
                };
                return (
                    field("id: "),
                    serde_json::from_str(&field("data: ")).unwrap(),
                );
            }
            let chunk = self.res.chunk().await.unwrap().expect("stream closed");
            self.buf.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }
}

/// Creates a question with an empty schema.
async fn create(srv: &Server, id: &str) {
    let body = json!({"id": id, "schema": {}});
    let (status, q) = srv.post_json("/forms", body).await;
    assert_eq!(status, 201, "{q}");
}

/// `GET /proof` (#17): without a token, serfa proves it holds its own, so
/// a client checks the server before sending the token. A proof is never
/// the key of a question, whatever its id.
#[tokio::test]
async fn proof() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let challenge = "ab".repeat(32);
    let url = format!("{}/proof?challenge={challenge}", srv.url);
    let r = srv.anon.get(&url).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.unwrap();
    // Bound to the challenge, the token and the address the client reached.
    let addr = srv.url.strip_prefix("http://").unwrap();
    let proof = serfa::token::proof(&srv.token, &challenge, addr);
    assert_eq!(body, json!({ "proof": proof }));
    let mac = |key: &str, message: &str| {
        let mac = hmac_sha256::HMAC::mac(message, key);
        mac.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let key = format!("serfa-proof:{}", srv.token);
    assert_eq!(proof, mac(&key, &format!("{challenge} {addr}")));
    assert_ne!(
        proof,
        serfa::token::proof(&srv.token, &challenge, "[::1]:7777")
    );
    assert_ne!(proof, serfa::token::question_key(&srv.token, &challenge));
    // A proof opens nothing.
    let r = srv
        .anon
        .get(format!("{}/forms", srv.url))
        .bearer_auth(&proof)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let twice = format!("?challenge={challenge}&challenge={challenge}");
    for bad in ["", "?challenge=ab", "?challenge=zz", "?other=1", &twice] {
        let r = srv
            .anon
            .get(format!("{}/proof{bad}", srv.url))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400, "{bad}");
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["error"]["code"], "request_invalid", "{body}");
    }
    let r = srv
        .anon
        .get(&url)
        .header("Host", "evil.example:7777")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

/// Every error has the body of `docs/errors.md`: `code`, `message` and
/// `request_id`.
#[tokio::test]
async fn error_contract() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;

    async fn check(res: reqwest::Response, status: u16, code: &str) -> Value {
        assert_eq!(res.status(), status, "{code}");
        let ct = res.headers()["content-type"].to_str().unwrap().to_owned();
        assert_eq!(ct, "application/json", "{code}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], code, "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .is_some_and(|m| !m.is_empty())
        );
        assert!(
            body["error"]["request_id"]
                .as_str()
                .is_some_and(|m| !m.is_empty())
        );
        body
    }
    let url = |path: &str| format!("{}{path}", srv.url);

    let res = srv.http.get(url("/forms/nope")).send().await.unwrap();
    check(res, 404, "form_not_found").await;
    let res = srv.http.get(url("/forms/q/page")).send().await.unwrap();
    check(res, 404, "page_not_found").await;
    let res = srv.http.get(url("/nowhere")).send().await.unwrap();
    check(res, 404, "route_not_found").await;
    let res = srv.http.delete(url("/forms/q")).send().await.unwrap();
    assert!(res.headers().contains_key("allow"), "{:?}", res.headers());
    check(res, 405, "method_not_allowed").await;
    let res = srv.http.post(url("/forms/q/answers")).body("{").send();
    check(res.await.unwrap(), 400, "request_invalid").await;
    let res = srv.http.post(url("/forms/q/answers")).body("{}").send();
    check(res.await.unwrap(), 422, "answer_empty").await;
    let res = srv.http.put(url("/forms/q/page")).body("").send();
    check(res.await.unwrap(), 400, "request_invalid").await;
    let res = srv.anon.get(url("/forms")).send().await.unwrap();
    check(res, 401, "unauthorized").await;
    let res = srv
        .http
        .post(url("/forms/q/answers"))
        .header("origin", "http://evil.example");
    check(
        res.body("{}").send().await.unwrap(),
        403,
        "forbidden_origin",
    )
    .await;

    // A body too large. (Far over the transport limit, the server answers
    // before reading it all, and the client may see a reset instead: the
    // limit and its Connection: close are tested in http_inputs.)
    let res = srv
        .http
        .put(url("/forms/q/page"))
        .body("x".repeat((1 << 20) + 1))
        .send();
    check(res.await.unwrap(), 413, "payload_too_large").await;

    // Two requests, two ids.
    let a = srv.http.get(url("/forms/nope")).send().await.unwrap();
    let b = srv.http.get(url("/forms/nope")).send().await.unwrap();
    let (a, b) = (
        check(a, 404, "form_not_found").await,
        check(b, 404, "form_not_found").await,
    );
    assert_ne!(a["error"]["request_id"], b["error"]["request_id"]);

    // What a creation refuses.
    for (body, status, code) in [
        (json!({"id": "q", "schema": {}}), 409, "form_exists"),
        (json!({"id": "", "schema": {}}), 400, "request_invalid"),
        (
            json!({"id": "s", "schema": {"type": 42}}),
            422,
            "schema_invalid",
        ),
    ] {
        let res = srv.http.post(url("/forms")).body(body.to_string());
        check(res.send().await.unwrap(), status, code).await;
    }
}

/// HTTP inputs (#11): what the answer route refuses, and how.
#[tokio::test]
async fn http_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let answers = format!("{}/forms/q/answers", srv.url);

    async fn refused(res: reqwest::Response, status: u16, code: &str, path: Option<&str>) {
        assert_eq!(res.status(), status, "{code} {path:?}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], code, "{body}");
        if let Some(path) = path {
            assert_eq!(body["error"]["details"][0]["path"], path, "{body}");
        }
    }
    let post = |body: Vec<u8>| srv.http.post(&answers).body(body).send();

    for body in [
        &b""[..],
        b"{",
        br#"{"comment":"a"} garbage"#,
        br#"{"answer":"\ud800"}"#,
        b"{\"comment\":\"\xff\"}",
        b"[1]",
    ] {
        refused(
            post(body.to_vec()).await.unwrap(),
            400,
            "request_invalid",
            None,
        )
        .await;
    }
    let cases: [(&str, &str); 11] = [
        (r#"{"answer":{"x":5,"x":"ok"}}"#, "/answer/x"),
        (
            r#"{"answer":[{"a":{"b/c":1,"b/c":2}}]}"#,
            "/answer/0/a/b~1c",
        ),
        (r#"{"anwser":{"color":"blue"},"comment":"x"}"#, "/anwser"),
        (r#"{"a/b~":1}"#, "/a~1b~0"),
        (r#"{"comment":"\u0000","comment":"ok"}"#, "/comment"),
        (r#"{"answer":1,"answer":null}"#, "/answer"),
        (r#"{"comment":"\ud800"}"#, "/comment"),
        (r#"{"comment":null}"#, "/comment"),
        (r#"{"comment":3}"#, "/comment"),
        (r#"{"comment":"a\u001b[31m"}"#, "/comment"),
        (r#"{"comment":"a\u0000"}"#, "/comment"),
    ];
    for (body, path) in cases {
        let res = post(body.into()).await.unwrap();
        refused(res, 400, "request_invalid", Some(path)).await;
    }
    let long = format!(r#"{{"comment":"{}"}}"#, "a".repeat(65 << 10));
    refused(
        post(long.into()).await.unwrap(),
        400,
        "request_invalid",
        Some("/comment"),
    )
    .await;

    // A body over 1 MiB is refused, and the client's next request still goes through.
    let huge = format!(r#"{{"answer":"{}"}}"#, "a".repeat(1 << 20));
    let res = post(huge.into()).await.unwrap();
    assert_eq!(res.headers()["connection"], "close");
    refused(res, 413, "payload_too_large", None).await;
    let res = srv
        .http
        .get(format!("{}/forms/q", srv.url))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);

    // `answer: null` counts as absent; a comment alone is an answer.
    let res = post(br#"{"answer":null,"comment":"line\n\tline"}"#.to_vec())
        .await
        .unwrap();
    assert_eq!(res.status(), 201);

    // Rejections before the handler use the error contract too.
    let res = srv
        .http
        .get(format!("{}/forms/q/events?after=x", srv.url))
        .send();
    refused(res.await.unwrap(), 400, "request_invalid", None).await;
    let res = srv.http.get(format!("{}/forms/%FF", srv.url)).send();
    refused(res.await.unwrap(), 400, "request_invalid", None).await;
    // A preflight carries no token: 401, and the browser sends nothing.
    let res = srv.anon.request(Method::OPTIONS, &answers).send();
    refused(res.await.unwrap(), 401, "unauthorized", None).await;
    let res = srv
        .http
        .get(format!("{}/forms/q/events?after=1&after=2", srv.url))
        .send();
    refused(res.await.unwrap(), 400, "request_invalid", Some("/after")).await;
}

/// An internal error tells the client its request id, never its cause.
#[tokio::test]
async fn internal_error_hides_its_cause() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;
    // Break the store under the running server.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE answers")
        .unwrap();

    let res = srv
        .http
        .get(format!("{}/forms/q", srv.url))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 500);
    let body = res.text().await.unwrap();
    let error: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(error["error"]["code"], "internal", "{body}");
    assert!(
        error["error"]["request_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    for leak in ["answers", "table", "serfa.db", dir.path().to_str().unwrap()] {
        assert!(!body.contains(leak), "{leak} leaks in {body}");
    }
}

/// The id rule (#11) binds new questions; a question stored
/// before the rule keeps its id and stays reachable.
#[tokio::test]
async fn id_rule() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    for id in ["a/b", "..", "50%", "a b", "é"] {
        let body = json!({"id": id, "schema": {}});
        let (status, body) = srv.post_json("/forms", body).await;
        assert_eq!(status, 400, "{id}: {body}");
        assert_eq!(body["error"]["code"], "request_invalid", "{body}");
        assert_eq!(body["error"]["details"][0]["path"], "/id", "{body}");
    }

    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO questions (id, schema, created_at) VALUES ('a b', '{}', '2026-11-01T00:00:00Z')",
            [],
        )
        .unwrap();
    let url = format!("{}/forms/a%20b", srv.url);
    assert_eq!(srv.http.get(&url).send().await.unwrap().status(), 200);
    let res = srv
        .http
        .post(format!("{url}/answers"))
        .body(r#"{"comment":"late"}"#)
        .send();
    assert_eq!(res.await.unwrap().status(), 201);
}

/// Storage (#11, #17): files only their owner reads, one serfa per base,
/// and a base it cannot serve leaves serfa up, degraded, saying why.
#[tokio::test]
async fn storage() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("data").join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;
    assert_eq!(srv.post("q", r#"{"comment":"x"}"#).await, 201);
    assert_eq!(mode(db.parent().unwrap()), 0o700);
    for file in ["serfa.db", "serfa.db-wal", "serfa.db-shm", "token"] {
        assert_eq!(mode(&db.with_file_name(file)), 0o600, "{file}");
    }
    let version: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7);

    // A second serfa on the same base starts degraded.
    let second = start(&db).await;
    degraded(&second).await;

    // A base other accounts could read is closed to 0600.
    let old = dir.path().join("old").join("serfa.db");
    drop(serfa::App::open(&old));
    for file in ["serfa.db", "serfa.db-wal"] {
        let path = old.with_file_name(file);
        if path.exists() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
    }
    drop(serfa::App::open(&old));
    assert_eq!(mode(&old), 0o600);

    // Not a database, or one a newer serfa made: degraded.
    let garbage = dir.path().join("garbage").join("serfa.db");
    std::fs::create_dir_all(garbage.parent().unwrap()).unwrap();
    std::fs::write(&garbage, "not a database, only text that goes on and on").unwrap();
    degraded(&start(&garbage).await).await;
    let newer = dir.path().join("newer").join("serfa.db");
    std::fs::create_dir_all(newer.parent().unwrap()).unwrap();
    rusqlite::Connection::open(&newer)
        .unwrap()
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    degraded(&start(&newer).await).await;

    // A base this account cannot write, a folder it cannot create, a token
    // that is not one: degraded too, never an exit.
    let readonly = dir.path().join("readonly").join("serfa.db");
    drop(serfa::App::open(&readonly));
    std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o400)).unwrap();
    degraded(&start(&readonly).await).await;
    let file = dir.path().join("a-file");
    std::fs::write(&file, "").unwrap();
    degraded(&start(&file.join("serfa.db")).await).await;
    let token = dir.path().join("token-garbage").join("serfa.db");
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    std::fs::write(token.with_file_name("token"), "not a token").unwrap();
    degraded(&start(&token).await).await;

    // Symbolic links are refused, not followed: the target keeps its mode,
    // a dangling link creates nothing.
    use std::os::unix::fs::symlink;
    let elsewhere = dir.path().join("elsewhere.db");
    drop(serfa::App::open(&elsewhere));
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o644)).unwrap();
    let linked = dir.path().join("linked").join("serfa.db");
    std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
    symlink(&elsewhere, &linked).unwrap();
    let app = serfa::App::open(&linked);
    assert!(app.degraded.as_deref().unwrap().contains("symbolic link"));
    assert_eq!(mode(&elsewhere), 0o644);
    let dangling = dir.path().join("dangling").join("serfa.db");
    std::fs::create_dir_all(dangling.parent().unwrap()).unwrap();
    symlink(dir.path().join("nowhere.db"), &dangling).unwrap();
    degraded(&start(&dangling).await).await;
    assert!(!dir.path().join("nowhere.db").exists());
    let token_link = dir.path().join("token-link").join("serfa.db");
    std::fs::create_dir_all(token_link.parent().unwrap()).unwrap();
    symlink(
        db.with_file_name("token"),
        token_link.with_file_name("token"),
    )
    .unwrap();
    let app = serfa::App::open(&token_link);
    let cause = app.degraded.as_deref().unwrap();
    assert!(cause.contains("symbolic link"), "{cause}");
    assert_eq!(
        cause.matches("token-link").count(),
        1,
        "the path once: {cause}"
    );

    // A SQLite base that is not serfa's is not adopted; a refused base is
    // left as it was (not turned to WAL).
    let foreign = dir.path().join("foreign").join("serfa.db");
    std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
    rusqlite::Connection::open(&foreign)
        .unwrap()
        .execute_batch("CREATE TABLE questions (id TEXT, foo TEXT)")
        .unwrap();
    let app = serfa::App::open(&foreign);
    assert!(
        app.degraded
            .as_deref()
            .unwrap()
            .contains("not a serfa base")
    );
    drop(app);
    let journal: String = rusqlite::Connection::open(&newer)
        .unwrap()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal, "delete");

    // A refused base in WAL keeps its -wal: the check reads it read-only,
    // and nothing copies it into the base on close.
    // The base and its -wal are copied while their writer is open, as a
    // process that died leaves them.
    let live = dir.path().join("wal-live").join("serfa.db");
    drop(serfa::App::open(&live));
    let writer = rusqlite::Connection::open(&live).unwrap();
    writer
        .execute_batch("PRAGMA wal_autocheckpoint = 0; PRAGMA user_version = 8;")
        .unwrap();
    let walled = dir.path().join("walled").join("serfa.db");
    std::fs::create_dir_all(walled.parent().unwrap()).unwrap();
    for file in ["serfa.db", "serfa.db-wal"] {
        std::fs::copy(live.with_file_name(file), walled.with_file_name(file)).unwrap();
    }
    drop(writer);
    let bytes = |p: &Path| std::fs::read(p).unwrap();
    let (base, wal) = (
        bytes(&walled),
        bytes(&walled.with_file_name("serfa.db-wal")),
    );
    assert!(!wal.is_empty());
    let app = serfa::App::open(&walled);
    assert!(app.degraded.as_deref().unwrap().contains("newer serfa"));
    drop(app);
    assert!(bytes(&walled) == base, "the base is untouched");
    assert!(
        bytes(&walled.with_file_name("serfa.db-wal")) == wal,
        "its -wal too"
    );

    // A base with two names (a hard link) is refused: the lock is on a name.
    let named = dir.path().join("named").join("serfa.db");
    drop(serfa::App::open(&named));
    std::fs::hard_link(&named, named.with_file_name("other.db")).unwrap();
    let app = serfa::App::open(&named);
    assert!(app.degraded.as_deref().unwrap().contains("hard links"));
    // A link in place of the lock file says to replace it, not to move -data.
    let locked = dir.path().join("lock-link").join("serfa.db");
    std::fs::create_dir_all(locked.parent().unwrap()).unwrap();
    symlink(&elsewhere, locked.with_file_name("serfa.db.lock")).unwrap();
    let app = serfa::App::open(&locked);
    let cause = app.degraded.as_deref().unwrap();
    assert!(cause.contains("replace it with the file"), "{cause}");

    // A base another program holds at startup (a rollback-journal base, as
    // sqlite3 makes it; in WAL a reader is not blocked): said so, not
    // "damaged".
    let held = dir.path().join("held").join("serfa.db");
    std::fs::create_dir_all(held.parent().unwrap()).unwrap();
    let holder = rusqlite::Connection::open(&held).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let app = serfa::App::open(&held);
    let cause = app.degraded.as_deref().unwrap();
    assert!(
        cause.contains("holds it locked") && !cause.contains("damaged"),
        "{cause}"
    );
    drop(holder);

    // A base of before the schema version (main's tables, user_version 0)
    // keeps its data.
    let v0 = dir.path().join("v0").join("serfa.db");
    std::fs::create_dir_all(v0.parent().unwrap()).unwrap();
    let conn = rusqlite::Connection::open(&v0).unwrap();
    conn.execute_batch(
        "CREATE TABLE questions (id TEXT PRIMARY KEY, schema TEXT NOT NULL,
            created_at TEXT NOT NULL, page TEXT);
         CREATE TABLE answers (seq INTEGER PRIMARY KEY AUTOINCREMENT,
            question_id TEXT NOT NULL REFERENCES questions(id), answer TEXT,
            comment TEXT NOT NULL DEFAULT '', valid INTEGER NOT NULL DEFAULT 1,
            errors TEXT NOT NULL DEFAULT '[]', created_at TEXT NOT NULL);
         INSERT INTO questions VALUES ('old', '{}', '2026-11-01T00:00:00Z', NULL);",
    )
    .unwrap();
    drop(conn);
    let srv = start(&v0).await;
    let res = srv
        .http
        .get(format!("{}/forms/old", srv.url))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(srv.post("old", r#"{"comment":"x"}"#).await, 201);
}

/// What restarts serfa here: the systemd user unit on Linux
/// (`packaging/linux/serfa.service`), the formula's service elsewhere.
const RESTART: &str = if cfg!(target_os = "linux") {
    "systemctl --user restart serfa"
} else {
    "brew services restart serfa"
};

/// Why serfa starts degraded on `db`.
fn cause(db: &Path) -> String {
    serfa::App::open(db).degraded.unwrap().to_string()
}

#[test]
fn a_base_already_in_use_says_how_to_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let _first = serfa::App::open(&db);
    assert_eq!(
        cause(&db),
        format!(
            "storage unavailable: {}: another serfa uses this base; stop it, or give this one another -data, then restart serfa ({RESTART})",
            db.display()
        )
    );
}

#[test]
fn a_linked_base_says_how_to_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    std::os::unix::fs::symlink(dir.path().join("elsewhere.db"), &db).unwrap();
    assert_eq!(
        cause(&db),
        format!(
            "storage unavailable: {}: is a symbolic link; serfa does not follow symbolic links: point -data at the real file, then restart serfa ({RESTART})",
            db.display()
        )
    );
}

#[test]
fn a_bad_token_says_how_to_restart() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    std::fs::write(&token, "not a token").unwrap();
    assert_eq!(
        cause(&dir.path().join("serfa.db")),
        format!(
            "{}: not a serfa token (64 hex digits); delete it to get a new one, then restart serfa ({RESTART})",
            token.display()
        )
    );
}

/// A degraded serfa answers every request 503 storage_unavailable, a read
/// as a write, without the base's path.
async fn degraded(srv: &Server) {
    for (method, path) in [(Method::GET, "/forms"), (Method::POST, "/forms")] {
        let res = srv
            .http
            .request(method, format!("{}{path}", srv.url))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 503, "{path}");
        let body = res.text().await.unwrap();
        let error: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(error["error"]["code"], "storage_unavailable", "{body}");
        assert!(
            !body.contains("serfa.db") && !body.contains("token"),
            "{body}"
        );
    }
}

/// `POST /forms`, Bearer only.
#[tokio::test]
async fn create_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let url = format!("{}/forms", srv.url);
    let post = async |client: &Client, body: String| {
        let res = client.post(&url).body(body).send().await.unwrap();
        let status = res.status().as_u16();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        (status, body)
    };
    let schema =
        r#"{"type":"object","properties":{"zeta":{"type":"string"},"alpha":{"type":"string"}}}"#;

    // Created: the question, its schema in the order sent.
    let (status, q) = post(&srv.http, format!(r#"{{"id":"q1","schema":{schema}}}"#)).await;
    assert_eq!(status, 201, "{q}");
    assert_eq!(q["id"], "q1");
    assert_eq!(q["answers"], json!([]));
    assert!(q["created_at"].as_str().unwrap().ends_with('Z'));
    let keys: Vec<&String> = q["schema"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["zeta", "alpha"]);
    // Readable at once.
    let res = srv.http.get(format!("{url}/q1")).send().await.unwrap();
    assert_eq!(res.status(), 200);

    // Every refusal, with its code and the faulty part.
    for (body, status, code, path) in [
        (r#"{"id":"q1","schema":{}}"#, 409, "form_exists", None),
        (
            r#"{"id":"q2","schema":{"type":42}}"#,
            422,
            "schema_invalid",
            None,
        ),
        (
            r#"{"id":"a/b","schema":{}}"#,
            400,
            "request_invalid",
            Some("/id"),
        ),
        (r#"{"schema":{}}"#, 400, "request_invalid", Some("/id")),
        (r#"{"id":"q3"}"#, 400, "request_invalid", Some("/schema")),
        (
            r#"{"id":3,"schema":{}}"#,
            400,
            "request_invalid",
            Some("/id"),
        ),
        (
            r#"{"id":"q3","schema":{},"page":"x"}"#,
            400,
            "request_invalid",
            Some("/page"),
        ),
        (
            r#"{"id":"q3","id":"q4","schema":{}}"#,
            400,
            "request_invalid",
            Some("/id"),
        ),
        ("[]", 400, "request_invalid", Some("")),
        (
            r#"{"id":"q3","schema":{}} trailing"#,
            400,
            "request_invalid",
            Some(""),
        ),
        // Merged in silence otherwise: refused, at any depth.
        (
            r#"{"id":"q3","schema":{"type":"object","type":"string"}}"#,
            400,
            "request_invalid",
            Some("/schema/type"),
        ),
        (
            r#"{"id":"q3","schema":{"properties":{"a":{"x":1,"x":2}}}}"#,
            400,
            "request_invalid",
            Some("/schema/properties/a/x"),
        ),
    ] {
        let (got, e) = post(&srv.http, body.into()).await;
        assert_eq!(got, status, "{body}: {e}");
        assert_eq!(e["error"]["code"], code, "{body}: {e}");
        if let Some(path) = path {
            assert_eq!(e["error"]["details"][0]["path"], path, "{body}: {e}");
        }
    }
    let big = format!(
        r#"{{"id":"big","schema":{{"description":"{}"}}}}"#,
        "x".repeat(1 << 20)
    );
    assert_eq!(post(&srv.http, big).await.0, 413);

    // Bearer only: neither nothing, nor a page key, nor the dashboard key.
    let body = || r#"{"id":"q5","schema":{}}"#.to_owned();
    assert_eq!(post(&srv.anon, body()).await.0, 401);
    let key = serfa::token::question_key(&srv.token, "q5");
    let res = srv
        .anon
        .post(&url)
        .header("Cookie", format!("serfa_key={key}"))
        .body(body());
    assert_eq!(res.send().await.unwrap().status(), 401);
    let key = serfa::token::question_key(&srv.token, "q1");
    let res = srv
        .anon
        .post(&url)
        .header("Cookie", format!("serfa_key={key}"))
        .body(body());
    assert_eq!(res.send().await.unwrap().status(), 401);
    let dashboard = serfa::token::dashboard_key(&srv.token);
    let res = srv.anon.post(&url).bearer_auth(dashboard).body(body());
    assert_eq!(res.send().await.unwrap().status(), 401);
    // A wrong token, a page key in the query, a foreign Origin.
    let res = srv.anon.post(&url).bearer_auth("0".repeat(64)).body(body());
    assert_eq!(res.send().await.unwrap().status(), 401);
    let key = serfa::token::question_key(&srv.token, "q5");
    let res = srv.anon.post(format!("{url}?key={key}")).body(body());
    assert_eq!(res.send().await.unwrap().status(), 401);
    let res = srv
        .http
        .post(&url)
        .header("Origin", "http://evil.example")
        .body(body());
    assert_eq!(res.send().await.unwrap().status(), 403);
    let res = srv.http.get(format!("{url}/q5")).send().await.unwrap();
    assert_eq!(res.status(), 404, "nothing was created");
}

/// `GET /admin/dump` and `POST /admin/restore` (`docs/cli.md`): an exact
/// copy of the base, and a restore that replaces it, Bearer only.
#[tokio::test]
async fn dump_and_restore() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let url = |path: &str| format!("{}{path}", srv.url);
    let created = |id: &str| format!(r#"{{"id":"{id}","schema":{{"type":"object"}}}}"#);
    for id in ["kept", "dropped"] {
        let res = srv
            .http
            .post(url("/forms"))
            .body(created(id))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
    }
    assert_eq!(
        srv.post("kept", r#"{"answer": {"b":1,  "a":2}}"#).await,
        201
    );
    assert_eq!(srv.put_page("kept", "<p>kept</p>".into()).await, 200);
    let read = async |id: &str| {
        let res = srv
            .http
            .get(url(&format!("/forms/{id}")))
            .send()
            .await
            .unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    };
    let kept = read("kept").await.1;
    let files = || {
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with("serfa.db") && n != "token")
            .collect();
        names.sort();
        names
    };

    // The dump: a SQLite file, and nothing left behind.
    let res = srv.http.get(url("/admin/dump")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "application/vnd.sqlite3");
    let copy = res.bytes().await.unwrap();
    assert!(copy.starts_with(b"SQLite format 3\0"));
    assert_eq!(files(), Vec::<String>::new());

    // The base moves on, then the copy comes back: all of it, nothing merged.
    assert_eq!(
        srv.post("kept", r#"{"comment":"after the dump"}"#).await,
        201
    );
    let res = srv
        .http
        .post(url("/forms"))
        .body(created("later"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let events = srv
        .http
        .get(url("/forms/kept/events"))
        .send()
        .await
        .unwrap();
    let restore = |body: Vec<u8>| srv.http.post(url("/admin/restore")).body(body).send();
    let res = restore(copy.to_vec()).await.unwrap();
    assert_eq!(res.status(), 200);
    let restored: Value = res.json().await.unwrap();
    assert_eq!(restored["forms"], 2);
    assert_eq!(restored["answers"], 1);
    assert_eq!(restored["pages"], 1);
    // Byte for byte, the stored JSON included.
    assert_eq!(read("kept").await.1, kept);
    assert_eq!(read("later").await.0, 404, "absent from the copy: gone");
    let res = srv.http.get(url("/forms/kept/page")).send().await.unwrap();
    assert_eq!(res.text().await.unwrap(), "<p>kept</p>");
    // The open stream closes once its answers are sent.
    let streamed = tokio::time::timeout(std::time::Duration::from_secs(5), events.text())
        .await
        .expect("the stream closes");
    assert_eq!(streamed.unwrap().matches("data:").count(), 2);

    // The previous base is in the .bak, 0600, beside the base; restoring it
    // undoes the restore.
    let backup = std::path::PathBuf::from(restored["backup"].as_str().unwrap());
    assert_eq!(backup.parent().unwrap(), dir.path());
    let name = backup.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("serfa.db.") && name.ends_with(".bak"),
        "{name}"
    );
    let mode = std::fs::metadata(&backup).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // The backup has a second answer. A watcher caught up on the current
    // base must close without replaying that answer from the replacement.
    let caught_up = srv
        .http
        .get(url("/forms/kept/events?after=1"))
        .send()
        .await
        .unwrap();
    assert_eq!(caught_up.status(), 200);
    let res = restore(std::fs::read(&backup).unwrap()).await.unwrap();
    assert_eq!(res.status(), 200);
    let previous = tokio::time::timeout(std::time::Duration::from_secs(5), caught_up.text())
        .await
        .expect("the old stream closes")
        .unwrap();
    assert!(previous.is_empty(), "{previous}");
    assert_eq!(read("later").await.0, 200);
    let (_, kept) = read("kept").await;
    assert!(kept.contains("after the dump"), "{kept}");

    // Not a serfa base, or a newer one: refused, nothing touched.
    let newer = dir.path().join("newer.db");
    let conn = rusqlite::Connection::open(&newer).unwrap();
    conn.execute_batch(
        "CREATE TABLE questions (id TEXT PRIMARY KEY, schema TEXT, created_at TEXT, page TEXT);
         CREATE TABLE answers (seq INTEGER PRIMARY KEY, question_id TEXT, answer TEXT, comment TEXT,
                               valid INTEGER, errors TEXT, created_at TEXT);
         PRAGMA user_version = 99;",
    )
    .unwrap();
    drop(conn);
    let other = dir.path().join("other.db");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE notes (x TEXT);")
        .unwrap();
    let before = files();
    for body in [
        b"not a base at all".to_vec(),
        std::fs::read(&newer).unwrap(),
        std::fs::read(&other).unwrap(),
        Vec::new(),
    ] {
        let res = restore(body).await.unwrap();
        assert_eq!(res.status(), 400);
        let e: Value = res.json().await.unwrap();
        assert_eq!(e["error"]["code"], "request_invalid", "{e}");
    }
    assert_eq!(read("later").await.0, 200, "the base is untouched");
    assert_eq!(files(), before, "no file left behind");

    // A base from before the schema had a version passes, migrated: made by
    // serfa, with its schema as it was when user_version was 0.
    let res = srv.http.get(url("/admin/dump")).send().await.unwrap();
    let older = dir.path().join("older.db");
    std::fs::write(&older, res.bytes().await.unwrap()).unwrap();
    rusqlite::Connection::open(&older)
        .unwrap()
        .execute_batch(
            "DROP TABLE closures; DROP TABLE follows; DROP TABLE supersedes;
             ALTER TABLE questions DROP COLUMN reopened_at;
             DROP TABLE standalone_files; DROP TABLE standalone_pages;
             ALTER TABLE answers DROP COLUMN provenance;
             PRAGMA user_version = 0;
             INSERT INTO questions VALUES ('old', '{}', '2026-11-01T10:00:00Z', NULL);",
        )
        .unwrap();
    let res = restore(std::fs::read(&older).unwrap()).await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(read("old").await.0, 200);
    let dumped = srv.http.get(url("/admin/dump")).send().await.unwrap();
    let dumped_file = dir.path().join("dumped.db");
    std::fs::write(&dumped_file, dumped.bytes().await.unwrap()).unwrap();
    let version: i64 = rusqlite::Connection::open(&dumped_file)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7);

    // A copy edited by hand, as the cleanup of docs/cli.md does with
    // sqlite3, whose foreign keys are off by default.
    assert_eq!(srv.post("old", r#"{"comment":"of old"}"#).await, 201);
    let res = srv.http.get(url("/admin/dump")).send().await.unwrap();
    let base = res.bytes().await.unwrap().to_vec();
    let edited = |name: &str, sql: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, &base).unwrap();
        // As the sqlite3 command does: foreign keys off.
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("PRAGMA foreign_keys = OFF; {sql}"))
            .unwrap();
        std::fs::read(&path).unwrap()
    };
    // A question deleted without its answers: refused, or a new question
    // with that id would inherit them.
    let orphans = edited("orphans.db", "DELETE FROM questions WHERE id = 'old'");
    let res = restore(orphans).await.unwrap();
    assert_eq!(res.status(), 400);
    let e: Value = res.json().await.unwrap();
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap()
            .contains("FOREIGN KEY"),
        "{e}"
    );
    // Only serfa's own definitions: a table rebuilt by hand (no key), a
    // generated column, a trigger or an index of its own is refused before
    // anything reads it.
    for (name, sql) in [
        (
            "rebuilt.db",
            "CREATE TABLE q2 AS SELECT * FROM questions; DROP TABLE questions;
             ALTER TABLE q2 RENAME TO questions;",
        ),
        (
            "generated.db",
            "DROP TABLE answers; DROP TABLE questions;
             CREATE TABLE questions (id TEXT PRIMARY KEY, created_at TEXT NOT NULL, page TEXT,
                 schema TEXT GENERATED ALWAYS AS (printf('%.*c', 400000000, 'x')) VIRTUAL);",
        ),
        (
            "trigger.db",
            "CREATE TRIGGER t AFTER INSERT ON answers BEGIN DELETE FROM answers; END;",
        ),
        ("index.db", "CREATE INDEX extra ON questions(schema);"),
    ] {
        let res = restore(edited(name, sql)).await.unwrap();
        assert_eq!(res.status(), 400, "{name}");
        let e: Value = res.json().await.unwrap();
        let message = e["error"]["message"].as_str().unwrap().to_owned();
        assert!(
            message.contains("defines what serfa does not") || message.contains("is missing"),
            "{name}: {e}"
        );
    }
    // Another page size, serfa's definitions kept: it loads, and the base
    // takes writes afterwards.
    let res = restore(edited("pages.db", "PRAGMA page_size = 8192; VACUUM;"))
        .await
        .unwrap();
    assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
    let res = srv
        .http
        .post(url("/forms"))
        .body(created("fresh"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let res = srv
        .http
        .post(url("/forms"))
        .body(created("old"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 409, "the key is back");
    assert_eq!(srv.post("old", r#"{"comment":"kept"}"#).await, 201);
    let (_, old) = read("old").await;
    assert!(old.contains("of old") && old.contains("kept"), "{old}");
    // A copy in WAL mode may keep its last writes in a -wal that did not
    // come: refused.
    let res = restore(edited("wal.db", "PRAGMA journal_mode = WAL;"))
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    let e: Value = res.json().await.unwrap();
    assert!(
        e["error"]["message"].as_str().unwrap().contains("WAL"),
        "{e}"
    );

    // A view where a table should be would run, here without end: refused
    // before it runs.
    let bomb = edited(
        "bomb.db",
        "DROP TABLE answers; DROP TABLE questions;
         CREATE TABLE answers (seq INTEGER PRIMARY KEY, question_id TEXT, answer TEXT,
             comment TEXT, valid INTEGER, errors TEXT, created_at TEXT);
         CREATE VIEW questions AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
             SELECT 'q' || i AS id, '{}' AS schema, 'x' AS created_at, NULL AS page FROM n;",
    );
    let res = srv
        .http
        .post(url("/admin/restore"))
        .timeout(std::time::Duration::from_secs(10))
        .body(bomb)
        .send()
        .await
        .expect("answered within 10 s");
    assert_eq!(res.status(), 400);
    // Rows serfa would never write: refused, the base untouched.
    for (name, sql, why) in [
        (
            "blob.db",
            "UPDATE questions SET schema = X'7B7D' WHERE id = 'old'",
            "unreadable row",
        ),
        (
            "not-json.db",
            "UPDATE questions SET schema = 'not json' WHERE id = 'old'",
            "the schema is not JSON",
        ),
        (
            "nul-id.db",
            "UPDATE questions SET id = 'ab' || char(0) || '/../x' WHERE id = 'old'",
            "holds a NUL",
        ),
        (
            "empty-id.db",
            "UPDATE questions SET id = '' WHERE id = 'old'",
            "the id is empty",
        ),
        (
            "big-page.db",
            "UPDATE questions SET page = printf('%.*c', 2097152, 'x') WHERE id = 'old'",
            "larger than",
        ),
        (
            "ref-to-nothing.db",
            "UPDATE questions SET schema = '{\"$ref\": \"#/$defs/none\"}' WHERE id = 'old'",
            "names nothing",
        ),
        (
            "no-compile.db",
            "UPDATE questions SET schema = '{\"type\": 12}' WHERE id = 'old'",
            "does not compile",
        ),
        (
            "bad-date.db",
            "UPDATE questions SET created_at = 'not a date' WHERE id = 'old'",
            "not an RFC 3339 instant",
        ),
        (
            "bad-answer.db",
            "UPDATE answers SET answer = '{bad'",
            "the answer is not JSON",
        ),
        ("bad-valid.db", "UPDATE answers SET valid = 7", "valid is 7"),
        (
            "big-seq.db",
            "UPDATE answers SET seq = 9223372036854775807 WHERE seq = (SELECT max(seq) FROM answers)",
            "is not between 1 and",
        ),
        (
            "negative-seq.db",
            "UPDATE answers SET seq = -5 WHERE seq = (SELECT max(seq) FROM answers)",
            "is not between 1 and",
        ),
        (
            "flaws.db",
            "UPDATE answers SET valid = 0, errors = '[]'",
            "valid and errors disagree",
        ),
    ] {
        let res = restore(edited(name, sql)).await.unwrap();
        assert_eq!(res.status(), 400, "{name}");
        let e: Value = res.json().await.unwrap();
        assert!(
            e["error"]["message"].as_str().unwrap().contains(why),
            "{name}: {e}"
        );
    }
    // Rows a serfa may have written before #46 restore as they are
    // (Baptou's choice): an id out of today's rule, a comment with ESC.
    let legacy = edited(
        "legacy.db",
        "UPDATE answers SET comment = 'old' || char(27) || '[31m';
         INSERT INTO questions VALUES ('a b/é', '{\"x-own\": 1}', '2026-11-01T10:00:00Z', NULL, NULL);",
    );
    let res = restore(legacy).await.unwrap();
    assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
    let res = srv.http.get(url("/forms")).send().await.unwrap();
    let listed: Value = res.json().await.unwrap();
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["id"] == "a b/é"),
        "{listed}"
    );
    // A schema too costly to compile (22 levels of doubled anyOf, a few
    // KiB that would take minutes and gigabytes): possible before #58
    // bounded it, so restored, never compiled, and quickly.
    let mut defs = serde_json::Map::new();
    for i in 0..22 {
        let next = format!("#/$defs/d{}", i + 1);
        defs.insert(
            format!("d{i}"),
            json!({"anyOf": [{"$ref": next}, {"$ref": next}]}),
        );
    }
    defs.insert("d22".into(), json!({}));
    let costly = json!({"$ref": "#/$defs/d0", "$defs": defs}).to_string();
    let costly = edited(
        "costly.db",
        &format!("UPDATE questions SET schema = '{costly}' WHERE id = 'old'"),
    );
    let started = std::time::Instant::now();
    let res = srv
        .http
        .post(url("/admin/restore"))
        .timeout(std::time::Duration::from_secs(10))
        .body(costly)
        .send()
        .await
        .expect("answered within 10 s");
    assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    // A copy in UTF-16: serfa writes UTF-8, and a lone surrogate would turn
    // into another character without a word. Made with serfa's own
    // definitions, taken from a dump.
    let utf16 = dir.path().join("utf16.db");
    {
        let from = rusqlite::Connection::open(dir.path().join("pages.db")).unwrap();
        let mut stmt = from
            .prepare(
                "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        let ddl: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let to = rusqlite::Connection::open(&utf16).unwrap();
        to.execute_batch("PRAGMA encoding = 'UTF-16le';").unwrap();
        for sql in ddl {
            to.execute_batch(&sql).unwrap();
        }
        to.execute_batch("PRAGMA user_version = 6;").unwrap();
    }
    let res = restore(std::fs::read(&utf16).unwrap()).await.unwrap();
    assert_eq!(res.status(), 400);
    let e: Value = res.json().await.unwrap();
    assert!(
        e["error"]["message"].as_str().unwrap().contains("UTF-16"),
        "{e}"
    );
    let res = srv.http.get(url("/forms")).send().await.unwrap();
    assert_eq!(res.status(), 200, "the list still reads");
    // The .bak files are 0600 from the start; no temporary file is left.
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".serfa-"), "{name} left behind");
        if name.ends_with(".bak") {
            let mode = entry.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }

    // Bearer only: neither nothing, nor the dashboard key, nor a page key.
    let dashboard = serfa::token::dashboard_key(&srv.token);
    let page = serfa::token::question_key(&srv.token, "kept");
    for (method, path) in [
        (Method::GET, "/admin/dump"),
        (Method::POST, "/admin/restore"),
    ] {
        let anon = srv
            .anon
            .request(method.clone(), url(path))
            .send()
            .await
            .unwrap();
        assert_eq!(anon.status(), 401, "{path}");
        let res = srv
            .anon
            .request(method.clone(), url(path))
            .bearer_auth(&dashboard);
        assert_eq!(res.send().await.unwrap().status(), 401, "{path}");
        let res = srv
            .anon
            .request(method, url(path))
            .header("Cookie", format!("serfa_key={page}"));
        assert_eq!(res.send().await.unwrap().status(), 401, "{path}");
    }
}

/// serfa no longer speaks MCP (contract v6): `/mcp` is an unknown route.
#[tokio::test]
async fn mcp_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
    for method in [Method::POST, Method::GET, Method::DELETE] {
        let res = srv
            .http
            .request(method.clone(), format!("{}/mcp", srv.url))
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(init)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 404, "{method}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "route_not_found", "{method}: {body}");
    }
}

/// Contract v7 names a form `form`: the addresses under `/questions` are
/// unknown routes, and a page link made before v7 opens nothing.
#[tokio::test]
async fn the_addresses_before_v7_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    for (method, path) in [
        (Method::GET, "/questions"),
        (Method::POST, "/questions"),
        (Method::GET, "/questions/q"),
        (Method::POST, "/questions/q/answers"),
        (Method::POST, "/questions/q/links"),
        (Method::PUT, "/questions/q/page"),
        (Method::GET, "/questions/q/events"),
    ] {
        let url = format!("{}{path}", srv.url);
        let code = async |req: reqwest::RequestBuilder| {
            let res = req.body("{}").send().await.unwrap();
            let status = res.status().as_u16();
            let body: Value = res.json().await.unwrap();
            (status, body["error"]["code"].as_str().unwrap().to_owned())
        };
        let answered = code(srv.http.request(method.clone(), &url)).await;
        assert_eq!(answered, (404, "route_not_found".into()), "{method} {path}");
        let key = serfa::token::question_key(&srv.token, "q");
        let answered = code(srv.anon.request(method, format!("{url}?key={key}"))).await;
        assert_eq!(answered, (401, "unauthorized".into()), "{path}");
    }
}

/// An inbox left open since before contract v7 forgets its key at any `401`:
/// its `GET /questions` gets `404` with the dashboard key, which opens no
/// other old address, and nobody else gets past the `401`.
#[tokio::test]
async fn an_inbox_open_since_before_v7_keeps_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let dashboard = serfa::token::dashboard_key(&srv.token);
    let asked = async |method: Method, path: &str, bearer: Option<&str>| {
        let mut req = srv.anon.request(method, format!("{}{path}", srv.url));
        if let Some(bearer) = bearer {
            req = req.bearer_auth(bearer);
        }
        req.body("{}").send().await.unwrap()
    };

    for path in ["/questions", "/questions?after=1"] {
        let res = asked(Method::GET, path, Some(&dashboard)).await;
        assert_eq!(res.status(), 404, "{path}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "route_not_found", "{path}: {body}");
    }

    let form = serfa::token::question_key(&srv.token, "q");
    for wrong in [None, Some("wrong"), Some(form.as_str())] {
        let res = asked(Method::GET, "/questions", wrong).await;
        assert_eq!(res.status(), 401, "{wrong:?}");
    }

    for (method, path) in [
        (Method::HEAD, "/questions"),
        (Method::POST, "/questions"),
        (Method::PUT, "/questions"),
        (Method::DELETE, "/questions"),
        (Method::GET, "/questions/"),
        (Method::GET, "/questions/q"),
        (Method::GET, "/questions/q/events"),
        (Method::POST, "/questions/q/answers"),
        (Method::POST, "/questions/q/links"),
        (Method::PUT, "/questions/q/page"),
        (Method::GET, "/pages"),
        (Method::PUT, "/pages/p"),
        (Method::DELETE, "/pages/p"),
        (Method::GET, "/admin/dump"),
        (Method::POST, "/admin/restore"),
        (Method::POST, "/forms/q/links"),
    ] {
        let res = asked(method.clone(), path, Some(&dashboard)).await;
        assert_eq!(res.status(), 401, "{method} {path}");
    }
}

/// A page link made before contract v7 leads to the new one, which still
/// checks its key: the redirect opens nothing by itself.
#[tokio::test]
async fn a_page_link_made_before_v7_leads_to_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let id = "q.1";
    create(&srv, id).await;
    let path = "q.1/page";
    let key = serfa::token::question_key(&srv.token, id);
    let still = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (query, status) in [
        (format!("?key={key}"), 200),
        ("?key=wrong".into(), 401),
        (String::new(), 401),
    ] {
        let old = format!("{}/questions/{path}{query}", srv.url);
        let res = still.get(&old).send().await.unwrap();
        assert_eq!(res.status(), 307, "{old}");
        assert_eq!(
            res.headers()["location"],
            format!("/forms/{path}{query}").as_str()
        );
        let followed = srv.anon.get(&old).send().await.unwrap();
        assert_eq!(followed.status(), status, "{old}");
        assert_eq!(followed.headers().contains_key("set-cookie"), status == 200);
    }
}

/// A page stored before contract v7 calls the new addresses once its base is
/// opened, or its copy restored. Only its scripts change.
#[tokio::test]
async fn a_page_made_before_v7_calls_the_new_addresses() {
    let old = r#"<!doctype html><p>POST /questions/{id}/answers</p>
<SCRIPT>const id = location.pathname.match(/^\/questions\/(.+)\/page$/)[1];
fetch(`/questions/${id}/answers`); fetch(`${base}/questions/${id}`);
const elsewhere = ["https://stackoverflow.com/questions/1", "docs/questions/", "https:\/\/a.b\/questions\/2"];
</SCRIPT><p>İ /questions/ é</p><script>"/questions/" // never closed"#;
    let new = r#"<!doctype html><p>POST /questions/{id}/answers</p>
<SCRIPT>const id = location.pathname.match(/^\/forms\/(.+)\/page$/)[1];
fetch(`/forms/${id}/answers`); fetch(`${base}/forms/${id}`);
const elsewhere = ["https://stackoverflow.com/questions/1", "docs/questions/", "https:\/\/a.b\/questions\/2"];
</SCRIPT><p>İ /questions/ é</p><script>"/forms/" // never closed"#;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("serfa.db");
    drop(serfa::sqlite::SqliteStore::open(&base).unwrap());
    let sql = rusqlite::Connection::open(&base).unwrap();
    let insert = "INSERT INTO questions (id, schema, created_at, page) VALUES (?1, '{}', '2026-12-20T10:00:00Z', ?2)";
    sql.execute(insert, ["old", old]).unwrap();
    sql.execute(insert, rusqlite::params!["none", None::<String>])
        .unwrap();
    sql.execute_batch("PRAGMA user_version = 5; PRAGMA journal_mode = DELETE;")
        .unwrap();
    drop(sql);
    let copy = std::fs::read(&base).unwrap();
    let page = async |srv: &Server| {
        let res = srv.http.get(format!("{}/forms/old/page", srv.url)).send();
        res.await.unwrap().text().await.unwrap()
    };

    let opened = start(&base).await;
    assert_eq!(page(&opened).await, new);

    let other = dir.path().join("other").join("serfa.db");
    let restored = start(&other).await;
    let restore = format!("{}/admin/restore", restored.url);
    let res = restored.http.post(restore).body(copy).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(page(&restored).await, new);

    // A page sent since then is kept as it is, its base opened again or its
    // copy restored.
    let put = format!("{}/forms/old/page", restored.url);
    let res = restored.http.put(put).body(old).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let dump = format!("{}/admin/dump", restored.url);
    let res = restored.http.get(dump).send().await.unwrap();
    let sent = res.bytes().await.unwrap();
    let last = dir.path().join("last.db");
    std::fs::write(&last, &sent).unwrap();
    assert_eq!(page(&start(&last).await).await, old);
    let restore = format!("{}/admin/restore", opened.url);
    let res = opened.http.post(restore).body(sent).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(page(&opened).await, old);
}

/// The log gives a degraded serfa's cause under the request id the client
/// got (`docs/errors.md`).
#[tokio::test]
async fn the_log_names_each_refusal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), "not a token").unwrap();
    let (_degraded, url, _) = binary(dir.path()).await;
    let res = Client::new()
        .get(format!("{url}/forms"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 503);
    let body: Value = res.json().await.unwrap();
    let id = body["error"]["request_id"].as_str().unwrap().to_owned();
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    let cause = format!("{id} storage_unavailable: ");
    let line = log.lines().find(|l| l.starts_with(&cause));
    assert!(
        line.is_some_and(|l| l.contains("not a serfa token")),
        "{log}"
    );
}

/// Browsers fetch the default icon without a key (contract v9).
#[tokio::test]
async fn a_favicon_leaves_the_log_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (_serfa, url, _) = binary(dir.path()).await;
    let send = async |method: Method| {
        Client::new()
            .request(method, format!("{url}/favicon.ico"))
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .unwrap()
    };
    for method in [Method::GET, Method::HEAD] {
        let res = send(method.clone()).await;
        assert_eq!(res.status(), 200, "{method}");
        assert_eq!(res.headers()["content-type"], "image/png");
        let body = res.bytes().await.unwrap();
        if method == Method::GET {
            assert_eq!(
                &body[..],
                include_bytes!("../../docs/brand/serfa-le-retour-carre.png")
            );
        } else {
            assert!(body.is_empty());
        }
    }
    // Any other use of the path is refused, and logged, as before.
    assert_eq!(send(Method::POST).await.status(), 401);
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    let lines: Vec<_> = log.lines().filter(|l| l.contains("favicon")).collect();
    assert_eq!(lines.len(), 1, "{log}");
    assert!(lines[0].contains(" 401 unauthorized POST "), "{log}");
}

/// A refused answer body says what is wrong with it.
#[tokio::test]
async fn a_refused_answer_body_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let post = async |body: &'static str| -> Value {
        let url = format!("{}/forms/q/answers", srv.url);
        let res = srv.http.post(url).body(body).send().await.unwrap();
        assert_eq!(res.status(), 400, "{body}");
        res.json().await.unwrap()
    };
    // The example of docs/errors.md.
    let body = post(r#"{"comment": 1}"#).await;
    assert_eq!(
        body["error"]["details"],
        json!([{"path": "/comment", "message": "must be a string"}]),
        "{body}"
    );
    let body = post("1").await;
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("expected a JSON object"), "{message}");
}

/// `POST /admin/restore` takes a copy of 1 GiB at most, that much included
/// (`docs/contract-v3.md`): read to its end, a body of zeros is no copy,
/// and a byte more is too large.
#[tokio::test]
async fn restore_takes_1_gib_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let addr = srv.url.strip_prefix("http://").unwrap().to_owned();
    // Streamed: a body of 1 GiB is never held in memory.
    let send = |size: usize| {
        let (addr, token) = (addr.clone(), srv.token.clone());
        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut tcp = std::net::TcpStream::connect(&addr).unwrap();
            write!(
                tcp,
                "POST /admin/restore HTTP/1.1\r\nHost: {addr}\r\n\
                 Authorization: Bearer {token}\r\nContent-Length: {size}\r\n\
                 Connection: close\r\n\r\n"
            )
            .unwrap();
            let zeros = vec![0u8; 1 << 20];
            let mut left = size;
            while left > 0 {
                let n = left.min(zeros.len());
                tcp.write_all(&zeros[..n]).unwrap();
                left -= n;
            }
            let mut res = String::new();
            tcp.read_to_string(&mut res).unwrap();
            let (head, body) = res.split_once("\r\n\r\n").unwrap();
            let status = head.split(' ').nth(1).unwrap().to_owned();
            (status, serde_json::from_str::<Value>(body).unwrap())
        })
    };
    let max = serfa::http::MAX_RESTORE_BODY;
    let (status, body) = send(max).await.unwrap();
    assert_eq!(status, "400", "{body}");
    assert_eq!(body["error"]["code"], "request_invalid", "{body}");
    let (status, body) = send(max + 1).await.unwrap();
    assert_eq!(status, "413", "{body}");
    assert_eq!(body["error"]["code"], "payload_too_large", "{body}");
}

/// A copy serfa has no right to write beside its base is its own error,
/// `internal`, not a full disk to retry later.
#[tokio::test]
async fn an_unwritable_restore_is_internal() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let srv = start(&data.join("serfa.db")).await;
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap();
    let res = srv
        .http
        .post(format!("{}/admin/restore", srv.url))
        .body("a copy")
        .send()
        .await;
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    let res = res.unwrap();
    assert_eq!(res.status(), 500);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "internal", "{body}");
}

/// A serfa killed mid-restore leaves its temporary files; the next start
/// removes them.
#[tokio::test]
async fn a_start_sweeps_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    let left = dir.path().join(".serfa-restore-1-1.db");
    std::fs::write(&left, "a partial upload").unwrap();
    let kept = dir.path().join(".serfa-notes");
    std::fs::write(&kept, "not ours").unwrap();
    let _srv = start(&dir.path().join("serfa.db")).await;
    assert!(!left.exists());
    assert!(kept.exists());
}

/// `restore` reads the copy it gets and never writes it, accepted or
/// refused (#60: a read-write connection closing on a refused base would
/// copy its -wal into it).
#[test]
fn restore_never_writes_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let app = serfa::App::open(&dir.path().join("serfa.db"));
    let store = app.store.clone().expect("a base");
    app.serfa
        .create_question("q", serfa_core::Json("{}".into()))
        .unwrap();
    // The dump is an open file, its name already gone.
    let dumped = || {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut store.dump().unwrap(), &mut bytes).unwrap();
        bytes
    };
    let copy = dir.path().join("copy.db");
    std::fs::write(&copy, dumped()).unwrap();
    let newer = dir.path().join("newer.db");
    std::fs::write(&newer, dumped()).unwrap();
    rusqlite::Connection::open(&newer)
        .unwrap()
        .execute_batch("PRAGMA user_version = 99;")
        .unwrap();
    for (file, accepted) in [(&copy, true), (&newer, false)] {
        let before = std::fs::read(file).unwrap();
        let restored = store.restore(file, || {});
        assert_eq!(restored.is_ok(), accepted, "{}", file.display());
        assert_eq!(
            std::fs::read(file).unwrap(),
            before,
            "{} was written",
            file.display()
        );
        let mut wal = file.as_os_str().to_owned();
        wal.push("-wal");
        assert!(
            !std::path::Path::new(&wal).exists(),
            "{} got a -wal",
            file.display()
        );
    }
}

/// A copy of a newer serfa is refused as such, whatever its schema adds or
/// drops. Any SQLite file can carry a high `user_version`: without serfa's
/// tables, it is not a newer serfa's. A copy of this version whose schema
/// was changed keeps its own message.
#[test]
fn a_restore_names_a_newer_serfa() {
    let dir = tempfile::tempdir().unwrap();
    let app = serfa::App::open(&dir.path().join("serfa.db"));
    let store = app.store.clone().expect("a base");
    let mut dump = Vec::new();
    std::io::Read::read_to_end(&mut store.dump().unwrap(), &mut dump).unwrap();
    let refused = |base: &[u8], sql: &str| {
        let copy = dir.path().join("copy.db");
        std::fs::write(&copy, base).unwrap();
        rusqlite::Connection::open(&copy)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        match store.restore(&copy, || {}) {
            Err(serfa::sqlite::Refused::Invalid(why)) => why,
            Err(other) => panic!("{sql}: {other:?}"),
            Ok(_) => panic!("{sql}: restored"),
        }
    };
    let newer = "made by a newer serfa (schema 8, this one knows 7); upgrade serfa";
    for sql in [
        "PRAGMA user_version = 8;",
        "CREATE TABLE tags (x TEXT); PRAGMA user_version = 8;",
        "ALTER TABLE questions ADD COLUMN tag TEXT; PRAGMA user_version = 8;",
        "DROP TABLE supersedes; PRAGMA user_version = 8;",
    ] {
        assert_eq!(refused(&dump, sql), newer, "{sql}");
    }
    for (base, sql, why) in [
        (
            &dump[..],
            "CREATE TABLE tags (x TEXT);",
            "this copy defines what serfa does not: table \"tags\"",
        ),
        (
            &[],
            "CREATE TABLE places (x TEXT); PRAGMA user_version = 80;",
            "this copy defines what serfa does not: table \"places\"",
        ),
        (
            &[],
            "CREATE TABLE questions (x TEXT); PRAGMA user_version = 80;",
            "this copy defines what serfa does not: table \"questions\"",
        ),
        (
            &[],
            "CREATE TABLE answers (x TEXT); PRAGMA user_version = 80;",
            "this copy defines what serfa does not: table \"answers\"",
        ),
    ] {
        assert_eq!(refused(base, sql), why, "{sql}");
    }
}

/// A restore checks each row of the copy up to its bound, neither one
/// short of it nor one past. Restored: a page of `MAX_PAGE_BYTES`, the
/// answer number 2^32 - 1, a schema past the cost bound (kept, never
/// compiled), a standalone page of 1 000 files or of 64 MiB. Refused: an
/// empty page, the answer number 2^32, a schema at the cost bound that does
/// not compile (compiled, then), a standalone page of 1 001 files or
/// without `index.html`, a copy SQLite reads in WAL mode (header byte 19),
/// whatever its byte 18 says.
#[tokio::test]
async fn restore_checks_rows_at_their_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    assert_eq!(srv.post("q", r#"{"comment":"x"}"#).await, 201);
    page_link(publish(&srv, "site", page_tar(&[("index.html", b"index")])).await).await;
    let res = srv
        .http
        .get(format!("{}/admin/dump", srv.url))
        .send()
        .await
        .unwrap();
    let base = res.bytes().await.unwrap().to_vec();
    let edited = |name: &str, sql: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, &base).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("PRAGMA foreign_keys = OFF; {sql}"))
            .unwrap();
        std::fs::read(&path).unwrap()
    };
    // r references to a definition of m empty subschemas cost
    // r(m + 2) + 1: 271 × 369 + 1 = 100 000, the bound. A schema with
    // {"type": 12} never compiles.
    let costed = |past: bool| {
        let mut schema = json!({
            "type": 12,
            "$defs": {"d": {"allOf": vec![json!({}); 367]}},
            "anyOf": vec![json!({"$ref": "#/$defs/d"}); 271],
        });
        if past {
            schema["not"] = json!({});
        }
        format!("UPDATE questions SET schema = '{schema}'")
    };
    let files = |n: u32| {
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n})
             INSERT INTO standalone_files SELECT 'site', i || '.txt', X'' FROM n"
        )
    };
    let page = format!(
        "UPDATE questions SET page = printf('%.*c', {}, 'x')",
        serfa_core::MAX_PAGE_BYTES
    );
    for (name, sql, refused) in [
        ("page-at-bound", page, None),
        (
            "empty-page",
            "UPDATE questions SET page = ''".into(),
            Some("the page is empty"),
        ),
        (
            "seq-at-bound",
            "UPDATE answers SET seq = 4294967295".into(),
            None,
        ),
        (
            "seq-past-bound",
            "UPDATE answers SET seq = 4294967296".into(),
            Some("its seq 4294967296 is not between 1 and 4294967295"),
        ),
        ("cost-at-bound", costed(false), Some("does not compile")),
        ("cost-past-bound", costed(true), None),
        // index.html and 999 more, then 1 000 more.
        ("files-at-bound", files(999), None),
        (
            "files-past-bound",
            files(1000),
            Some("file or byte limit exceeded"),
        ),
        (
            "no-index",
            "UPDATE standalone_files SET path = 'other.txt'".into(),
            Some("missing index.html"),
        ),
        // Its byte 18 set back to 1 below: byte 19 alone makes it WAL.
        (
            "wal-read",
            "PRAGMA journal_mode = WAL;".into(),
            Some("this copy is in WAL mode"),
        ),
        // Last: the base it leaves weighs 64 MiB.
        (
            "bytes-at-bound",
            "UPDATE standalone_files SET data = zeroblob(67108864)".into(),
            None,
        ),
    ] {
        let mut copy = edited(&format!("{name}.db"), &sql);
        if name == "wal-read" {
            copy[18] = 1;
        }
        let res = srv
            .http
            .post(format!("{}/admin/restore", srv.url))
            .body(copy)
            .send()
            .await
            .unwrap();
        let (status, body) = (res.status(), res.text().await.unwrap());
        match refused {
            None => assert_eq!(status, 200, "{name}: {body}"),
            Some(why) => {
                assert_eq!(status, 400, "{name}: {body}");
                assert!(body.contains(why), "{name}: {body}");
            }
        }
    }
}

/// A schema that 0.2.1 accepted and v10 refuses, for a reference to nothing
/// that nothing leads to: its form restores, and still judges its answers.
#[tokio::test]
async fn a_form_with_an_unused_reference_to_nothing_restores_and_judges() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let dump = format!("{}/admin/dump", srv.url);
    let base = srv.http.get(dump).send().await.unwrap();
    let copy = dir.path().join("copy.db");
    std::fs::write(&copy, base.bytes().await.unwrap()).unwrap();
    let schema = r##"{"type": "integer", "$defs": {
        "x": {"$id": "http://e.invalid/x", "$ref": "#/$defs/y"}, "y": {}}}"##;
    rusqlite::Connection::open(&copy)
        .unwrap()
        .execute("UPDATE questions SET schema = ?1", [schema])
        .unwrap();
    let res = srv
        .http
        .post(format!("{}/admin/restore", srv.url))
        .body(std::fs::read(&copy).unwrap())
        .send()
        .await
        .unwrap();
    let (status, body) = (res.status(), res.text().await.unwrap());
    assert_eq!(status, 200, "{body}");
    for (answer, valid) in [(r#"{"answer": 1}"#, true), (r#"{"answer": "a"}"#, false)] {
        let res = srv
            .http
            .post(format!("{}/forms/q/answers", srv.url))
            .body(answer)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["valid"], valid, "{body}");
        assert!(!body.to_string().contains("not checked"), "{body}");
    }
}

/// Two subschemas with the same `$id`: refused with the path of the second.
/// A base that holds one all the same restores, or is refused, and its form
/// takes its answers: never an internal error.
#[tokio::test]
async fn an_id_given_twice_is_refused_with_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let twice = |reference: &str| {
        json!({
            "$ref": reference,
            "$defs": {
                "a": {"$id": "x", "$defs": {"n": {"$anchor": "n", "type": "string"}}},
                "b": {"$id": "x", "type": "integer"}
            }
        })
    };
    let post = |path: &str, body: Vec<u8>| {
        let request = srv.http.post(format!("{}{path}", srv.url)).body(body);
        async move {
            let res = request.send().await.unwrap();
            let status = res.status().as_u16();
            (status, res.json::<Value>().await.unwrap_or_default())
        }
    };
    for reference in ["#/$defs/b", "x#n"] {
        let form = json!({"id": "twice", "schema": twice(reference)});
        let (status, body) = post("/forms", form.to_string().into()).await;
        assert_eq!(status, 422, "{body}");
        assert_eq!(body["error"]["code"], "schema_invalid", "{body}");
        let details = &body["error"]["details"];
        assert_eq!(details.as_array().unwrap().len(), 1, "{body}");
        assert_eq!(details[0]["path"], "/schema/$defs/b", "{body}");
        let message = details[0]["message"].as_str().unwrap();
        assert!(message.contains("same $id"), "{body}");
    }

    create(&srv, "q").await;
    let dump = format!("{}/admin/dump", srv.url);
    let base = srv.http.get(dump).send().await.unwrap();
    let base = base.bytes().await.unwrap();
    let copy = |reference: &str| {
        let path = dir.path().join("copy.db");
        std::fs::write(&path, &base).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE questions SET schema = ?1",
                [twice(reference).to_string()],
            )
            .unwrap();
        std::fs::read(&path).unwrap()
    };
    let (status, body) = post("/admin/restore", copy("x#n")).await;
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("does not compile"), "{body}");
    let (status, body) = post("/admin/restore", copy("#/$defs/b")).await;
    assert_eq!(status, 200, "{body}");
    for (answer, valid) in [(r#"{"answer": 1}"#, true), (r#"{"answer": "a"}"#, false)] {
        let (status, body) = post("/forms/q/answers", answer.into()).await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(body["valid"], valid, "{body}");
    }
}

/// A base serfa made opens again as it was: its questions there, and a
/// mode without group or other rights left as it is.
#[test]
fn a_base_opens_again_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let app = serfa::App::open(&db);
    app.serfa
        .create_question("q", serfa_core::Json("{}".into()))
        .unwrap();
    drop(app);
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = serfa::App::open(&db);
    assert_eq!(app.degraded, None);
    assert_eq!(app.serfa.get("q").unwrap().id, "q");
    let mode = std::fs::metadata(&db).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

/// What serfa cannot remove of its own files goes to its log, once; what
/// is already gone (the -wal, -shm and -journal a dump never had) does not.
#[tokio::test]
async fn the_log_names_what_serfa_cannot_remove() {
    let dir = tempfile::tempdir().unwrap();
    // A name the sweep takes for a temporary file of its own, here a
    // folder: it cannot be removed.
    std::fs::create_dir(dir.path().join(".serfa-dump-1-1.db")).unwrap();
    let (_serfa, url, token) = binary(dir.path()).await;
    let res = Client::new()
        .get(format!("{url}/admin/dump"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    res.bytes().await.unwrap();
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert_eq!(log.matches("cannot remove").count(), 1, "{log}");
    assert!(log.contains(".serfa-dump-1-1.db"), "{log}");
}

/// Schema validation (#11): `format` checked, the draft fixed, regexes in
/// the ECMA-262 dialect, depth bounded.
#[tokio::test]
async fn schema_validation() {
    let dir = tempfile::tempdir().unwrap();
    // On a runtime left behind at the end: dropped, it would wait for a check
    // that outlives its bound, and the test would hang instead of failing.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let runtime = std::mem::ManuallyDrop::new(runtime);
    let db = dir.path().join("serfa.db");
    let srv = runtime.spawn(async move { start(&db).await });
    let srv = srv.await.unwrap();
    let questions = format!("{}/forms", srv.url);
    let ask = async |id: &str, schema: Value| {
        let body = json!({"id": id, "schema": schema}).to_string();
        let res = srv.http.post(&questions).body(body).send().await.unwrap();
        let status = res.status();
        (status, res.json::<Value>().await.unwrap())
    };
    // Bounds on a cost, not on the machine: a debug build on a loaded one stays
    // well below, the regression each refusal guards against goes well past.
    let ask_in_time = async |id: &str, schema: Value| {
        let bound = std::time::Duration::from_secs(8);
        let asked = tokio::time::timeout(bound, ask(id, schema)).await;
        asked.unwrap_or_else(|_| panic!("{id}: no refusal within {bound:?}"))
    };
    let answer = async |id: &str, body: String| {
        let url = format!("{questions}/{id}/answers");
        let res = srv.http.post(url).body(body).send().await.unwrap();
        let status = res.status();
        (status, res.json::<Value>().await.unwrap())
    };
    let verdict = async |id: &str, value: Value| {
        let (status, body) = answer(id, json!({ "answer": value }).to_string()).await;
        assert_eq!(status, 201, "{body}");
        body["valid"].as_bool().unwrap()
    };

    // `format` is checked, under the default draft as under draft 7.
    let email = json!({"type": "string", "format": "email"});
    assert_eq!(ask("email", email).await.0, 201);
    assert!(!verdict("email", json!("bob")).await);
    assert!(verdict("email", json!("bob@example.com")).await);
    let draft7 = json!({"$schema": "http://json-schema.org/draft-07/schema#", "format": "date"});
    assert_eq!(ask("date7", draft7).await.0, 201);
    assert!(!verdict("date7", json!("yesterday")).await);

    // $schema picks the draft: draft 7 reads `items` as a tuple.
    let tuple = json!({"$schema": "http://json-schema.org/draft-07/schema#",
                       "items": [{"type": "string"}]});
    assert_eq!(ask("tuple", tuple).await.0, 201);
    assert!(verdict("tuple", json!(["a", 1])).await);
    assert!(!verdict("tuple", json!([1])).await);

    // ECMA-262 patterns: a lookahead, a large repetition.
    let pattern = json!({"type": "string", "pattern": "^(?=.*[0-9])[a-z0-9]{1,1001}$"});
    assert_eq!(ask("pattern", pattern).await.0, 201);
    assert!(verdict("pattern", json!("abc1")).await);
    assert!(!verdict("pattern", json!("abc")).await);

    // The example briefing: "Other" answers {"other": "…"}, even where an
    // answer is required, and is never one of the options.
    let mut briefing: Value =
        serde_json::from_str(include_str!("../../skills/serfa/briefing.json")).unwrap();
    briefing["required"] = json!(["archi"]);
    assert_eq!(ask("briefing", briefing).await.0, 201);
    assert!(verdict("briefing", json!({"archi": "queue", "v1": ["dlq"]})).await);
    let other = json!({"other": "two queues"});
    assert!(verdict("briefing", json!({"archi": other, "v1": ["dlq", other]})).await);
    assert!(!verdict("briefing", json!({"archi": {"other": ""}})).await);
    assert!(!verdict("briefing", json!({"archi": "two queues"})).await);

    // Strict keywords (Baptou's choice): a typo, at any depth, is refused
    // with its path; standard annotations and x- keys pass; false too.
    let typos = json!({"type": "object", "properites": {"a": {}},
                       "properties": {"b": {"type": "string", "minSize": 1}},
                       "requird": ["a"]});
    let (status, body) = ask("typos", typos).await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "schema_invalid", "{body}");
    let mut paths: Vec<&str> = body["error"]["details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            "/schema/properites",
            "/schema/properties/b/minSize",
            "/schema/requird"
        ],
        "{body}"
    );
    let annotated = json!({"title": "t", "description": "d", "$comment": "c",
        "x-widget": "slider", "type": "object",
        "properties": {"a": {"type": "number", "default": 1, "examples": [2],
                             "x-unit": "kg", "deprecated": false}},
        "required": ["a"]});
    assert_eq!(ask("annotated", annotated).await.0, 201);
    assert_eq!(ask("false", json!(false)).await.0, 422);
    assert_eq!(ask("true", json!(true)).await.0, 201);
    // 2020-12 named over http is 2020-12 too.
    let http = json!({"$schema": "http://json-schema.org/draft/2020-12/schema", "properites": {}});
    let (status, body) = ask("http-2020", http).await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(
        body["error"]["details"][0]["path"], "/schema/properites",
        "{body}"
    );
    // A wrong value keeps its path too.
    let (status, body) = ask("strng", json!({"properties": {"a": {"type": "strng"}}})).await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(
        body["error"]["details"][0]["path"], "/schema/properties/a/type",
        "{body}"
    );
    // Another draft is checked by its own meta-schema only.
    let draft7 = json!({"$schema": "http://json-schema.org/draft-07/schema#", "nullable": true});
    assert_eq!(ask("other-draft", draft7).await.0, 201);

    // Cost: a chain of $refs referenced twice doubles at each link; refused
    // at creation, before any answer can take minutes. The bound guards the
    // count itself: it takes milliseconds, and hours if it follows a
    // definition again at each reference.
    let mut defs = serde_json::Map::new();
    for n in 0..30 {
        let next = format!("#/$defs/d{}", n + 1);
        defs.insert(
            format!("d{n}"),
            json!({"allOf": [{"$ref": next}, {"$ref": next}]}),
        );
    }
    defs.insert("d30".into(), json!({"type": "integer"}));
    let chain = json!({"$defs": defs, "$ref": "#/$defs/d0"});
    let (status, body) = ask_in_time("chain", chain).await;
    assert_eq!(status, 422, "{body}");
    assert!(body.to_string().contains("too costly"), "{body}");
    // The same chain through $anchor, $dynamicRef or $id: refused too.
    for (id, anchor, keyword) in [
        ("chain-anchor", "$anchor", "$ref"),
        ("chain-dynamic", "$dynamicAnchor", "$dynamicRef"),
    ] {
        let mut defs = serde_json::Map::new();
        for n in 0..30 {
            let next = format!("#a{}", n + 1);
            defs.insert(
                format!("d{n}"),
                json!({anchor: format!("a{n}"), "allOf": [{keyword: next}, {keyword: next}]}),
            );
        }
        defs.insert("d30".into(), json!({anchor: "a30", "type": "integer"}));
        let chain = json!({"$defs": defs, "$ref": "#a0"});
        let (status, body) = ask_in_time(id, chain).await;
        assert_eq!(status, 422, "{anchor}: {body}");
        assert!(body.to_string().contains("too costly"), "{body}");
    }
    // A bomb for the compiler itself (anyOf doubled, unevaluatedProperties
    // at the root): refused before the crate compiles it, which took
    // gigabytes at depth 22. The bound guards that order: the refusal takes
    // milliseconds, and hours if it comes after the compilation.
    let mut defs = serde_json::Map::new();
    for n in 0..22 {
        let next = format!("#/$defs/n{}", n + 1);
        defs.insert(
            format!("n{n}"),
            json!({"anyOf": [{"$ref": next}, {"$ref": next}]}),
        );
    }
    defs.insert("n22".into(), json!({"type": "integer"}));
    let bomb = json!({"$defs": defs, "unevaluatedProperties": false,
                      "allOf": [{"$ref": "#/$defs/n0"}]});
    let (status, body) = ask_in_time("bomb", bomb).await;
    assert_eq!(status, 422, "{body}");
    assert!(body.to_string().contains("too costly"), "{body}");
    // A reference outside the schema says so.
    let (status, body) = ask("outside", json!({"$ref": "other.json"})).await;
    assert_eq!(status, 422, "{body}");
    assert!(
        body.to_string().contains("names nothing in the schema"),
        "{body}"
    );

    // Ordinary references still pass: a pointer, an anchor, an $id, a
    // recursive tree, a meta-schema.
    let ordinary = json!({
        "$id": "https://example.com/tree.json",
        "$defs": {
            "name": {"$anchor": "name", "type": "string"},
            "node": {"type": "object", "properties": {
                "name": {"$ref": "#name"},
                "children": {"type": "array", "items": {"$ref": "#/$defs/node"}}
            }}
        },
        "properties": {
            "root": {"$ref": "https://example.com/tree.json#/$defs/node"},
            "schema": {"$ref": "https://json-schema.org/draft/2020-12/schema"}
        }
    });
    let (status, body) = ask("ordinary", ordinary).await;
    assert_eq!(status, 201, "{body}");
    assert!(
        verdict(
            "ordinary",
            json!({"root": {"name": "a", "children": [{"name": "b"}]}})
        )
        .await
    );

    // A field may have the name of a keyword (contract v10).
    let named = json!({"type": "object", "properties": {"$ref": {"type": "string"}}});
    let (status, body) = ask("named-ref", named).await;
    assert_eq!(status, 201, "{body}");
    assert!(verdict("named-ref", json!({"$ref": "A-12"})).await);
    assert!(!verdict("named-ref", json!({"$ref": 12})).await);

    // Many typos: refused at once, a hundred listed at most. The bound guards
    // the search for the deepest errors: it takes half a second, and about
    // fifteen if each error is compared with all the others before the cut.
    let typos: serde_json::Map<String, Value> = (0..50_000)
        .map(|n| (format!("typo{n}"), json!(1)))
        .collect();
    let (status, body) = ask_in_time("typos-many", Value::Object(typos)).await;
    assert_eq!(status, 422);
    // And one more, that says the list was cut.
    assert_eq!(body["error"]["details"].as_array().unwrap().len(), 101);
    // A pattern too costly on a value: counted as not matching, and said so.
    let costly = json!({"type": "string", "pattern": "^((a|aa)+)\\1*$"});
    assert_eq!(ask("costly", costly).await.0, 201);
    let (status, body) = answer(
        "costly",
        json!({"answer": format!("{}!", "a".repeat(40))}).to_string(),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["valid"], false);
    assert!(body.to_string().contains("too costly to check"), "{body}");

    // A question of an older serfa whose schema no longer compiles (a $ref
    // to a file): an answer gets a verdict, not a 500.
    rusqlite::Connection::open(dir.path().join("serfa.db"))
        .unwrap()
        .execute(
            "INSERT INTO questions (id, schema, created_at) VALUES ('old', ?1, '2026-11-01T00:00:00Z')",
            [r#"{"$ref": "file:///etc/hosts"}"#],
        )
        .unwrap();
    let (status, body) = answer("old", json!({"answer": 1}).to_string()).await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["valid"], false);
    assert!(body.to_string().contains("no longer compiles"), "{body}");

    // Depth: 64 levels pass, 65 are refused, in an answer as in a schema.
    let nest = |n: usize| -> Value {
        serde_json::from_str(&format!("{}1{}", "[".repeat(n), "]".repeat(n))).unwrap()
    };
    assert_eq!(ask("any", json!({})).await.0, 201);
    assert!(verdict("any", nest(64)).await);
    let (status, body) = answer("any", json!({ "answer": nest(65) }).to_string()).await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["details"][0]["path"], "/answer", "{body}");
    let deep = json!({"default": nest(64)});
    let (status, body) = ask("deep", deep).await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["details"][0]["path"], "/schema", "{body}");
}

/// The binary stops cleanly on SIGTERM (brew services stop), an events
/// stream open: the stream ends, the process exits 0 within its grace.
/// Each 4xx and 5xx is in its log, with the request's id, never a key.
#[tokio::test]
async fn sigterm_stops_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let (mut serfa, url, token) = binary(dir.path()).await;
    let http = Client::new();
    let bearer = format!("Bearer {token}");
    let res = http
        .get(format!("{url}/forms/nope?key=secretkey"))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    let request_id = res.json::<Value>().await.unwrap()["error"]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // A question and its open events stream.
    let body = json!({"id": "q", "schema": {}}).to_string();
    let res = http
        .post(format!("{url}/forms"))
        .header("Authorization", &bearer)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let mut events = http
        .get(format!("{url}/forms/q/events"))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(events.status(), 200);

    let started = std::time::Instant::now();
    // SAFETY: a signal to the child this test started.
    assert_eq!(unsafe { libc::kill(serfa.id() as i32, libc::SIGTERM) }, 0);
    // The stream ends rather than hanging.
    while events.chunk().await.unwrap().is_some() {}
    let status = bounded::status(&mut serfa, bounded::LIMIT);
    assert!(status.success(), "{status}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );

    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(
        log.contains(&format!(
            "{request_id} 404 form_not_found GET \"/forms/nope\""
        )),
        "{log}"
    );
    assert!(!log.contains("secretkey") && !log.contains(&token), "{log}");
}

/// A serfa started by a test, killed when the test ends, even by a panic: a
/// child left running would hold the output of `cargo test` open.
struct KillOnDrop(std::process::Child);

impl std::ops::Deref for KillOnDrop {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for KillOnDrop {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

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

/// Starts the binary on a free port, its stderr in `log`; its URL and token.
/// A port found free can be taken before serfa listens on it (a process
/// another test spawns holds the probe until its exec): serfa exits,
/// and another port is tried.
async fn binary(dir: &Path) -> (KillOnDrop, String, String) {
    let db = dir.join("serfa.db");
    for _ in 0..5 {
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        // Appended to, as launchd opens the log of brew services.
        let log = std::fs::File::options()
            .append(true)
            .create(true)
            .open(dir.join("log"))
            .unwrap();
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["serve", "--addr", &addr.to_string(), "--data"])
            .arg(&db)
            .stderr(log)
            .spawn()
            .unwrap();
        let mut child = KillOnDrop(child);
        let url = format!("http://{addr}");
        let started = std::time::Instant::now();
        // Serving first, then the token: serfa writes its token before it
        // serves, while a token read first could be a file just created, still
        // empty (a 401 that a test met now and then).
        while child.try_wait().unwrap().is_none() {
            let served = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                reqwest::get(format!("{url}/")),
            )
            .await;
            if matches!(served, Ok(Ok(_)))
                && let Ok(token) = std::fs::read_to_string(db.with_file_name("token"))
            {
                return (child, url, token.trim().to_owned());
            }
            assert!(started.elapsed().as_secs() < 10, "{url}: not serving");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
    panic!(
        "serfa exited 5 times: {}",
        std::fs::read_to_string(dir.join("log")).unwrap()
    );
}

/// The log (#17): a file open to other accounts is closed to 0600 at
/// start; past `MAX_LOG` it goes to `log.1`, closed to 0600 too, and starts
/// empty, so refused requests cannot fill the disk.
#[tokio::test]
async fn the_log_is_private_and_bounded() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (log, old) = (dir.path().join("log"), dir.path().join("log.1"));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    // Just under the bound: the first lines of serfa pass it.
    let filler = "x".repeat(99) + "\n";
    let lines = usize::try_from(serfa::log::MAX_LOG / 100).unwrap();
    std::fs::write(&log, filler.repeat(lines)).unwrap();
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(&old, "left from before").unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();

    let (_serfa, url, _) = binary(dir.path()).await;
    let r = reqwest::get(format!("{url}/forms")).await.unwrap();
    assert_eq!(r.status(), 401);
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(mode(&log), 0o600);
    assert!(text.contains("log turned over"), "{text}");
    assert!(text.contains(" 401 unauthorized GET \"/forms\""), "{text}");
    assert!(!text.contains("xxx"), "{text}");
    assert_eq!(mode(&old), 0o600);
    let kept = std::fs::read_to_string(&old).unwrap();
    assert!(
        kept.starts_with(&filler) && kept.len() > lines * 100,
        "{}",
        kept.len()
    );

    // A log already past the bound is turned over at start, before the
    // first line of serfa.
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    std::fs::write(&log, filler.repeat(lines + 1)).unwrap();
    let (_serfa, _, _) = binary(dir.path()).await;
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.starts_with("serfa: log turned over"), "{text}");
    assert!(text.contains("listening on"), "{text}");
}

/// A page sent in two halves to a serfa told to stop in between. The
/// connection, once the first half is on its way.
fn half_sent(url: &str, token: &str, id: &str) -> std::net::TcpStream {
    use std::io::Write;
    let addr = url.strip_prefix("http://").unwrap();
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    let bound = Some(std::time::Duration::from_secs(10));
    stream.set_read_timeout(bound).unwrap();
    let head = format!(
        "PUT /forms/{id}/page HTTP/1.1\r\nhost: {addr}\r\nauthorization: Bearer {token}\r\ncontent-length: 8\r\n\r\n<p>x"
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream
}

/// Two requests under way at the stop: the one that ends within the grace
/// gets its answer, its work done; the one that never ends does not hold
/// serfa past the grace, and serfa exits 0.
#[tokio::test]
async fn sigterm_with_requests_under_way() {
    use std::io::{Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let (mut serfa, url, token) = binary(dir.path()).await;
    let http = Client::new();
    for id in ["ends", "stalls"] {
        let res = http
            .post(format!("{url}/forms"))
            .bearer_auth(&token)
            .body(json!({"id": id, "schema": {}}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
    }
    let mut ends = half_sent(&url, &token, "ends");
    let stalls = half_sent(&url, &token, "stalls");
    // Both requests are being read when the signal comes.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let started = std::time::Instant::now();
    // SAFETY: a signal to the child this test started.
    assert_eq!(unsafe { libc::kill(serfa.id() as i32, libc::SIGTERM) }, 0);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    ends.write_all(b"</p>").unwrap();
    let mut reply = [0; 4096];
    let n = ends.read(&mut reply).unwrap();
    let reply = String::from_utf8_lossy(&reply[..n]).into_owned();
    assert!(reply.starts_with("HTTP/1.1 200 "), "{reply}");

    let status = bounded::status(&mut serfa, bounded::LIMIT);
    let elapsed = started.elapsed();
    assert!(status.success(), "{status}");
    let secs = std::time::Duration::from_secs;
    assert!(elapsed >= secs(4) && elapsed < secs(7), "{elapsed:?}");
    drop(stalls);
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(log.contains("with requests still open"), "{log}");
    let page: Option<String> = rusqlite::Connection::open(dir.path().join("serfa.db"))
        .unwrap()
        .query_row("SELECT page FROM questions WHERE id = 'ends'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(page.as_deref(), Some("<p>x</p>"));
}

/// A wrong address: exit 2, and no base nor token created.
#[test]
fn a_wrong_address_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_serfa"))
        .args(["serve", "--addr", "nonsense", "--data"])
        .arg(&db)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let out = bounded::output(child, bounded::LIMIT);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cannot listen on nonsense") && !stderr.contains("another serfa"),
        "{stderr}"
    );
    assert!(!db.exists() && !db.with_file_name("token").exists());
}

/// One form for `cannot listen on` (#112): refused by the parser (off
/// loopback) or at start (a port taken), the line reads like every error
/// of the CLI, `serfa: <message>`.
#[test]
fn cannot_listen_has_one_form() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    for addr in [format!("192.0.2.1:{port}"), format!("127.0.0.1:{port}")] {
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_serfa"))
            .args(["serve", "--addr", &addr, "--data"])
            .arg(dir.path().join("serfa.db"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let out = bounded::output(child, bounded::LIMIT);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{addr}: {stderr}");
        assert!(
            stderr.starts_with(&format!("serfa: cannot listen on {addr}: ")),
            "{addr}: {stderr}"
        );
    }
}

/// An address off loopback (#110): refused before listening, exit 2 with
/// the reason, and no base nor token created. The `Host` guard alone would
/// let the network in: any client can write `Host: 127.0.0.1`.
#[test]
fn an_address_off_loopback_is_refused() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // 192.0.2.1 first: a serfa that does not check fails on it, and the
    // test stops there, without listening on every interface.
    for addr in [
        format!("192.0.2.1:{port}"),
        format!("0.0.0.0:{port}"),
        format!("[::]:{port}"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let mut serfa = KillOnDrop(
            std::process::Command::new(env!("CARGO_BIN_EXE_serfa"))
                .args(["serve", "--addr", &addr, "--data"])
                .arg(&db)
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let started = std::time::Instant::now();
        let status = loop {
            if let Some(status) = serfa.try_wait().unwrap() {
                break status;
            }
            assert!(started.elapsed().as_secs() < 10, "{addr}: still running");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let mut stderr = String::new();
        std::io::Read::read_to_string(serfa.stderr.as_mut().unwrap(), &mut stderr).unwrap();
        assert_eq!(status.code(), Some(2), "{addr}: {stderr}");
        assert!(
            stderr.contains(&format!("cannot listen on {addr}: not a loopback address"))
                && stderr.contains("127.0.0.1"),
            "{addr}: {stderr}"
        );
        assert!(
            !db.exists() && !db.with_file_name("token").exists(),
            "{addr}"
        );
    }
}

/// 127.0.0.1, [::1] and localhost still serve (#110).
#[tokio::test]
async fn loopback_addresses_serve() {
    for host in ["127.0.0.1", "[::1]", "localhost"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("serfa.db");
        let port = std::net::TcpListener::bind(format!("{host}:0"))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let addr = format!("{host}:{port}");
        let _serfa = KillOnDrop(
            std::process::Command::new(env!("CARGO_BIN_EXE_serfa"))
                .args(["serve", "--addr", &addr, "--data"])
                .arg(&db)
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let mut up = false;
        for _ in 0..200 {
            if let Ok(res) = reqwest::get(format!("http://{addr}/")).await {
                up = res.status() == StatusCode::OK;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(up, "{addr} did not serve");
        assert!(db.with_file_name("token").exists(), "{addr}");
    }
}

/// Concurrency (#11): answers posted at once are all kept, each with its
/// own position; a question created at once under one id exists once.
#[tokio::test]
async fn concurrent_writes() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let url = format!("{}/forms/q/answers", srv.url);
    let posts = (0..50).map(|n| {
        let (http, url) = (srv.http.clone(), url.clone());
        tokio::spawn(async move {
            let body = json!({"comment": format!("c{n}")}).to_string();
            http.post(url).body(body).send().await.unwrap().status()
        })
    });
    for post in futures_util::future::join_all(posts).await {
        assert_eq!(post.unwrap(), 201);
    }
    let q: Value = srv
        .http
        .get(format!("{}/forms/q", srv.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut comments: Vec<String> = q["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["comment"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(comments.len(), 50);
    comments.sort();
    comments.dedup();
    assert_eq!(comments.len(), 50, "each answer once");

    let creates = (0..20).map(|n| {
        let (http, url) = (srv.http.clone(), format!("{}/forms", srv.url));
        tokio::spawn(async move {
            let body = json!({"id": "same", "schema": {"title": format!("t{n}")}}).to_string();
            http.post(url)
                .body(body)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        })
    });
    let mut statuses: Vec<u16> = futures_util::future::join_all(creates)
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect();
    statuses.sort_unstable();
    assert_eq!(
        statuses.iter().filter(|s| **s == 201).count(),
        1,
        "{statuses:?}"
    );
    assert!(
        statuses.iter().all(|s| *s == 201 || *s == 409),
        "{statuses:?}"
    );
}

/// The four defects found on the Go POC (#17), replayed as the issue states
/// them: each one is refused by the Rust server.
#[tokio::test]
async fn go_poc_defects() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("data").join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q1").await;
    let questions = format!("{}/forms", srv.url);

    // 1. DNS rebinding: a site whose name points at 127.0.0.1 reads nothing,
    // on any route, even with the token. And no route opens without it.
    let r = srv.anon.get(&questions).send().await.unwrap();
    assert_eq!(r.status(), 401);
    for path in ["/forms", "/forms/q1", "/", "/pages", "/p/no-key/q1/"] {
        let r = srv
            .http
            .get(format!("{}{path}", srv.url))
            .header("Host", "evil.example:7777")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "{path}");
    }

    // 2. CSRF: a text/plain POST from any page writes nothing, with or
    // without the cookie of the question's page.
    let answers = format!("{questions}/q1/answers");
    let forged = r#"{"answer":"forged"}"#;
    for (origin, status) in [(None, 401), (Some("https://evil.example"), 403)] {
        let mut r = srv
            .anon
            .post(&answers)
            .header("Content-Type", "text/plain;charset=UTF-8");
        if let Some(origin) = origin {
            r = r.header("Origin", origin);
        }
        let r = r.body(forged).send().await.unwrap();
        assert_eq!(r.status(), status, "{origin:?}");
    }
    let key = serfa::token::question_key(&srv.token, "q1");
    for origin in ["https://evil.example", "null", "http://127.0.0.1:9"] {
        let r = srv
            .anon
            .post(&answers)
            .header("Cookie", format!("serfa_key={key}"))
            .header("Content-Type", "text/plain;charset=UTF-8")
            .header("Origin", origin)
            .body(forged)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "{origin}");
    }
    let q: Value = srv
        .http
        .get(format!("{questions}/q1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(q["answers"], json!([]), "nothing was written");
    // Chrome's Local Network Access: the preflight of a public page carries
    // no token, gets 401 and no CORS header, and the browser stops there.
    let r = srv
        .anon
        .request(Method::OPTIONS, &answers)
        .header("Origin", "https://evil.example")
        .header("Access-Control-Request-Method", "POST")
        .header("Access-Control-Request-Private-Network", "true")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert!(
        r.headers()
            .keys()
            .all(|h| !h.as_str().starts_with("access-control-")),
        "{:?}",
        r.headers()
    );

    // 3. A schema reads no file, and its error says nothing of the file
    // system: a file that exists, one that does not, one that cannot be
    // read, one that is not JSON, and a directory get the same message.
    let unreadable = dir.path().join("unreadable.json");
    std::fs::write(&unreadable, "{}").unwrap();
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
    let not_json = dir.path().join("not.json");
    std::fs::write(&not_json, "not json").unwrap();
    let files = [
        "/etc/hosts".to_owned(),
        "/nonexistent/serfa.json".to_owned(),
        unreadable.display().to_string(),
        not_json.display().to_string(),
        dir.path().display().to_string(),
    ];
    for keyword in ["$ref", "$schema"] {
        let mut seen = std::collections::BTreeSet::new();
        for file in &files {
            let url = format!("file://{file}");
            let body = json!({"id": "fs", "schema": {keyword: url}}).to_string();
            let r = srv.http.post(&questions).body(body).send().await.unwrap();
            assert_eq!(r.status(), 422, "{keyword} {url}");
            let mut body: Value = r.json().await.unwrap();
            assert_eq!(body["error"]["code"], "schema_invalid", "{body}");
            body["error"]["request_id"].take();
            seen.insert(body["error"].to_string().replace(&url, "<url>"));
        }
        assert_eq!(seen.len(), 1, "{keyword}: {seen:#?}");
        // Nor the network.
        for url in [
            "https://example.com/schema.json",
            "http://127.0.0.1:9/x.json",
        ] {
            let body = json!({"id": "net", "schema": {keyword: url}}).to_string();
            let r = srv.http.post(&questions).body(body).send().await.unwrap();
            assert_eq!(r.status(), 422, "{keyword} {url}");
        }
    }

    // 4. The store is closed to other accounts.
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(db.parent().unwrap()), 0o700);
    for file in [
        "serfa.db",
        "serfa.db-wal",
        "serfa.db-shm",
        "serfa.db.lock",
        "token",
    ] {
        assert_eq!(mode(&db.with_file_name(file)), 0o600, "{file}");
    }
}

fn page_tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, path, *data).unwrap();
    }
    tar.into_inner().unwrap()
}

async fn publish(srv: &Server, id: &str, tar: Vec<u8>) -> reqwest::Response {
    srv.http
        .put(format!("{}/pages/{id}", srv.url))
        .header("content-type", "application/x-tar")
        .body(tar)
        .send()
        .await
        .unwrap()
}

async fn page_link(res: reqwest::Response) -> String {
    assert_eq!(res.status(), 200);
    res.json::<Value>().await.unwrap()["url"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn standalone_page() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let html = r#"<img src="art/figure.png">"#;
    let page = page_link(
        publish(
            &srv,
            "demo/nested",
            page_tar(&[
                ("index.html", html.as_bytes()),
                ("art/figure.png", b"png bytes"),
            ]),
        )
        .await,
    )
    .await;
    let relative = reqwest::Url::parse(&page)
        .unwrap()
        .join("art/figure.png")
        .unwrap();
    assert_eq!(
        srv.anon
            .get(&page)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        html
    );
    assert_eq!(
        srv.anon
            .get(relative.clone())
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap(),
        b"png bytes".as_slice()
    );
    let redirected = srv
        .anon
        .get(page.trim_end_matches('/'))
        .send()
        .await
        .unwrap();
    assert_eq!(redirected.url().as_str(), page);
    let copy = srv
        .http
        .get(format!("{}/admin/dump", srv.url))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();

    assert_eq!(
        publish(&srv, "demo/nested", page_tar(&[("invalid.pkl", b"x")]))
            .await
            .status(),
        400
    );
    assert_eq!(
        srv.anon
            .get(relative.clone())
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        page_link(publish(&srv, "demo/nested", page_tar(&[("index.html", b"new")])).await).await,
        page
    );
    assert_eq!(
        srv.anon
            .get(relative.clone())
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        srv.anon
            .get(&page)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "new"
    );
    let other =
        page_link(publish(&srv, "newest", page_tar(&[("index.html", b"other")])).await).await;
    let list: Value = srv
        .http
        .get(format!("{}/pages", srv.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list[0]["url"], other);
    assert_eq!(list[1]["id"], "demo/nested");
    assert_eq!(list[1]["files"], 1);
    assert_eq!(list[1]["bytes"], 3);
    assert!(list[1]["updated_at"].as_str().is_some());
    assert_eq!(
        srv.http
            .delete(format!("{}/pages/demo/nested", srv.url))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(srv.anon.get(&page).send().await.unwrap().status(), 404);

    let restore = |body| {
        srv.http
            .post(format!("{}/admin/restore", srv.url))
            .body(body)
            .send()
    };
    assert_eq!(restore(copy.clone()).await.unwrap().status(), 200);
    assert_eq!(srv.anon.get(relative).send().await.unwrap().status(), 200);
    let edited = dir.path().join("edited.db");
    std::fs::write(&edited, copy).unwrap();
    rusqlite::Connection::open(&edited)
        .unwrap()
        .execute(
            "UPDATE standalone_files SET path = '../figure.png' WHERE path = 'art/figure.png'",
            [],
        )
        .unwrap();
    assert_eq!(
        restore(std::fs::read(edited).unwrap().into())
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        srv.anon
            .get(&page)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        html
    );
}

#[tokio::test]
async fn standalone_page_is_sandboxed() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let page = page_link(
        publish(
            &srv,
            "demo",
            page_tar(&[
                ("index.html", b"html"),
                ("figure.png", b"png"),
                ("figure.svg", b"svg"),
            ]),
        )
        .await,
    )
    .await;
    for (path, mime) in [
        ("", "text/html; charset=utf-8"),
        ("figure.png", "image/png"),
        ("figure.svg", "image/svg+xml"),
    ] {
        let res = srv
            .anon
            .get(format!("{page}{path}"))
            .header("origin", "null")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let h = res.headers();
        assert_eq!(h["content-type"], mime);
        assert_eq!(
            h["content-security-policy"],
            "sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads"
        );
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h["referrer-policy"], "no-referrer");
        assert_eq!(h["cache-control"], "no-cache");
        assert!(!h.contains_key("access-control-allow-origin"));
    }
    for (method, path) in [
        (Method::POST, "/forms/demo/answers"),
        (Method::PUT, "/pages/demo"),
        (Method::DELETE, "/pages/demo"),
    ] {
        let res = srv
            .http
            .request(method, format!("{}{path}", srv.url))
            .header("origin", "null")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 403);
    }
    let res = srv
        .anon
        .get(page)
        .header("host", "example.org")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    assert!(res.headers().contains_key("content-security-policy"));
}

/// Contract v9: only a page of Serfa shows Serfa in a frame. The policy comes
/// with every response, whatever its route and its status; a standalone page
/// keeps its own (`standalone_page_is_sandboxed`).
#[tokio::test]
async fn only_serfa_frames_its_pages() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    assert_eq!(srv.put_page("q", "<p>Form</p>".into()).await, 200);
    let mut wrong_host = HeaderMap::new();
    wrong_host.insert("host", HeaderValue::from_static("example.org"));
    let none = HeaderMap::new;
    for (client, method, path, headers, status) in [
        (&srv.anon, Method::GET, "/", none(), 200),
        (&srv.http, Method::GET, "/forms/q/page", none(), 200),
        (&srv.http, Method::GET, "/forms", none(), 200),
        (&srv.anon, Method::GET, "/favicon.ico", none(), 200),
        (&srv.anon, Method::GET, "/forms/q/page", none(), 401),
        (&srv.anon, Method::GET, "/", wrong_host, 403),
        (&srv.http, Method::GET, "/no-such-route", none(), 404),
        (&srv.http, Method::DELETE, "/forms", none(), 405),
    ] {
        let sent = format!("{method} {path}");
        let res = client
            .request(method, format!("{}{path}", srv.url))
            .headers(headers)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), status, "{sent}");
        let policies: Vec<_> = res
            .headers()
            .get_all("content-security-policy")
            .iter()
            .collect();
        assert_eq!(policies, ["frame-ancestors 'self'"], "{sent}");
    }
}

#[tokio::test]
async fn standalone_page_keys() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let bundle = page_tar(&[("index.html", b"html")]);
    let page = page_link(publish(&srv, "same", bundle.clone()).await).await;
    let other = page_link(publish(&srv, "other", bundle).await).await;
    let key = page.split('/').nth(4).unwrap();
    create(&srv, "same").await;
    assert_eq!(srv.put_page("same", "<p>Question</p>".into()).await, 200);
    let question = serfa::token::question_key(&srv.token, "same");
    let dashboard = serfa::token::dashboard_key(&srv.token);
    assert_ne!(key, question);
    for wrong in [&question, &dashboard, &srv.token, &"0".repeat(64)] {
        let res = srv.anon.get(page.replace(key, wrong)).send().await.unwrap();
        assert_eq!(res.status(), 401);
        assert!(res.headers().contains_key("content-security-policy"));
    }
    assert_eq!(
        srv.anon
            .get(other.replace(other.split('/').nth(4).unwrap(), key))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for (method, path) in [
        (Method::GET, "/forms"),
        (Method::GET, "/forms/same"),
        (Method::POST, "/forms"),
        (Method::GET, "/pages"),
        (Method::PUT, "/pages/same"),
        (Method::DELETE, "/pages/same"),
    ] {
        let url = format!("{}{path}", srv.url);
        for credential in [key, &question, &dashboard] {
            if path.starts_with("/pages") || credential == key {
                let res = srv
                    .anon
                    .request(method.clone(), &url)
                    .bearer_auth(credential)
                    .header("cookie", format!("serfa_key={credential}"))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(res.status(), 401, "{path}");
            }
        }
    }
}

#[tokio::test]
async fn standalone_page_paths() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let base = page_tar(&[("index.html", b"safe"), ("nested/file.png", b"asset")]);
    let page = page_link(publish(&srv, "a/b/c/d", base.clone()).await).await;
    for bad in ["a/b/c/d/e", "a//b", "a%2fb", "a%20b"] {
        assert_eq!(
            publish(&srv, bad, base.clone()).await.status(),
            400,
            "{bad}"
        );
    }
    for (path, kind) in [
        ("/abs.txt", tar::EntryType::Regular),
        ("a/../x.txt", tar::EntryType::Regular),
        ("a//x.txt", tar::EntryType::Regular),
        ("a\\x.txt", tar::EntryType::Regular),
        ("a.pkl", tar::EntryType::Regular),
        ("index.html", tar::EntryType::Regular),
        ("link.png", tar::EntryType::Symlink),
        ("link.png", tar::EntryType::Link),
    ] {
        let mut archive = tar::Builder::new(base[..2048].to_vec());
        let mut header = tar::Header::new_gnu();
        // Write the name as sent, including names the builder refuses.
        header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
        header.set_entry_type(kind);
        header.set_size(0);
        header.set_cksum();
        archive.append(&header, std::io::empty()).unwrap();
        let res = publish(&srv, "a/b/c/d", archive.into_inner().unwrap()).await;
        assert_eq!(res.status(), 400, "{path}");
        assert_eq!(
            res.json::<Value>().await.unwrap()["error"]["details"][0]["path"],
            path
        );
    }
    assert_eq!(
        publish(&srv, "a/b/c/d", page_tar(&[("file.txt", b"text")]))
            .await
            .status(),
        400
    );
    // A raw request preserves dot segments the URL parser would remove.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (host, prefix) = page
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    for suffix in [
        "../index.html",
        "%2e%2e/index.html",
        "nested%2ffile.png",
        "nested//file.png",
        "nested/",
    ] {
        let mut conn = tokio::net::TcpStream::connect(host).await.unwrap();
        conn.write_all(
            format!("GET /{prefix}{suffix} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
        let mut response = Vec::new();
        #[allow(clippy::disallowed_methods, reason = "bounded by the timeout")]
        let read = conn.read_to_end(&mut response);
        tokio::time::timeout(std::time::Duration::from_secs(10), read)
            .await
            .unwrap()
            .unwrap();
        assert!(response.starts_with(b"HTTP/1.1 404 "), "{suffix}");
    }
}

#[tokio::test]
async fn standalone_page_limits() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let names: Vec<_> = (0..1000).map(|n| format!("{n}.txt")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("index.html", b"index")];
    entries.extend(names.iter().map(|n| (n.as_str(), b"".as_slice())));
    let bytes = vec![0; (64 << 20) + 1];
    for tar in [
        page_tar(&entries),
        page_tar(&[("index.html", &bytes)]),
        vec![0; (68 << 20) + 1],
    ] {
        let res = publish(&srv, "too-big", tar).await;
        assert_eq!(res.status(), 413);
        assert_eq!(res.headers()["connection"], "close");
    }
    // At the limit, a page is accepted: 64 MiB of files, in a tar on the
    // wire past 64 MiB. Outside index.html: the blank-page check parses it,
    // and 64 MiB of NUL bytes take it 40 s in a debug build.
    let index = b"<p>x</p>";
    let bytes = vec![0; (64 << 20) - index.len()];
    let tar = page_tar(&[("index.html", index), ("data.txt", &bytes)]);
    let res = publish(&srv, "at-limit", tar).await;
    assert_eq!(res.status(), 200);
    // Only a 413 closes the connection: a page refused in 400 keeps it.
    let res = publish(&srv, "refused", page_tar(&[("invalid.pkl", b"x")])).await;
    assert_eq!(res.status(), 400);
    assert!(
        res.headers()
            .get("connection")
            .is_none_or(|value| value != "close")
    );
}

/// Each extension of the contract is accepted, and served with its type.
#[tokio::test]
async fn standalone_page_types() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let types = [
        ("index.html", "text/html; charset=utf-8"),
        ("a.css", "text/css; charset=utf-8"),
        ("a.js", "text/javascript; charset=utf-8"),
        ("a.json", "application/json"),
        ("a.svg", "image/svg+xml"),
        ("a.png", "image/png"),
        ("a.jpg", "image/jpeg"),
        ("a.jpeg", "image/jpeg"),
        ("a.gif", "image/gif"),
        ("a.webp", "image/webp"),
        ("a.avif", "image/avif"),
        ("a.ico", "image/x-icon"),
        ("a.woff2", "font/woff2"),
        ("a.woff", "font/woff"),
        ("a.txt", "text/plain; charset=utf-8"),
        ("a.csv", "text/csv; charset=utf-8"),
        ("a.pdf", "application/pdf"),
    ];
    let files: Vec<(&str, &[u8])> = types
        .iter()
        .map(|(path, _)| (*path, path.as_bytes()))
        .collect();
    let page = page_link(publish(&srv, "types", page_tar(&files)).await).await;
    for (path, mime) in types {
        let res = srv.anon.get(format!("{page}{path}")).send().await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(res.headers()["content-type"], mime, "{path}");
    }
}

/// A page whose body is empty once parsed shows the human a blank tab: an
/// unclosed comment, `<script>` or `<style>` swallows the rest of the file.
/// serfa refuses it and keeps the page it had.
#[tokio::test]
async fn a_page_that_shows_nothing_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let put = async |html: &str| {
        let url = format!("{}/forms/q/page", srv.url);
        srv.http
            .put(url)
            .body(html.to_owned())
            .send()
            .await
            .unwrap()
    };
    assert_eq!(put("<p>kept</p>").await.status(), 200);
    for html in [
        "<!doctype html><title>t</title><!-- rewrite the <h1>Q</h1><form></form></main><script>go()</script>",
        "<!doctype html><title>t</title><style>main {}<body><h1>Q</h1>",
        "<!doctype html><script>go()<body><h1>Q</h1>",
        "<!doctype html><title>t</title><body> <!-- nothing --> </body>",
    ] {
        let res = put(html).await;
        assert_eq!(res.status(), 400, "{html}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "request_invalid", "{html}");
    }
    // A body with only a script builds its page: it is kept.
    assert_eq!(
        put("<body><script>go()</script></body>").await.status(),
        200
    );
    let page = srv.http.get(format!("{}/forms/q/page", srv.url)).send();
    assert_eq!(
        page.await.unwrap().text().await.unwrap(),
        "<body><script>go()</script></body>"
    );
}

/// `serfa publish` sends its page through `PUT /pages/{id}`: an `index.html`
/// whose body is empty once parsed is refused there too, and nothing is
/// published under the id.
#[tokio::test]
async fn a_standalone_page_that_shows_nothing_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let blank = b"<!doctype html><title>t</title><!-- rewrite the <main><h1>Report</h1></main>";
    let res = publish(&srv, "report", page_tar(&[("index.html", blank)])).await;
    assert_eq!(res.status(), 400);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "request_invalid");
    let listing: Value = srv
        .http
        .get(format!("{}/pages", srv.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listing, serde_json::json!([]));
}

/// Contract v5: a question closes, cancelled or superseded; the
/// links show both ways, with the state of each linked question.
#[tokio::test]
async fn closing_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let url = |path: &str| format!("{}{path}", srv.url);
    let post = async |path: &str, body: Value| {
        let res = srv.http.post(url(path)).json(&body).send().await.unwrap();
        (res.status().as_u16(), res.json::<Value>().await.unwrap())
    };
    let get = async |id: &str| -> Value {
        let res = srv.http.get(url(&format!("/forms/{id}"))).send().await;
        res.unwrap().json().await.unwrap()
    };
    for id in ["v0", "v1", "other", "kept"] {
        let (status, q) = post("/forms", json!({"id": id, "schema": {}})).await;
        assert_eq!(status, 201, "{q}");
        // Open and alone: v4's fields, nothing more.
        assert!(
            q.get("closure").is_none() && q.get("links").is_none(),
            "{q}"
        );
    }
    assert_eq!(srv.post("v1", r#"{"comment":"on time"}"#).await, 201);

    // A question replaces v1, which it closes, and follows v0.
    let (status, v2) = post(
        "/forms",
        json!({"id": "v2", "schema": {}, "supersedes": ["v1"], "follows": ["v0"]}),
    )
    .await;
    assert_eq!(status, 201, "{v2}");
    // null counts as absent.
    let (status, q) = post("/forms", json!({"id": "n", "schema": {}, "follows": null})).await;
    assert_eq!(status, 201, "{q}");
    assert_eq!(
        v2["links"],
        json!([
            {"id": "v1", "relation": "supersedes", "state": "superseded"},
            {"id": "v0", "relation": "follows", "state": "open"},
        ])
    );
    assert!(v2.get("closure").is_none());
    let v1 = get("v1").await;
    assert_eq!(
        v1["closure"],
        json!({"reason": "superseded", "superseded_by": "v2",
               "closed_at": v2["created_at"], "provenance": "account_token"})
    );
    assert_eq!(
        v1["links"],
        json!([{"id": "v2", "relation": "superseded_by", "state": "open"}])
    );
    assert_eq!(
        get("v0").await["links"],
        json!([{"id": "v2", "relation": "followed_by", "state": "open"}])
    );
    let all: Vec<Value> = srv
        .http
        .get(url("/forms"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let listed = all.iter().find(|q| q["id"] == "v1").unwrap();
    assert_eq!(listed["closure"], v1["closure"]);
    assert_eq!(listed["links"], v1["links"]);

    // Closed already: closed or superseded again, it is refused.
    for body in [
        json!({"ids": ["v1"], "reason": "cancelled"}),
        json!({"ids": ["v1"], "reason": "superseded", "superseded_by": "v0"}),
    ] {
        let (status, e) = post("/closures", body).await;
        assert_eq!((status, &e["error"]["code"]), (409, &json!("form_closed")));
    }
    let (status, e) = post(
        "/forms",
        json!({"id": "v3", "schema": {}, "supersedes": ["v1"]}),
    )
    .await;
    assert_eq!((status, &e["error"]["code"]), (409, &json!("form_closed")));
    assert_eq!(get("v3").await["error"]["code"], "form_not_found");

    // Several at once, or none: an unknown id closes nothing.
    let (status, e) = post(
        "/closures",
        json!({"ids": ["kept", "nope"], "reason": "cancelled"}),
    )
    .await;
    assert_eq!(
        (status, &e["error"]["code"]),
        (404, &json!("form_not_found"))
    );
    assert!(get("kept").await.get("closure").is_none());
    let (status, closed) = post(
        "/closures",
        json!({"ids": ["other", "kept"], "reason": "cancelled", "comment": "plus utile"}),
    )
    .await;
    assert_eq!(status, 200, "{closed}");
    assert_eq!(closed[0]["id"], "other");
    assert_eq!(closed[1]["id"], "kept");
    // The result leaves the comment out (contract v8): each question keeps it.
    let closure = &closed[0]["closure"];
    assert_eq!(closure, &closed[1]["closure"]);
    assert_eq!(
        *closure,
        json!({"reason": "cancelled", "closed_at": closure["closed_at"],
               "provenance": "account_token"})
    );
    let mut kept = get("other").await["closure"].clone();
    assert_eq!(kept["comment"], "plus utile");
    kept.as_object_mut().unwrap().remove("comment");
    assert_eq!(kept, *closure);

    // What the body must say.
    for (body, path) in [
        (json!({"reason": "cancelled"}), "/ids"),
        (json!({"ids": ["v0"]}), "/reason"),
        (json!({"ids": "v0", "reason": "cancelled"}), "/ids"),
        (json!({"ids": ["v0"], "reason": "done"}), "/reason"),
        (
            json!({"ids": ["v0"], "reason": "superseded"}),
            "/superseded_by",
        ),
        (
            json!({"ids": ["v0"], "reason": "cancelled", "superseded_by": "v2"}),
            "/superseded_by",
        ),
        (
            json!({"ids": ["v0"], "reason": "cancelled", "comment": 1}),
            "/comment",
        ),
        (
            json!({"ids": ["v0"], "reason": "cancelled", "by": "x"}),
            "/by",
        ),
    ] {
        let (status, e) = post("/closures", body.clone()).await;
        assert_eq!(status, 400, "{body}: {e}");
        assert_eq!(e["error"]["details"][0]["path"], path, "{body}: {e}");
    }
    for body in [
        json!({"ids": [], "reason": "cancelled"}),
        json!({"ids": ["v0", "v0"], "reason": "cancelled"}),
        json!({"ids": ["v0"], "reason": "superseded", "superseded_by": "v0"}),
    ] {
        let (status, e) = post("/closures", body.clone()).await;
        assert_eq!(
            (status, &e["error"]["code"]),
            (400, &json!("request_invalid")),
            "{body}"
        );
    }
    assert!(get("v0").await.get("closure").is_none());
    // A body near 1 MiB of ids is refused at once: at most 1000 named per
    // request, checked in linear time (a quadratic check took minutes).
    let many: Vec<String> = (0..100_000).map(|i| format!("q{i}")).collect();
    let start = std::time::Instant::now();
    let (status, e) = post("/closures", json!({"ids": many, "reason": "cancelled"})).await;
    assert_eq!(
        (status, &e["error"]["code"]),
        (400, &json!("request_invalid")),
        "{e}"
    );
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap()
            .contains("at most 1000"),
        "{e}"
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
    // Null counts as absent for the optional fields.
    let (status, q) = post("/forms", json!({"id": "nulls", "schema": {}})).await;
    assert_eq!(status, 201, "{q}");
    let (status, closed) = post(
        "/closures",
        json!({"ids": ["nulls"], "reason": "cancelled", "superseded_by": null, "comment": null}),
    )
    .await;
    assert_eq!(status, 200, "{closed}");
    let closure = &closed[0]["closure"];
    assert_eq!(closure["reason"], "cancelled", "{closed}");
    assert!(
        closure.get("superseded_by").is_none() && closure.get("comment").is_none(),
        "{closed}"
    );
    for body in [
        json!({"id": "v4", "schema": {}, "follows": "v0"}),
        json!({"id": "v4", "schema": {}, "supersedes": [1]}),
    ] {
        let (status, e) = post("/forms", body.clone()).await;
        assert_eq!(status, 400, "{body}: {e}");
    }

    // An answer to a closed question is an answer like any other.
    let res = srv
        .http
        .post(url("/forms/v1/answers"))
        .body(r#"{"comment":"too late"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let stored: Value = res.json().await.unwrap();
    assert!(stored.get("late").is_none(), "{stored}");
    let answers = get("v1").await["answers"].clone();
    assert_eq!(answers[1], stored);

    // A link after the fact: a link only, nothing closes.
    let (status, q) = post("/forms/v2/links", json!({"follows": ["other", "v0"]})).await;
    assert_eq!(status, 200, "{q}");
    assert_eq!(
        q["links"],
        json!([
            {"id": "v1", "relation": "supersedes", "state": "superseded"},
            {"id": "v0", "relation": "follows", "state": "open"},
            {"id": "other", "relation": "follows", "state": "cancelled"},
        ])
    );
    let (status, e) = post("/forms/v2/links", json!({"follows": ["nope"]})).await;
    assert_eq!(
        (status, &e["error"]["code"]),
        (404, &json!("form_not_found"))
    );
    let (status, _) = post("/forms/nope/links", json!({"follows": ["v0"]})).await;
    assert_eq!(status, 404);
    for body in [
        json!({}),
        json!({"follows": ["v2"]}),
        json!({"follows": []}),
        json!({"x": ["v0"]}),
        json!({"follows": ["v0"], "x": 1}),
    ] {
        let (status, e) = post("/forms/v2/links", body.clone()).await;
        assert_eq!(status, 400, "{body}: {e}");
    }
    // A member sent twice is refused, not the last one kept.
    let res = srv
        .http
        .post(url("/forms/v2/links"))
        .header("content-type", "application/json")
        .body(r#"{"follows":["v0"],"follows":["other"]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    let e: Value = res.json().await.unwrap();
    assert_eq!(e["error"]["details"][0]["path"], "/follows", "{e}");

    // A question that replaces one and follows another, closed in its turn,
    // superseded with a comment; closed again, it is refused.
    let (status, m2) = post(
        "/forms",
        json!({"id": "m2", "schema": {}, "supersedes": ["v0"], "follows": ["v2"]}),
    )
    .await;
    assert_eq!(status, 201, "{m2}");
    assert_eq!(
        m2["links"][0],
        json!({"id": "v0", "relation": "supersedes", "state": "superseded"})
    );
    assert_eq!(get("v0").await["closure"]["superseded_by"], "m2");
    let (status, closed) = post(
        "/closures",
        json!({"ids": ["m2"], "reason": "superseded", "superseded_by": "v2", "comment": "fusion"}),
    )
    .await;
    assert_eq!(status, 200, "{closed}");
    assert_eq!(closed[0]["id"], "m2");
    assert_eq!(closed[0]["closure"]["superseded_by"], "v2");
    assert_eq!(get("m2").await["closure"]["comment"], "fusion");
    let (status, e) = post(
        "/closures",
        json!({"ids": ["m2"], "reason": "cancelled", "superseded_by": null, "comment": null}),
    )
    .await;
    assert_eq!((status, &e["error"]["code"]), (409, &json!("form_closed")));
    // A closed question follows another; a list is a list.
    let (status, q) = post("/forms/kept/links", json!({"follows": ["v2"]})).await;
    assert_eq!(status, 200, "{q}");
    assert_eq!(
        q["links"],
        json!([{"id": "v2", "relation": "follows", "state": "open"}])
    );
    let (status, e) = post("/forms/kept/links", json!({"follows": "v2"})).await;
    assert_eq!(status, 400, "{e}");
    assert_eq!(e["error"]["details"][0]["path"], "/follows");
    let q = get("v1").await;
    assert_eq!(q["closure"], v1["closure"]);
    assert_eq!(q["answers"][1], stored);
}

/// Contract v5: a closed question reopens, several at once or none. Its
/// closure goes, its answers and links stay: a link says nothing of the
/// state of the questions it joins.
#[tokio::test]
async fn reopening_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let url = |path: &str| format!("{}{path}", srv.url);
    let post = async |path: &str, body: Value| {
        let res = srv.http.post(url(path)).json(&body).send().await.unwrap();
        (res.status().as_u16(), res.json::<Value>().await.unwrap())
    };
    let get = async |id: &str| -> Value {
        let res = srv.http.get(url(&format!("/forms/{id}"))).send().await;
        res.unwrap().json().await.unwrap()
    };
    for id in ["v1", "a", "b", "open"] {
        create(&srv, id).await;
    }
    assert_eq!(srv.post("v1", r#"{"comment":"before"}"#).await, 201);
    let (status, _) = post(
        "/forms",
        json!({"id": "v2", "schema": {}, "supersedes": ["v1"]}),
    )
    .await;
    assert_eq!(status, 201);
    let (status, _) = post(
        "/closures",
        json!({"ids": ["a", "b"], "reason": "cancelled"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(srv.post("v1", r#"{"comment":"while closed"}"#).await, 201);
    let closed = get("v1").await;

    let (status, reopened) = post("/reopenings", json!({"ids": ["v1"]})).await;
    assert_eq!(status, 200, "{reopened}");
    let v1 = get("v1").await;
    assert!(v1.get("closure").is_none(), "{v1}");
    assert_eq!(
        reopened,
        json!([{"id": "v1", "reopened_at": v1["reopened_at"]}])
    );
    let at: jiff::Timestamp = v1["reopened_at"].as_str().unwrap().parse().unwrap();
    let closed_at: jiff::Timestamp = closed["closure"]["closed_at"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(at >= closed_at, "{v1}");
    assert_eq!(v1["answers"], closed["answers"]);
    // The link keeps its nature: v2 still supersedes v1, now open.
    assert_eq!(
        v1["links"],
        json!([{"id": "v2", "relation": "superseded_by", "state": "open"}])
    );
    assert_eq!(
        get("v2").await["links"],
        json!([{"id": "v1", "relation": "supersedes", "state": "open"}])
    );
    let res = srv.http.get(url("/forms")).send().await.unwrap();
    let all: Vec<Value> = res.json().await.unwrap();
    let listed = all.iter().find(|q| q["id"] == "v1").unwrap();
    assert_eq!(listed["reopened_at"], v1["reopened_at"]);

    // Closed again, for another reason: the link stays, once.
    let (status, _) = post("/closures", json!({"ids": ["v1"], "reason": "cancelled"})).await;
    assert_eq!(status, 200);
    let again = get("v1").await;
    assert_eq!(again["closure"]["reason"], "cancelled");
    assert_eq!(again["reopened_at"], v1["reopened_at"]);
    assert_eq!(again["links"], v1["links"]);
    assert_eq!(post("/reopenings", json!({"ids": ["v1"]})).await.0, 200);
    let (status, _) = post(
        "/closures",
        json!({"ids": ["v1"], "reason": "superseded", "superseded_by": "v2"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(get("v1").await["links"], v1["links"]);

    // All of them or none: an open question, an unknown one.
    for (ids, status, code) in [
        (json!(["a", "open"]), 409, "form_open"),
        (json!(["a", "nope"]), 404, "form_not_found"),
        (json!(["a", "a"]), 400, "request_invalid"),
        (json!([]), 400, "request_invalid"),
    ] {
        let (got, e) = post("/reopenings", json!({"ids": ids})).await;
        assert_eq!((got, &e["error"]["code"]), (status, &json!(code)), "{e}");
    }
    assert!(get("a").await.get("closure").is_some(), "all or nothing");
    assert_eq!(
        post("/reopenings", json!({"ids": ["a", "b"]})).await.0,
        200,
        "several at once"
    );
    for (body, path) in [
        (r#"{}"#, "/ids"),
        (r#"{"ids":null}"#, "/ids"),
        (r#"{"ids":"v1"}"#, "/ids"),
        (r#"{"ids":["v1"],"x":1}"#, "/x"),
        (r#"{"x":["v1"]}"#, "/x"),
        (r#"{"ids":["a"],"ids":["v1"]}"#, "/ids"),
        ("[]", ""),
    ] {
        let res = srv.http.post(url("/reopenings")).body(body);
        let res = res.send().await.unwrap();
        assert_eq!(res.status(), 400, "{body}");
        let e: Value = res.json().await.unwrap();
        assert_eq!(e["error"]["details"][0]["path"], path, "{body}: {e}");
    }
    assert!(get("v1").await.get("closure").is_some());
}

/// A watch on a reopened question gets every answer past the ones it read,
/// those sent while the question was closed included, each once.
#[tokio::test]
async fn a_reopened_question_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let write = async |path: &str, body: Value| {
        let res = srv.http.post(format!("{}{path}", srv.url)).json(&body);
        assert_eq!(res.send().await.unwrap().status(), 200, "{path}");
    };
    assert_eq!(srv.post("q", r#"{"answer":1}"#).await, 201);
    write("/closures", json!({"ids": ["q"], "reason": "cancelled"})).await;
    assert_eq!(srv.post("q", r#"{"answer":2}"#).await, 201);
    write("/reopenings", json!({"ids": ["q"]})).await;
    let mut stream = Events::open(&srv, "?after=1").await;
    let mut next = async || {
        let (id, a) = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("an event");
        (id, a["answer"].clone())
    };
    assert_eq!(next().await, ("2".into(), json!(2)));
    assert_eq!(srv.post("q", r#"{"answer":3}"#).await, 201);
    assert_eq!(next().await, ("3".into(), json!(3)));
    assert_eq!(srv.post("q", r#"{"answer":4}"#).await, 201);
    assert_eq!(next().await, ("4".into(), json!(4)));
}

/// The dashboard key closes questions, one or several, and does nothing
/// else it did not already do.
#[tokio::test]
async fn the_dashboard_key_closes_questions() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let url = |path: &str| format!("{}{path}", srv.url);
    for id in ["a", "b", "c", "v2"] {
        create(&srv, id).await;
    }
    let dashboard = serfa::token::dashboard_key(&srv.token);
    let close = |body: Value| {
        srv.anon
            .post(url("/closures"))
            .bearer_auth(&dashboard)
            .json(&body)
    };
    let res = close(json!({"ids": ["a", "b"], "reason": "superseded", "superseded_by": "v2"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let closed: Value = res.json().await.unwrap();
    for c in closed.as_array().unwrap() {
        assert_eq!(c["closure"]["provenance"], "dashboard_key", "{c}");
    }
    // Both sent: the token comes first, as for answers.
    let res = srv
        .anon
        .post(url("/closures"))
        .header(AUTHORIZATION, format!("Bearer {dashboard}"))
        .header(AUTHORIZATION, format!("Bearer {}", srv.token))
        .json(&json!({"ids": ["c"], "reason": "cancelled"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let closed: Value = res.json().await.unwrap();
    assert_eq!(closed[0]["closure"]["provenance"], "account_token");
    // It reopens too, and only from serfa's own origin.
    let reopen = |id: &str| {
        srv.anon
            .post(url("/reopenings"))
            .bearer_auth(&dashboard)
            .json(&json!({"ids": [id]}))
    };
    assert_eq!(reopen("a").send().await.unwrap().status(), 200);
    let res = reopen("b").header("Origin", "http://evil.example");
    assert_eq!(res.send().await.unwrap().status(), 403);
    // A write from another site is refused, the key or not.
    let res = close(json!({"ids": ["v2"], "reason": "cancelled"}))
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    // Nothing else opens to it: the other writes, a question.
    for (method, path, body) in [
        (Method::POST, "/forms", r#"{"id":"d","schema":{}}"#),
        (Method::POST, "/forms/v2/links", r#"{"follows":["a"]}"#),
        (Method::POST, "/forms/v2/answers", r#"{"comment":"x"}"#),
        (Method::GET, "/forms/v2", ""),
        (Method::GET, "/admin/dump", ""),
    ] {
        let res = srv
            .anon
            .request(method, url(path))
            .bearer_auth(&dashboard)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 401, "{path}");
    }
    // Neither nothing nor a question key closes, or reopens.
    let key = serfa::token::question_key(&srv.token, "v2");
    for res in [
        srv.anon.post(url("/reopenings")),
        srv.anon
            .post(url("/reopenings"))
            .header("Cookie", format!("serfa_key={key}")),
        srv.anon.post(url("/closures")),
        srv.anon
            .post(url("/closures"))
            .header("Cookie", format!("serfa_key={key}")),
    ] {
        let res = res
            .json(&json!({"ids": ["v2"], "reason": "cancelled"}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 401);
    }
    let q: Value = srv
        .http
        .get(url("/forms/v2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(q.get("closure").is_none(), "{q}");
}

/// The closure ends the `events` stream with a `closed` event. A stream
/// opened later gets every answer, then the closure, and ends.
#[tokio::test]
async fn a_closure_ends_the_events_stream() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    assert_eq!(srv.post("q", r#"{"answer":1}"#).await, 201);
    let mut stream = Events::open(&srv, "").await;
    let (id, a) = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
        .await
        .expect("an event");
    assert_eq!((id.as_str(), &a["answer"]), ("1", &json!(1)));
    let res = srv
        .anon
        .post(format!("{}/closures", srv.url))
        .bearer_auth(serfa::token::dashboard_key(&srv.token))
        .json(&json!({"ids": ["q"], "reason": "cancelled", "comment": "doublon"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let rest = tokio::time::timeout(std::time::Duration::from_secs(5), stream.res.text())
        .await
        .expect("the stream ends")
        .unwrap();
    let rest = stream.buf + &rest;
    let closed = |text: &str| -> Value {
        let at = text.find("event: closed\n").expect(text);
        let data = text[at..].lines().nth(1).unwrap();
        serde_json::from_str(data.strip_prefix("data: ").unwrap()).unwrap()
    };
    let event = closed(&rest);
    assert_eq!(
        (
            &event["closure"]["reason"],
            &event["closure"]["comment"],
            &event["closure"]["provenance"]
        ),
        (
            &json!("cancelled"),
            &json!("doublon"),
            &json!("dashboard_key")
        )
    );
    assert!(
        !rest.contains("id: "),
        "the closed event carries no position: {rest}"
    );

    // An answer sent after the closure is one more answer.
    assert_eq!(srv.post("q", r#"{"answer":2}"#).await, 201);
    for (query, answers) in [("", 2), ("?after=1", 1), ("?after=2", 0)] {
        let stream = Events::open(&srv, query).await;
        let text = tokio::time::timeout(std::time::Duration::from_secs(5), stream.res.text())
            .await
            .expect("a stream of a closed question ends")
            .unwrap();
        assert_eq!(
            text.matches("data: {\"answer\"").count(),
            answers,
            "{query}: {text}"
        );
        assert_eq!(closed(&text), event, "{query}");
    }
}

/// The page link of a closed question: a banner, its cookie set, and the
/// choice between the question that replaces it and answering anyway.
#[tokio::test]
async fn the_page_link_of_a_closed_question_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let url = |path: &str| format!("{}{path}", srv.url);
    for (id, schema) in [
        ("old", json!({"title": "Rétention <b>"})),
        ("new", json!({})),
        ("gone", json!({})),
        ("bare", json!({})),
        ("open", json!({})),
    ] {
        let res = srv
            .http
            .post(url("/forms"))
            .json(&json!({"id": id, "schema": schema}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
        if id != "bare" {
            assert_eq!(srv.put_page(id, format!("<p>{id}</p>")).await, 200);
        }
    }
    let close = async |body: Value| {
        let res = srv
            .http
            .post(url("/closures"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
    };
    close(
        json!({"ids": ["old"], "reason": "superseded", "superseded_by": "new",
                 "comment": "<script>alert(1)</script> voir la v2"}),
    )
    .await;
    close(json!({"ids": ["gone"], "reason": "superseded", "superseded_by": "bare"})).await;
    let link = |id: &str| {
        url(&format!(
            "/forms/{id}/page?key={}",
            serfa::token::question_key(&srv.token, id)
        ))
    };
    let open = async |id: &str| {
        let res = srv.anon.get(link(id)).send().await.unwrap();
        assert_eq!(res.status(), 200, "{id}");
        let headers = res.headers().clone();
        (headers, res.text().await.unwrap())
    };

    let (headers, html) = open("old").await;
    let cookie = headers["set-cookie"].to_str().unwrap();
    assert!(
        cookie.starts_with("serfa_key=") && cookie.contains("Path=/forms/old"),
        "{cookie}"
    );
    assert_eq!(headers["cache-control"], "no-store");
    // Its own policy, and the one of every response, in one header.
    let policies: Vec<_> = headers.get_all("content-security-policy").iter().collect();
    assert_eq!(
        policies,
        ["default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self'"]
    );
    assert!(
        !html.contains("http-equiv"),
        "a closed question does not move on by itself: {html}"
    );
    assert!(html.contains(r#"<html lang="en">"#), "{html}");
    // What the form says is in a language that nothing declares.
    assert!(
        html.contains(r#"<h1 lang="">Rétention &lt;b&gt;"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<blockquote lang="">&lt;script&gt;"#),
        "{html}"
    );
    assert!(html.contains("Archived, replaced by <b>new</b>"), "{html}");
    let to_new = format!(
        r#"href="/forms/new/page?key={}">Open new</a>"#,
        serfa::token::question_key(&srv.token, "new")
    );
    assert!(html.contains(&to_new), "{html}");
    assert!(
        html.contains(r#"href="/forms/old/page">Answer anyway</a>"#),
        "{html}"
    );
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt; voir la v2"),
        "{html}"
    );
    assert!(!html.contains("<script>"), "{html}");
    // Answer anyway: the cookie opens the page.
    let page = srv
        .anon
        .get(url("/forms/old/page"))
        .header("Cookie", cookie.split(';').next().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(page.text().await.unwrap(), "<p>old</p>");

    // Cancelled; superseded by a question without a page: nothing to open.
    let res = srv
        .http
        .post(url("/closures"))
        .json(&json!({"ids": ["new"], "reason": "cancelled"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let (_, html) = open("new").await;
    assert!(
        html.contains(">Archived<") && !html.contains(">Open "),
        "{html}"
    );
    assert!(html.contains("Answer anyway"), "{html}");
    let (_, html) = open("gone").await;
    assert!(
        html.contains("Archived, replaced by <b>bare</b>") && !html.contains(">Open "),
        "{html}"
    );
    // Reopened: the page again, without a banner.
    let res = srv.http.post(url("/reopenings"));
    let res = res.json(&json!({"ids": ["new"]})).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let (_, html) = open("new").await;
    assert!(html.contains("http-equiv=\"refresh\""), "{html}");

    // An open question: the transition page of v2, as it was.
    let (headers, html) = open("open").await;
    assert!(
        html.contains(r#"<meta http-equiv="refresh" content="0; url=/forms/open/page">"#),
        "{html}"
    );
    assert_eq!(headers["content-security-policy"], "frame-ancestors 'self'");
    // A wrong key opens nothing, closed or not.
    let res = srv
        .anon
        .get(url("/forms/old/page?key=00"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
}

/// Schemas 4 and 5: a base of schema 3 opens, migrated, then closures,
/// links and reopenings go through `dump` and `restore` as they are; a
/// copy whose closures break the schema is refused.
#[tokio::test]
async fn closures_survive_migration_dump_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let first = start(&dir.path().join("first").join("serfa.db")).await;
    for id in ["a", "b", "c"] {
        create(&first, id).await;
    }
    assert_eq!(first.post("a", r#"{"comment":"on time"}"#).await, 201);
    let dump = async |srv: &Server| -> Vec<u8> {
        let res = srv
            .http
            .get(format!("{}/admin/dump", srv.url))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        res.bytes().await.unwrap().to_vec()
    };
    // The base as serfa of schema 3 left it.
    let v3 = dir.path().join("v3").join("serfa.db");
    std::fs::create_dir_all(v3.parent().unwrap()).unwrap();
    std::fs::write(&v3, dump(&first).await).unwrap();
    rusqlite::Connection::open(&v3)
        .unwrap()
        .execute_batch(
            "DROP TABLE closures; DROP TABLE follows; DROP TABLE supersedes;
             ALTER TABLE questions DROP COLUMN reopened_at;
             PRAGMA user_version = 3;",
        )
        .unwrap();
    let v3_copy = std::fs::read(&v3).unwrap();

    let srv = start(&v3).await;
    let version: i64 = rusqlite::Connection::open(&v3)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7, "migrated at its opening");
    let res = srv
        .http
        .post(format!("{}/closures", srv.url))
        .json(&json!({"ids": ["a"], "reason": "superseded", "superseded_by": "b", "comment": "v2"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let res = srv
        .http
        .post(format!("{}/forms/b/links", srv.url))
        .json(&json!({"follows": ["c"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(srv.post("a", r#"{"comment":"while closed"}"#).await, 201);
    // c, superseded by b, then open again: the link alone remains.
    for (path, body) in [
        (
            "/closures",
            json!({"ids": ["c"], "reason": "superseded", "superseded_by": "b"}),
        ),
        ("/reopenings", json!({"ids": ["c"]})),
    ] {
        let res = srv.http.post(format!("{}{path}", srv.url)).json(&body);
        assert_eq!(res.send().await.unwrap().status(), 200, "{path}");
    }
    let read = async |srv: &Server| -> String {
        srv.http
            .get(format!("{}/forms", srv.url))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    };
    let before = read(&srv).await;
    assert!(
        before.contains(r#""reopened_at""#) && before.contains(r#""follows""#),
        "{before}"
    );

    // dump, then restore into another serfa: byte for byte.
    let copy = dump(&srv).await;
    let other = start(&dir.path().join("other").join("serfa.db")).await;
    let restore = async |body: Vec<u8>| {
        other
            .http
            .post(format!("{}/admin/restore", other.url))
            .body(body)
            .send()
            .await
            .unwrap()
    };
    assert_eq!(restore(copy.clone()).await.status(), 200);
    assert_eq!(read(&other).await, before);
    // A copy of schema 3 restores as it was, nothing closed; then the
    // latest copy again.
    assert_eq!(restore(v3_copy).await.status(), 200);
    let older = read(&other).await;
    assert!(
        !older.contains("closure") && !older.contains("reopened_at"),
        "{older}"
    );
    assert_eq!(restore(copy.clone()).await.status(), 200);
    assert_eq!(read(&other).await, before);

    // Schema 4 kept "supersedes" in the closure alone, and marked the
    // answers sent after it. Opened or restored, its links are the same,
    // and the mark is gone.
    let v4 = dir.path().join("v4").join("serfa.db");
    std::fs::create_dir_all(v4.parent().unwrap()).unwrap();
    std::fs::write(&v4, &copy).unwrap();
    rusqlite::Connection::open(&v4)
        .unwrap()
        .execute_batch(
            "DROP TABLE supersedes; ALTER TABLE questions DROP COLUMN reopened_at;
             CREATE INDEX closures_by_successor ON closures(superseded_by);
             ALTER TABLE answers ADD COLUMN late INTEGER NOT NULL DEFAULT 0 CHECK (late IN (0, 1));
             UPDATE answers SET late = 1 WHERE comment = 'while closed';
             PRAGMA user_version = 4;",
        )
        .unwrap();
    assert_eq!(restore(std::fs::read(&v4).unwrap()).await.status(), 200);
    let restored = read(&other).await;
    assert_eq!(read(&start(&v4).await).await, restored);
    let list: Vec<Value> = serde_json::from_str(&restored).unwrap();
    let a = list.iter().find(|q| q["id"] == "a").unwrap();
    assert_eq!(a["closure"]["superseded_by"], "b");
    assert_eq!(
        a["links"],
        json!([{"id": "b", "relation": "superseded_by", "state": "open"}])
    );
    assert_eq!(a["answers"][1]["comment"], "while closed");
    assert!(!restored.contains("late"), "{restored}");
    assert_eq!(restore(copy.clone()).await.status(), 200);

    // Closures and links a serfa could not have written are refused.
    for (name, sql, why) in [
        (
            "provenance",
            "UPDATE closures SET provenance = 'question_key'",
            "CHECK",
        ),
        (
            "reason",
            "UPDATE closures SET superseded_by = NULL",
            "CHECK",
        ),
        (
            "instant",
            "UPDATE closures SET closed_at = 'yesterday'",
            "RFC 3339",
        ),
        (
            "orphan",
            "INSERT INTO follows VALUES ('b', 'gone')",
            "FOREIGN KEY",
        ),
        ("self", "INSERT INTO follows VALUES ('c', 'c')", "CHECK"),
        (
            "supersedes itself",
            "INSERT INTO supersedes VALUES ('c', 'c')",
            "CHECK",
        ),
        (
            "supersedes an orphan",
            "INSERT INTO supersedes VALUES ('c', 'gone')",
            "FOREIGN KEY",
        ),
        (
            "reopened",
            "UPDATE questions SET reopened_at = 'yesterday'",
            "RFC 3339",
        ),
    ] {
        let path = dir.path().join(format!("{name}.db"));
        std::fs::write(&path, &copy).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON; {sql}"
            ))
            .unwrap();
        let res = restore(std::fs::read(&path).unwrap()).await;
        assert_eq!(res.status(), 400, "{name}");
        let e: Value = res.json().await.unwrap();
        assert!(
            e["error"]["message"].as_str().unwrap().contains(why),
            "{name}: {e}"
        );
    }
    assert_eq!(read(&other).await, before, "the base is untouched");
}

/// The bounded check explains a rejected large entry point and preserves
/// the previously published bundle. Early body content still permits a
/// larger entry point, served in full.
#[tokio::test]
async fn standalone_page_requires_content_in_the_first_mib() {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let dir = tempfile::tempdir().unwrap();
        let srv = start(&dir.path().join("serfa.db")).await;
        let kept = b"<p>kept</p>";
        let url = page_link(publish(&srv, "report", page_tar(&[("index.html", kept)])).await).await;

        let late = format!("<!--{}--><p>too late</p>", " ".repeat(1 << 20));
        let res = publish(&srv, "report", page_tar(&[("index.html", late.as_bytes())])).await;
        assert_eq!(res.status(), 400);
        let error: Value = res.json().await.unwrap();
        assert_eq!(error["error"]["code"], "request_invalid");
        assert_eq!(error["error"]["details"][0]["path"], "index.html");
        let detail = error["error"]["details"][0]["message"].as_str().unwrap();
        assert!(detail.contains("first 1 MiB"), "{detail}");
        assert!(detail.contains("separate files"), "{detail}");
        // Exactly 1 MiB is still checked in full and keeps the ordinary
        // blank-page explanation, not the oversized-prefix explanation.
        let blank = format!("<!--{}-->", " ".repeat((1 << 20) - 7));
        assert_eq!(blank.len(), 1 << 20);
        let res = publish(
            &srv,
            "report",
            page_tar(&[("index.html", blank.as_bytes())]),
        )
        .await;
        assert_eq!(res.status(), 400);
        let error: Value = res.json().await.unwrap();
        let detail = error["error"]["details"][0]["message"].as_str().unwrap();
        assert!(detail.contains("page shows nothing"), "{detail}");
        assert_eq!(
            srv.anon
                .get(&url)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap(),
            &kept[..]
        );

        let early = format!("<p>shown</p><!--{}-->", " ".repeat(1 << 20));
        let res = publish(
            &srv,
            "report",
            page_tar(&[("index.html", early.as_bytes())]),
        )
        .await;
        assert_eq!(res.status(), 200);
        assert_eq!(
            srv.anon
                .get(&url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            early
        );
    })
    .await
    .expect("bounded publication and reads");
}

/// A page over the limit is too large whatever it holds: the size check
/// comes before the UTF-8 check and the blank-page analysis, which reads
/// only the first MiB. A blank page of exactly 1 MiB is still analyzed.
#[tokio::test]
async fn a_page_over_the_limit_is_too_large_even_if_blank() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let mut invalid = vec![0xff];
    invalid.resize((1 << 20) + 1, b' ');
    for html in [
        " ".repeat((1 << 20) + 1).into_bytes(),
        format!("<!--{}", " ".repeat(1 << 20)).into_bytes(),
        invalid,
    ] {
        let res = srv
            .http
            .put(format!("{}/forms/q/page", srv.url))
            .body(html)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 413);
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "payload_too_large");
    }
    let res = srv
        .http
        .put(format!("{}/forms/q/page", srv.url))
        .body(" ".repeat(1 << 20))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "request_invalid");
}

/// The blank-page analysis of `PUT …/page` runs off the async workers:
/// on this single-threaded runtime, another request is served while a
/// page is still being analyzed. That page is slow to judge (end tags
/// under deep inline nesting, inside a `<template>`): the analysis gives
/// up at its work cap and lets it through.
#[tokio::test]
async fn page_analysis_leaves_the_server_responsive() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let html = format!(
        "<template>{}{}",
        "<span>".repeat(500),
        "</x>".repeat(((1 << 20) - 3010) / 4)
    );
    let put = srv
        .http
        .put(format!("{}/forms/q/page", srv.url))
        .body(html)
        .send();
    let mut put = std::pin::pin!(put);
    let wait = |ms| std::time::Duration::from_millis(ms);
    let analyzing = tokio::time::timeout(wait(500), &mut put).await;
    assert!(analyzing.is_err(), "the analysis ended too soon");
    let list = srv.http.get(format!("{}/forms", srv.url)).send();
    let res = tokio::time::timeout(wait(5000), list).await;
    assert_eq!(res.expect("served in time").unwrap().status(), 200);
    let analyzing = tokio::time::timeout(wait(100), &mut put).await;
    assert!(analyzing.is_err(), "served only once the analysis ended");
    let res = tokio::time::timeout(wait(60_000), put).await;
    assert_eq!(res.expect("the analysis ends").unwrap().status(), 200);
}

/// The quickstart page of the README declares its charset in a `<meta>`:
/// it is published, as a question page and as a standalone page.
#[tokio::test]
async fn the_quickstart_page_is_published() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    create(&srv, "q").await;
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../examples/quickstart/announcement.html"
    );
    let html = std::fs::read(path).unwrap();
    assert!(String::from_utf8_lossy(&html).contains("<meta charset"));
    let res = srv
        .http
        .put(format!("{}/forms/q/page", srv.url))
        .body(html.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let res = publish(&srv, "announcement", page_tar(&[("index.html", &html)])).await;
    assert_eq!(res.status(), 200);
}

/// A clock the test sets: a limit in time is tested without waiting for it.
#[derive(Clone)]
struct SetClock(std::sync::Arc<std::sync::Mutex<&'static str>>);

impl serfa_core::Clock for SetClock {
    fn now(&self) -> serfa_core::Timestamp {
        serfa_core::Timestamp((*self.0.lock().unwrap()).to_owned())
    }
}

struct NoSignal;

impl serfa_core::AnswerSignal for NoSignal {
    fn answer_added(&self, _: &str) {}
    fn question_closed(&self, _: &str) {}
}

/// serfa on the base at `db`, at the time of the clock it returns.
async fn start_at(db: &Path, now: &'static str) -> (Server, SetClock) {
    let clock = SetClock(std::sync::Arc::new(std::sync::Mutex::new(now)));
    let app = serfa::App::open(db);
    let store = app.store.clone().expect("a base serfa can serve");
    let serfa = serfa_core::Serfa::new(
        Box::new(store),
        Box::new(serfa::schema::JsonSchema),
        Box::new(clock.clone()),
        Box::new(NoSignal),
    );
    let serfa = std::sync::Arc::new(serfa);
    (serve(serfa::App { serfa, ..app }).await, clock)
}

/// Writes `n` answers of the form `id` in the base at `db`, as its link left
/// them on 1 December.
fn fill(db: &Path, id: &str, n: usize) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2)
             INSERT INTO answers (question_id, comment, created_at, provenance)
             SELECT ?1, 'x', '2026-12-01T10:00:00Z', 'question_key' FROM n",
            rusqlite::params![id, n as i64],
        )
        .unwrap();
}

impl Server {
    /// Answers `id` as its page does: with the key of its link, in a cookie.
    async fn by_link(&self, id: &str, body: &'static str) -> reqwest::Response {
        let key = serfa::token::question_key(&self.token, id);
        self.anon
            .post(format!("{}/forms/{id}/answers", self.url))
            .header("Cookie", format!("serfa_key={key}"))
            .body(body)
            .send()
            .await
            .unwrap()
    }
}

/// A form that takes nothing more from its link: `409`, and no time to retry.
async fn is_full(res: reqwest::Response) {
    assert_eq!(res.status(), 409);
    assert!(!res.headers().contains_key("retry-after"));
    let error: Value = res.json().await.unwrap();
    assert_eq!(error["error"]["code"], "form_full", "{error}");
    let message = "this form is full: it takes at most 1000 answers from its link";
    assert_eq!(error["error"]["message"], message);
}

const COMMENT: &str = r#"{"comment":"x"}"#;

/// A link takes the 1,000th answer and refuses the next, whatever became of
/// the form since; the token, and the links of other forms, go on.
#[tokio::test]
async fn a_link_sends_a_thousand_answers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    let body = json!({"id": "q", "schema": {"type": "object"}});
    assert_eq!(srv.post_json("/forms", body).await.0, 201);
    create(&srv, "other").await;
    fill(&db, "q", 998);

    // An answer that breaks the schema is kept: it counts as the others.
    let flagged = srv.by_link("q", r#"{"answer":1}"#).await;
    assert_eq!(flagged.status(), 201);
    let flagged: Value = flagged.json().await.unwrap();
    assert_eq!(flagged["valid"], false);
    // An answer to a closed form is kept too.
    let closing = json!({"ids": ["q"], "reason": "cancelled"});
    assert_eq!(srv.post_json("/closures", closing).await.0, 200);
    assert_eq!(srv.by_link("q", COMMENT).await.status(), 201);
    is_full(srv.by_link("q", COMMENT).await).await;
    // Reopened, the form keeps its answers: it is as full as before.
    let reopening = json!({"ids": ["q"]});
    assert_eq!(srv.post_json("/reopenings", reopening).await.0, 200);
    is_full(srv.by_link("q", COMMENT).await).await;

    assert_eq!(srv.post("q", COMMENT).await, 201);
    assert_eq!(srv.by_link("other", COMMENT).await.status(), 201);
    let (_, q) = srv.get_json("/forms/q").await;
    assert_eq!(q["answers"].as_array().unwrap().len(), 1001);
}

/// The answer that reaches 64 MiB passes, the next one has no room; the
/// token goes on.
#[tokio::test]
async fn a_link_sends_64_mib() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;
    // Each row also holds its empty list of errors, two bytes; COMMENT is one
    // byte more.
    let before = "x".repeat((64 << 20) - 2 - 3);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO answers (question_id, comment, created_at, provenance)
             VALUES ('q', ?1, '2026-12-01T10:00:00Z', 'question_key')",
            [before],
        )
        .unwrap();
    assert_eq!(srv.by_link("q", COMMENT).await.status(), 201);
    let res = srv.by_link("q", COMMENT).await;
    assert_eq!(res.status(), 409);
    assert!(!res.headers().contains_key("retry-after"));
    let error: Value = res.json().await.unwrap();
    assert_eq!(error["error"]["code"], "form_full", "{error}");
    let message = "this form has no room for this answer: \
                   those from its link take at most 64 MiB";
    assert_eq!(error["error"]["message"], message);
    assert_eq!(srv.post("q", COMMENT).await, 201);
}

/// Thirty answers a minute through the link: the next is told how long to
/// wait, then passes. The token goes on meanwhile.
#[tokio::test]
async fn a_link_too_fast_says_when_to_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (srv, clock) = start_at(&dir.path().join("serfa.db"), "2026-12-24T10:00:00Z").await;
    create(&srv, "q").await;
    create(&srv, "other").await;
    for n in 1..=30 {
        assert_eq!(srv.by_link("q", COMMENT).await.status(), 201, "answer {n}");
    }
    *clock.0.lock().unwrap() = "2026-12-24T10:00:47.5Z";
    let res = srv.by_link("q", COMMENT).await;
    assert_eq!(res.status(), 429);
    assert_eq!(res.headers()["retry-after"], "13");
    assert_eq!(res.headers()["content-type"], "application/json");
    let error: Value = res.json().await.unwrap();
    assert_eq!(error["error"]["code"], "rate_limited", "{error}");
    let message = "this form takes at most 30 answers a minute from its link: \
                   send yours again in 13 s";
    assert_eq!(error["error"]["message"], message);

    assert_eq!(srv.post("q", COMMENT).await, 201);
    assert_eq!(srv.by_link("other", COMMENT).await.status(), 201);
    *clock.0.lock().unwrap() = "2026-12-24T10:01:00Z";
    assert_eq!(srv.by_link("q", COMMENT).await.status(), 201);
}

/// Answers sent at once are counted one after the other: they do not pass a
/// limit together.
#[tokio::test]
async fn answers_sent_at_once_stop_at_the_limits() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let (srv, _clock) = start_at(&db, "2026-12-24T10:00:00Z").await;
    for (id, before, passed, refused) in [("full", 995, 5, 409), ("fast", 0, 30, 429)] {
        create(&srv, id).await;
        fill(&db, id, before);
        let posts = (0..50).map(|_| srv.by_link(id, COMMENT));
        let mut statuses: Vec<u16> = futures_util::future::join_all(posts)
            .await
            .iter()
            .map(|res| res.status().as_u16())
            .collect();
        statuses.sort_unstable();
        let expected = [vec![201; passed], vec![refused; 50 - passed]].concat();
        assert_eq!(statuses, expected, "{id}");
    }
}

/// A base from before the limits, one form already past them: it opens,
/// reads, and goes through `dump` and `restore` whole. Only the next answers
/// from the link are refused.
#[tokio::test]
async fn a_form_already_past_the_limits_keeps_its_answers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let made = start(&db).await;
    create(&made, "q").await;
    fill(&db, "q", 1500);

    let copy = dir.path().join("opened.db");
    let dump = made.http.get(format!("{}/admin/dump", made.url)).send();
    let dump = dump.await.unwrap().bytes().await.unwrap();
    std::fs::write(&copy, &dump).unwrap();
    let srv = start(&copy).await;
    for restored in [false, true] {
        if restored {
            let res = srv.http.post(format!("{}/admin/restore", srv.url));
            assert_eq!(res.body(dump.clone()).send().await.unwrap().status(), 200);
        }
        let (status, q) = srv.get_json("/forms/q").await;
        assert_eq!(status, 200);
        assert_eq!(q["answers"].as_array().unwrap().len(), 1500);
        is_full(srv.by_link("q", COMMENT).await).await;
        assert_eq!(srv.post("q", COMMENT).await, 201);
    }
}

/// The errors of the largest answer, and of the largest schema refused, take
/// at most their bound beside what was sent; a refusal says each one once.
#[tokio::test]
async fn errors_are_bounded_whatever_the_size_sent() {
    // Of the list of errors, and of the rest of the reply.
    const BOUND: usize = (64 << 10) + 1024;
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&dir.path().join("serfa.db")).await;
    let open = json!({"additionalProperties": {"items": {"type": "string"}}, "maxProperties": 0});
    let texts = json!({"properties": {"t": {"type": "string", "maxLength": 5, "pattern": "^a$"}}});
    for (id, schema) in [("open", open), ("texts", texts)] {
        let (status, form) = srv
            .post_json("/forms", json!({"id": id, "schema": schema}))
            .await;
        assert_eq!(status, 201, "{form}");
    }
    let name = |len: usize, values: usize| json!({"answer": {"n".repeat(len): vec![0; values]}});
    for (id, body) in [
        ("open", name(1_000_000, 10)),
        ("open", name(20_000, 4_000)),
        ("open", name(10, 50)),
        ("texts", json!({"answer": {"t": "\"".repeat(500_000)}})),
    ] {
        let sent = body.to_string();
        let res = srv
            .http
            .post(format!("{}/forms/{id}/answers", srv.url))
            .body(sent.clone());
        let res = res.send().await.unwrap();
        assert_eq!(res.status(), 201);
        let reply = res.bytes().await.unwrap();
        assert!(
            reply.len() <= sent.len() + BOUND,
            "{} for {}",
            reply.len(),
            sent.len()
        );
        let answer: Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(answer["valid"], false);
        assert_eq!(answer["answer"], body["answer"], "kept whole");
    }

    let unknown: serde_json::Map<_, _> = (0..90).map(|k| (format!("k{k}"), json!(0))).collect();
    let schema = json!({"properties": {"n".repeat(10_000): unknown}});
    let body = json!({"id": "refused", "schema": schema}).to_string();
    let res = srv
        .http
        .post(format!("{}/forms", srv.url))
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 422);
    let reply = res.text().await.unwrap();
    assert!(reply.len() <= BOUND, "{}", reply.len());
    let error: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(error["error"]["message"], "invalid schema");
    let details = error["error"]["details"].as_array().unwrap();
    assert!(details.len() > 10, "{}", details.len());
    let first = details[0]["path"].as_str().unwrap();
    assert!(
        first.starts_with("/schema/properties/nnn") && first.contains("/k"),
        "{first}"
    );
}

/// Contract v8: the comment of a closure is kept once per form, so the more
/// forms it closes, the shorter it is. At the worst, 1,000 forms: the closure
/// answers little, and the list grows by at most 2 MiB.
#[tokio::test]
async fn closing_many_forms_bounds_the_comment() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
             INSERT INTO questions (id, schema, created_at)
             SELECT 'f' || i, '{}', '2026-12-01T10:00:00Z' FROM n",
            [],
        )
        .unwrap();
    let ids: Vec<String> = (1..=1000).map(|i| format!("f{i}")).collect();
    // A quote takes two bytes in JSON: the most a comment can grow.
    let close = async |bytes: usize| {
        let body = json!({"ids": ids, "reason": "cancelled", "comment": "\"".repeat(bytes)});
        srv.post_json("/closures", body).await
    };
    let (_, before) = srv.get_json("/forms").await;
    for bytes in [64 << 10, 1049] {
        let (status, e) = close(bytes).await;
        assert_eq!(status, 413, "{bytes}");
        assert_eq!(e["error"]["code"], "closure_too_large", "{e}");
        let message = "this comment is too long to close 1000 forms at once: \
                       it takes at most 1048 bytes. Shorten it, or close fewer forms at once";
        assert_eq!(e["error"]["message"], message);
    }
    assert_eq!(srv.get_json("/forms").await.1, before, "nothing closed");

    let (status, closed) = close(1048).await;
    assert_eq!(status, 200);
    assert_eq!(closed.as_array().unwrap().len(), 1000);
    // Without the comment, a form takes about a hundred bytes.
    let size = closed.to_string().len();
    assert!(size < 200_000, "{size}");
    let (_, after) = srv.get_json("/forms").await;
    assert_eq!(after[0]["closure"]["comment"], "\"".repeat(1048));
    let grown = after.to_string().len() - before.to_string().len();
    assert!(grown < (2 << 20) + 200_000, "{grown}");
}

/// A validator that lets nothing out before it is told to: how many answers
/// are in it, and how many were at most.
#[derive(Clone, Default)]
struct Held(std::sync::Arc<(std::sync::Mutex<HeldState>, std::sync::Condvar)>);

#[derive(Default)]
struct HeldState {
    now: usize,
    most: usize,
    open: bool,
}

impl serfa_core::SchemaValidator for Held {
    fn check_schema(&self, _: &serfa_core::Json) -> Result<(), Vec<serfa_core::SchemaError>> {
        Ok(())
    }
    fn validate(
        &self,
        _: &serfa_core::Json,
        _: &serfa_core::Json,
    ) -> Result<Vec<serfa_core::SchemaError>, String> {
        let (state, changed) = &*self.0;
        let mut held = state.lock().unwrap();
        held.now += 1;
        held.most = held.most.max(held.now);
        let bound = std::time::Duration::from_secs(30);
        let (mut held, _) = changed
            .wait_timeout_while(held, bound, |h| !h.open)
            .unwrap();
        held.now -= 1;
        Ok(Vec::new())
    }
}

/// serfa on the base at `db`, its answers validated by `validator`.
async fn start_with(db: &Path, validator: Held) -> Server {
    let app = serfa::App::open(db);
    let store = app.store.clone().expect("a base serfa can serve");
    let clock = SetClock(std::sync::Arc::new(std::sync::Mutex::new(
        "2026-12-26T10:00:00Z",
    )));
    let serfa = serfa_core::Serfa::new(
        Box::new(store),
        Box::new(validator),
        Box::new(clock),
        Box::new(NoSignal),
    );
    let serfa = std::sync::Arc::new(serfa);
    serve(serfa::App { serfa, ..app }).await
}

/// Contract v9: whoever sends them, answers are validated a few at a time.
/// The others wait, and pass in their turn.
#[tokio::test]
async fn answers_sent_at_once_are_validated_a_few_at_a_time() {
    use serfa::slots::MAX_VALIDATIONS;

    let dir = tempfile::tempdir().unwrap();
    let validator = Held::default();
    let srv = start_with(&dir.path().join("serfa.db"), validator.clone()).await;
    create(&srv, "q").await;
    let sent = MAX_VALIDATIONS + 6;
    let answers = futures_util::future::join_all((0..sent).map(|n| {
        let srv = &srv;
        async move {
            let body = r#"{"answer":1}"#;
            match n % 2 {
                0 => srv.by_link("q", body).await.status(),
                _ => srv.post("q", body).await,
            }
        }
    }));
    let mut answers = std::pin::pin!(answers);
    let (state, changed) = &*validator.0;
    // One more than the limit would come in this time.
    let waited = tokio::time::timeout(std::time::Duration::from_secs(1), &mut answers).await;
    assert!(waited.is_err(), "validated before they were let out");
    let most = state.lock().unwrap().most;
    state.lock().unwrap().open = true;
    changed.notify_all();
    let bound = std::time::Duration::from_secs(20);
    let statuses = tokio::time::timeout(bound, answers).await.expect("in time");
    assert_eq!(statuses, vec![201; sent]);
    assert_eq!(most, MAX_VALIDATIONS);
}

/// Takes the only turn of `slots` until the sender it returns is used.
async fn take_turn(slots: &serfa::slots::Slots) -> std::sync::mpsc::Sender<()> {
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let (started, has_started) = tokio::sync::oneshot::channel();
    let slots = slots.clone();
    tokio::spawn(async move {
        let work = move || {
            started.send(()).unwrap();
            let told = ended.recv_timeout(std::time::Duration::from_secs(30));
            assert!(told.is_ok(), "nobody ended this turn");
            Ok(())
        };
        slots.run(work).await.unwrap();
    });
    let bound = std::time::Duration::from_secs(30);
    tokio::time::timeout(bound, has_started)
        .await
        .expect("in time")
        .unwrap();
    end
}

/// `503 server_busy` once the wait is over: the answers from a link and with
/// the token, a form page and a standalone page. The turns of the ones are
/// not those of the others.
#[tokio::test]
async fn a_busy_serfa_says_so() {
    use serfa::slots::Slots;

    let dir = tempfile::tempdir().unwrap();
    let mut app = serfa::App::open(&dir.path().join("serfa.db"));
    app.validations = Slots::new(1, std::time::Duration::ZERO);
    app.analyses = Slots::new(1, std::time::Duration::ZERO);
    let (validations, analyses) = (app.validations.clone(), app.analyses.clone());
    let srv = serve(app).await;
    create(&srv, "q").await;
    let site = || publish(&srv, "site", page_tar(&[("index.html", b"<p>x")]));

    let turn = take_turn(&validations).await;
    let refused = srv.by_link("q", COMMENT).await;
    assert_eq!(refused.status(), 503);
    let error: Value = refused.json().await.unwrap();
    assert_eq!(error["error"]["code"], "server_busy", "{error}");
    assert_eq!(srv.post("q", COMMENT).await, 503);
    assert_eq!(srv.put_page("q", "<p>x".into()).await, 200);
    assert_eq!(site().await.status(), 200);
    turn.send(()).unwrap();

    let turn = take_turn(&analyses).await;
    assert_eq!(srv.put_page("q", "<p>x".into()).await, 503);
    assert_eq!(site().await.status(), 503);
    let (_, form) = srv.get_json("/forms/q").await;
    assert_eq!(form["answers"], json!([]), "a refused answer is not kept");
    turn.send(()).unwrap();
}

/// A link past its rate is refused before its answer is read: neither its
/// JSON nor its size counts. The token is not.
#[tokio::test]
async fn a_link_too_fast_is_refused_before_its_answer_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let (srv, _clock) = start_at(&dir.path().join("serfa.db"), "2026-12-26T10:00:00Z").await;
    create(&srv, "q").await;
    let oversized: &'static str = "x".repeat((1 << 20) + 1).leak();
    assert_eq!(srv.by_link("q", "not json").await.status(), 400);
    for n in 1..=30 {
        assert_eq!(srv.by_link("q", COMMENT).await.status(), 201, "answer {n}");
    }
    // An answer the client is still sending when it is refused: read to its
    // end, or the client would lose the refusal with the connection.
    let large: &'static str = "x".repeat(1 << 20).leak();
    for (body, times) in [("not json", 1), (large, 20), (oversized, 1)] {
        for _ in 0..times {
            let res = srv.by_link("q", body).await;
            assert_eq!(res.status(), 429, "{body:.10}");
            assert_eq!(res.headers()["retry-after"], "60");
            assert_eq!(res.headers().contains_key("connection"), body == oversized);
        }
    }
    assert_eq!(srv.post("q", "not json").await, 400);
    assert_eq!(srv.post("q", oversized).await, 413);
}

/// The link of a full form too: whatever it sends, it learns that the form is
/// full, not what is wrong with the answer.
#[tokio::test]
async fn a_full_link_is_refused_before_its_answer_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let srv = start(&db).await;
    create(&srv, "q").await;
    let oversized: &'static str = "x".repeat((1 << 20) + 1).leak();
    assert_eq!(srv.by_link("q", "not json").await.status(), 400);
    fill(&db, "q", 1000);
    for body in ["not json", "{}", oversized] {
        is_full(srv.by_link("q", body).await).await;
    }
    assert_eq!(srv.post("q", "not json").await, 400);
}
