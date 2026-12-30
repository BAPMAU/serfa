//! The HTTP client of the CLI: loopback only, the token in `Authorization:
//! Bearer`, and every failure turned into an exit code (`docs/cli.md`).

use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use percent_encoding::utf8_percent_encode;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::SERVICE;
use crate::error::Code;

pub struct Client {
    http: reqwest::Client,
    addr: String,
    /// The public address the server gave with its proof, if it has one.
    public: Option<String>,
    token: String,
}

impl Client {
    /// Refuses an address that is not loopback (the token never leaves the
    /// machine) and a token file that is missing, not serfa's, or that
    /// another account owns or can read; then checks that the server holds
    /// the token before sending it. A refusal names `addr_source`, where the
    /// address comes from: a forgotten `SERFA_ADDR` shows.
    pub async fn connect(
        addr: &str,
        addr_source: &str,
        token_file: &Path,
        numeric_addr: bool,
    ) -> Result<Self, Failure> {
        if let Err(why) = loopback_addr(addr) {
            return Err(Failure::usage(format!("{addr} ({addr_source}): {why}")));
        }
        let token = read_token(token_file)?;
        let mut client = Self {
            http: http_client(None)?,
            addr: addr.to_owned(),
            public: None,
            token,
        };
        let (proven, public) = client.verify().await?;
        client.public = public;
        // `localhost` names two addresses: every later connection goes to
        // the one that proved itself.
        if numeric_addr {
            client.addr = proven.to_string();
        } else if names_localhost(addr) {
            client.http = http_client(Some(("localhost", proven)))?;
        }
        Ok(client)
    }

    /// Whether the server on the address holds the token, asked before
    /// sending it (`GET /proof`, `token::proof`): a program of another
    /// account that listens on the port while serfa is stopped would
    /// otherwise receive it, and one on `[::1]` that relays the challenge to
    /// serfa on `127.0.0.1` gets a proof for serfa's address, not its own.
    /// Nothing the server says is shown unless it proved itself. Returns
    /// the address that proved itself, and serfa's public one if it has one.
    async fn verify(&self) -> Result<(std::net::SocketAddr, Option<String>), Failure> {
        let challenge = crate::token::random_hex().map_err(|e| {
            Failure::cli(Code::Internal, 1, format!("cannot draw a challenge: {e}"))
        })?;
        let mut res = self
            .http
            .get(format!("http://{}/proof?challenge={challenge}", self.addr))
            // serfa answers at once: a server that stalls proves nothing.
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| self.unproven(e))?;
        let (status, remote) = (res.status(), res.remote_addr());
        // Two proofs and an address: a server that sends more is not serfa.
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| self.unproven(e))? {
            body.extend_from_slice(&chunk);
            if body.len() > 1024 {
                break;
            }
        }
        #[derive(serde::Deserialize)]
        struct Proof {
            proof: String,
            public_url: Option<String>,
            public_proof: Option<String>,
        }
        let proof = serde_json::from_slice::<Proof>(&body).ok();
        if let (StatusCode::OK, Some(remote), Some(proof)) = (status, remote, proof) {
            let addr = remote.to_string();
            let expected = crate::token::proof(&self.token, &challenge, &addr);
            // Signed since contract v9: a serfa of 0.2.0 has to restart.
            let signed = proof.public_url.as_ref().is_none_or(|url| {
                let expected = crate::token::public_proof(&self.token, &challenge, &addr, url);
                proof
                    .public_proof
                    .is_some_and(|p| crate::token::matches(&expected, &p))
            });
            if signed && crate::token::matches(&expected, &proof.proof) {
                return Ok((remote, proof.public_url));
            }
        }
        let why = if status == StatusCode::SERVICE_UNAVAILABLE {
            "if it is serfa, it cannot serve its base, and its log says why".to_owned()
        } else {
            format!(
                "another account may listen on this port while serfa is stopped, \
                 or serfa runs there with another --data, or is older than this command ({SERVICE} restart serfa)"
            )
        };
        Err(Failure::unverified(format!(
            "the server on {} did not prove it holds your token (HTTP {}), so the token was not sent: {why}",
            self.addr,
            status.as_u16()
        )))
    }

    /// The proof failed on the way: nobody listening is a stopped serfa
    /// (6); a server that answered, then broke or stalled, proved nothing
    /// (7), and is not said to be stopped.
    fn unproven(&self, e: reqwest::Error) -> Failure {
        if e.is_connect() {
            return self.broken(e, None);
        }
        Failure::unverified(format!(
            "the server on {} broke the connection before proving it holds your token, so the token was not sent: {e}",
            self.addr
        ))
    }

    /// The body of a successful `GET`, as text.
    pub async fn get(&self, path: &str) -> Result<String, Failure> {
        let res = self.send(Method::GET, path).await?;
        if !res.status().is_success() {
            return Err(Failure::from_response(res).await);
        }
        res.text().await.map_err(|e| self.broken(e, None))
    }

    /// The body of a successful `POST`, as text. `lost` is what to say if
    /// the connection breaks once the request may have gone out.
    pub async fn post(&self, path: &str, body: Vec<u8>, lost: &str) -> Result<String, Failure> {
        self.write(Method::POST, path, "application/json", body, lost)
            .await
    }

    /// The body of a successful `POST` of a SQLite file, as text.
    pub async fn post_base(
        &self,
        path: &str,
        base: Vec<u8>,
        lost: &str,
    ) -> Result<String, Failure> {
        self.write(Method::POST, path, "application/vnd.sqlite3", base, lost)
            .await
    }

    /// The body of a successful `PUT` of an HTML page, as text.
    pub async fn put_page(&self, path: &str, html: Vec<u8>, lost: &str) -> Result<String, Failure> {
        self.write(Method::PUT, path, "text/html; charset=utf-8", html, lost)
            .await
    }

    pub(super) async fn write(
        &self,
        method: Method,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
        lost: &str,
    ) -> Result<String, Failure> {
        let res = self
            .http
            .request(method, format!("http://{}{path}", self.addr))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await
            .map_err(|e| self.broken(e, Some(lost)))?;
        if !res.status().is_success() {
            return Err(Failure::from_response(res).await);
        }
        res.text().await.map_err(|e| self.broken(e, Some(lost)))
    }

    /// What the links start with, as the server's own (`http::base`).
    fn base(&self) -> String {
        match &self.public {
            Some(public) => public.clone(),
            None => format!("http://{}", self.addr),
        }
    }

    /// `<base>/#key=<dashboard key>`, the address as given: the
    /// dashboard keeps its key per origin, and `127.0.0.1` and `localhost`
    /// are two. The fragment never reaches a server nor a `Referer`.
    pub fn dashboard_link(&self) -> String {
        let key = crate::token::dashboard_key(&self.token);
        format!("{}/#key={key}", self.base())
    }

    /// The open stream of `GET …/events?after=N`, once the server said yes.
    pub async fn events(&self, id: &str, after: usize) -> Result<Stream<'_>, Failure> {
        self.stream(&question_path(id, &format!("/events?after={after}")))
            .await
    }

    /// The body of a successful `GET`, read as it comes.
    pub async fn stream(&self, path: &str) -> Result<Stream<'_>, Failure> {
        let res = self.send(Method::GET, path).await?;
        if !res.status().is_success() {
            return Err(Failure::from_response(res).await);
        }
        Ok(Stream { res, client: self })
    }

    /// Whether the question hosts a page (`HEAD …/page`).
    pub async fn has_page(&self, id: &str) -> Result<bool, Failure> {
        let res = self.send(Method::HEAD, &question_path(id, "/page")).await?;
        match res.status() {
            s if s.is_success() => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            _ => Err(Failure::from_response(res).await),
        }
    }

    /// The page link, with the question key: the server's own function, so
    /// the same link as `PUT …/page`; the token is not in it.
    pub fn page_link(&self, id: &str) -> String {
        crate::http::page_link(&self.base(), &self.token, id)
    }

    async fn send(&self, method: Method, path: &str) -> Result<reqwest::Response, Failure> {
        self.http
            .request(method, format!("http://{}{path}", self.addr))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| self.broken(e, None))
    }

    /// The connection failed; `lost` says what may have happened anyway.
    fn broken(&self, e: reqwest::Error, lost: Option<&str>) -> Failure {
        let message = match lost {
            _ if e.is_connect() => format!(
                "serfa does not answer on {}: start it with {SERVICE} start serfa",
                self.addr
            ),
            Some(lost) => format!("the connection to serfa on {} broke: {lost}", self.addr),
            // reqwest's error names the URL, never the token.
            None => format!("the connection to serfa on {} broke: {e}", self.addr),
        };
        Failure::unreachable(message)
    }
}

/// The HTTP client of the commands; `pinned`, a host name and the address
/// every connection to it goes to.
fn http_client(pinned: Option<(&str, std::net::SocketAddr)>) -> Result<reqwest::Client, Failure> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("serfa-cli/", env!("CARGO_PKG_VERSION")))
        // HTTP_PROXY must not see the token, nor a redirect take it elsewhere.
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        // A request sent twice could store an answer twice.
        .retry(reqwest::retry::never());
    if let Some((host, addr)) = pinned {
        builder = builder.resolve(host, addr);
    }
    builder
        .build()
        .map_err(|e| Failure::cli(Code::Internal, 1, e.to_string()))
}

/// A response read as it comes.
pub struct Stream<'a> {
    res: reqwest::Response,
    client: &'a Client,
}

impl Stream<'_> {
    /// The next bytes; `None` once the server closed the stream.
    pub async fn next(&mut self) -> Result<Option<axum::body::Bytes>, Failure> {
        self.res
            .chunk()
            .await
            .map_err(|e| self.client.broken(e, None))
    }
}

/// `127.0.0.1`, `localhost` or `[::1]`, then at most a port: nothing that
/// could make the URL point elsewhere (`127.0.0.1:80@example.com`). The
/// rule of `serve` too (#110): serfa listens where its clients talk. The
/// refusal does not propose `localhost`: `dashboard` refuses it (#112). The
/// rule of the server's `Host` guard as well (#131).
pub(crate) fn loopback_addr(addr: &str) -> Result<(), &'static str> {
    let not_loopback =
        "not a loopback address: serfa and its token stay on this machine (127.0.0.1 or [::1])";
    let port = match addr.strip_prefix("[::1]") {
        Some(port) => port,
        None => ["127.0.0.1", "localhost"]
            .into_iter()
            .find_map(|host| addr.strip_prefix(host))
            .ok_or(not_loopback)?,
    };
    // 1 to 65535, written as is: it goes into the page links.
    let valid = |p: &str| {
        p.bytes().all(|b| b.is_ascii_digit())
            && !p.starts_with('0')
            && p.parse::<u16>().is_ok_and(|n| n > 0)
    };
    match port.strip_prefix(':') {
        _ if port.is_empty() => Ok(()),
        Some(p) if valid(p) => Ok(()),
        // Digits, but out of the rule: a port mistyped.
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            Err("the port must be 1 to 65535, without a leading zero")
        }
        // `localhost.example.com`, `127.0.0.1:80@x`: another host.
        _ => Err(not_loopback),
    }
}

/// Whether the host is `localhost`, which names two addresses: 127.0.0.1
/// and [::1].
pub(super) fn names_localhost(addr: &str) -> bool {
    addr == "localhost" || addr.starts_with("localhost:")
}

/// `/forms/{id}{rest}`, the id percent-encoded as the server expects.
pub fn question_path(id: &str, rest: &str) -> String {
    let id = utf8_percent_encode(id, crate::http::SEGMENT);
    format!("/forms/{id}{rest}")
}

/// A body the server sent on success, read as `T`.
pub fn parse_body<'a, T: serde::Deserialize<'a>>(body: &'a str) -> Result<T, Failure> {
    serde_json::from_str(body).map_err(|_| unexpected("a body that is not JSON"))
}

/// A body the server sent on success, checked to be JSON, as it came.
pub fn check_body(body: String) -> Result<String, Failure> {
    serde_json::from_str::<serde::de::IgnoredAny>(&body)
        .map_err(|_| unexpected("a body that is not JSON"))?;
    Ok(body)
}

/// The token, read through one descriptor: a symbolic link is refused
/// (`O_NOFOLLOW`), and owner and mode are checked on the file opened, so that
/// nothing can be swapped in between.
fn read_token(path: &Path) -> Result<String, Failure> {
    let refuse = |why: String| Err(Failure::cli(Code::Unauthorized, 7, why));
    let shown = path.display();
    let file = std::fs::OpenOptions::new()
        .read(true)
        // NONBLOCK: a FIFO in its place cannot hang the command.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match file {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return refuse(format!(
                "no token at {shown}: start serfa once to create it, or give the --data of the serfa that runs"
            ));
        }
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return refuse(format!("{shown} is a symbolic link: not following it"));
        }
        Err(e) => return refuse(format!("cannot read the token at {shown}: {e}")),
    };
    let meta = match file.metadata() {
        Ok(m) => m,
        Err(e) => return refuse(format!("cannot read the token at {shown}: {e}")),
    };
    if !meta.is_file() {
        return refuse(format!("{shown} is not a file"));
    }
    // SAFETY: getuid cannot fail and touches no memory.
    if meta.uid() != unsafe { libc::getuid() } {
        return refuse(format!("{shown} belongs to another account: not using it"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return refuse(format!(
            "{shown} is open to other accounts: chmod 600 it, or restart serfa, which closes it"
        ));
    }
    // 64 hex digits and a newline: past 1 KiB, whatever it holds, it is
    // not a token.
    let mut token = String::new();
    if let Err(e) = file.take(1025).read_to_string(&mut token) {
        return refuse(format!("cannot read the token at {shown}: {e}"));
    }
    let long = token.len() > 1024;
    let token = token.trim();
    if long || token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return refuse(format!("{shown} is not a serfa token (64 hex digits)"));
    }
    Ok(token.to_owned())
}

pub fn unexpected(what: &str) -> Failure {
    Failure::cli(
        Code::Internal,
        1,
        format!("unexpected answer from serfa: {what}"),
    )
}

/// The error body read without its details, which may be too deep to read.
#[derive(serde::Deserialize)]
struct Shallow {
    error: ShallowError,
}

#[derive(serde::Deserialize)]
struct ShallowError {
    code: String,
    #[serde(default)]
    message: String,
    request_id: Option<String>,
}

impl Shallow {
    fn value(self) -> Value {
        let e = self.error;
        json!({"error": {"code": e.code, "message": e.message, "request_id": e.request_id}})
    }
}

/// Why a command failed: its exit code, and the error body of
/// `docs/errors.md`, as the server sent it or as the CLI writes it for its
/// own failures (without `request_id`: no request names them).
#[derive(Debug)]
pub struct Failure {
    exit: u8,
    error: Value,
    json: bool,
}

impl Failure {
    /// A file or argument the command cannot use: `usage`, 2, without the
    /// pointer to `--help`, which would not help.
    pub fn argument(message: String) -> Self {
        Self::cli_only("usage", 2, message)
    }

    /// Stopped by the human (`Ctrl-C`, `SIGTERM`): 130.
    pub fn interrupted(message: &str) -> Self {
        Self::cli_only("interrupted", 130, message.into())
    }

    pub fn usage(message: impl Into<String>) -> Self {
        let message = format!("{} (see serfa --help)", message.into());
        Self::cli_only("usage", 2, message)
    }

    /// The server did not prove it holds the token, which was not sent:
    /// `server_unverified`, 7 (#17).
    pub fn unverified(message: String) -> Self {
        Self::cli_only("server_unverified", 7, message)
    }

    /// serfa does not answer, or stopped answering: `server_unreachable`, 6.
    pub fn unreachable(message: String) -> Self {
        Self::cli_only("server_unreachable", 6, message)
    }

    /// Content the CLI refuses before sending it: `request_invalid`, 4.
    pub fn invalid(message: String) -> Self {
        Self::cli(Code::RequestInvalid, 4, message)
    }

    /// The standard output failed: `internal`, 1.
    pub fn output(e: std::io::Error) -> Self {
        Self::cli(Code::Internal, 1, format!("cannot write the output: {e}"))
    }

    pub(super) fn cli(code: Code, exit: u8, message: String) -> Self {
        debug_assert_eq!(code.exit_code(), exit);
        Self::cli_only(code.as_str(), exit, message)
    }

    fn cli_only(code: &str, exit: u8, message: String) -> Self {
        Self {
            exit,
            error: json!({"error": {"code": code, "message": message}}),
            json: false,
        }
    }

    /// An error response: the exit code of its `code`, `1` for a code this
    /// binary does not know or a body that is not the contract's.
    async fn from_response(res: reqwest::Response) -> Self {
        let status = res.status();
        let bytes = res.bytes().await.unwrap_or_default();
        // Its code, message and request id, however deep the rest: a body
        // past serde_json's recursion limit is still the contract's.
        let body = serde_json::from_slice::<Value>(&bytes).ok().or_else(|| {
            serde_json::from_slice::<Shallow>(&bytes)
                .ok()
                .map(Shallow::value)
        });
        let Some(body) = body.filter(|b| b.pointer("/error/code").is_some_and(Value::is_string))
        else {
            // No body to read (a HEAD): the status says enough for a 401.
            if status == StatusCode::UNAUTHORIZED {
                return Failure::cli(Code::Unauthorized, 7, "serfa refused the token".into());
            }
            return unexpected(&format!("HTTP {status}"));
        };
        let code = body
            .pointer("/error/code")
            .and_then(Value::as_str)
            .and_then(Code::parse);
        let failure = Self {
            exit: code.map_or(1, Code::exit_code),
            error: body,
            json: false,
        };
        // After an update, the server that still runs has other routes.
        if code == Some(Code::RouteNotFound) {
            return failure.context(&format!(
                "the running serfa is another version than this command, restart it ({SERVICE} restart serfa)"
            ));
        }
        failure
    }

    /// The same error, its message preceded by `context`.
    pub fn context(mut self, context: &str) -> Self {
        let message = format!("{context}: {}", self.message());
        if let Some(slot) = self.error.pointer_mut("/error/message") {
            *slot = message.into();
        }
        self
    }

    /// Whether the error is written as JSON (`--json`).
    pub fn json(mut self, json: bool) -> Self {
        self.json = json;
        self
    }

    /// Its message, as the server or the CLI wrote it.
    pub fn message(&self) -> &str {
        self.error
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn exit(&self) -> u8 {
        self.exit
    }

    /// Writes the error on the standard error; its exit code.
    pub fn report(self) -> u8 {
        eprintln!("{}", self.rendered());
        self.exit
    }

    /// The error as `report` writes it.
    fn rendered(&self) -> String {
        if self.json {
            super::text::json_safe(&self.error.to_string())
        } else {
            // Each part shown on its own line, its newlines escaped: a
            // message cannot forge a `serfa: …` line.
            let e = self.error.get("error").unwrap_or(&Value::Null);
            let shown = |v: &Value| super::text::visible(v.as_str().unwrap_or_default(), false);
            let mut text = "serfa: ".to_owned();
            // A stopped serfa and a refusal to retry later both exit with 6.
            if self.exit == 6 {
                text.push_str(&format!("{}: ", shown(&e["code"])));
            }
            text.push_str(&shown(&e["message"]));
            // It names the cause in serfa's log: only an internal error has one.
            if let Some(id) = e["request_id"].as_str().filter(|_| e["code"] == "internal") {
                text.push_str(&format!(" (request {})", super::text::visible(id, false)));
            }
            for d in e["details"].as_array().into_iter().flatten() {
                text.push_str(&format!(
                    "\n  {}: {}",
                    shown(&d["path"]),
                    shown(&d["message"])
                ));
            }
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_port_is_named() {
        let port = loopback_addr("127.0.0.1:99999").unwrap_err();
        assert!(port.contains("port"), "{port}");
        let host = loopback_addr("192.0.2.1:80").unwrap_err();
        assert!(host.contains("loopback"), "{host}");
    }

    /// An error body nested past serde_json's limit keeps its code.
    #[test]
    fn a_deep_error_body_keeps_its_code() {
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        let body = format!(
            r#"{{"error":{{"code":"form_not_found","message":"m","request_id":"r","details":[{{"path":"","message":{deep}}}]}}}}"#
        );
        assert!(serde_json::from_str::<Value>(&body).is_err());
        let v = serde_json::from_str::<Shallow>(&body).unwrap().value();
        assert_eq!(v["error"]["code"], "form_not_found");
    }

    /// A newline in a server's message cannot forge a line of its own.
    #[test]
    fn an_error_keeps_to_its_lines() {
        let error = json!({"error": {"code": "request_invalid",
            "message": "bad\nserfa: forged", "request_id": "r",
            "details": [{"path": "/a\nb", "message": "x\r\ny"}]}});
        let f = Failure {
            exit: 4,
            error,
            json: false,
        };
        assert_eq!(
            f.rendered(),
            "serfa: bad\\u{a}serfa: forged\n  /a\\u{a}b: x\\u{d}\\u{a}y"
        );
    }

    #[test]
    fn only_a_loopback_host_and_a_port() {
        for ok in [
            "127.0.0.1:7777",
            "localhost:1",
            "localhost:65535",
            "[::1]:7777",
            "127.0.0.1",
            "localhost",
        ] {
            assert!(loopback_addr(ok).is_ok(), "{ok}");
        }
        for no in [
            "192.0.2.1:7777",
            "127.0.0.1:80@example.com",
            "127.0.0.1:7777/x",
            "localhost.example.com:80",
            "127.0.0.1:",
            "127.0.0.1:x",
            "127.0.0.1:0",
            "127.0.0.1:99999",
            "127.0.0.1:000047811",
            "127.0.0.1:+80",
            "[::1]x",
            "",
        ] {
            assert!(loopback_addr(no).is_err(), "{no}");
        }
    }
}
