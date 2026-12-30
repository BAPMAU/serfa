//! The `serfa` command line (`docs/cli.md`): `serfa serve` runs the server;
//! every other command is a client of the HTTP API of the serfa that runs,
//! with the token read beside its database.

mod admin;
mod client;
mod pages;
mod text;
mod watch;

use std::io::Write;
use std::path::PathBuf;

use crate::SERVICE;
use crate::public::{self, PublicUrl};
use client::Client;
pub use client::Failure;
pub(crate) use client::loopback_addr;

pub const USAGE: &str = "\
usage: serfa <command> [<argument>…] [<option>…]

The server:
  serve                               run the server until it is stopped
  public-url <https://… | off>        keep or forget the public address
  dump <file>                         copy the whole database to a file
  restore <file>                      replace the whole database with a copy

Forms:
  ask <id> --schema <file | ->        create a form (-: standard input)
  upload <id> <page.html>             set or replace the page of a form
  list [<prefix>]                     list the forms and their state
  show <id>                           show a form, its answers, its page link
  answer <id> <json | ->              send an answer, or --comment TEXT alone
  watch <id>                          print the answers as they arrive
  close <id>…                         close forms
  reopen <id>…                        reopen closed forms
  link <id> --follows <id,…>          record that a form follows others
  dashboard                           print the link of the dashboard

Pages without a form:
  publish <id> <page.html> [<path>…]  publish a page, with files and folders
  pages [<prefix>]                    list these pages
  unpublish <id>                      remove one

Options of one command:
  serve     --public-url https://HOST[:PORT]
  ask       --page <file>, --supersedes <id,…>, --follows <id,…>
  list      --pending: only the forms that wait for a valid answer
  answer    --comment TEXT
  watch     --after N, --cycle C, --interval-seconds S
  close     --superseded-by <id>, --comment TEXT

Common options:
  --addr ADDR   where serfa listens (default 127.0.0.1:7777); every command
                but serve also reads SERFA_ADDR. Not for public-url
  --data PATH   its database (default ~/.serfa/serfa.db), the token beside it
  --json        write JSON, errors included. Not for serve, nor dashboard

serfa help prints this text, serfa --version the version. --name=VALUE is the
same as --name VALUE. A command refuses an option it does not take.";

/// What the arguments ask for.
#[derive(Debug, PartialEq)]
pub enum Invocation {
    Serve {
        addr: String,
        data: PathBuf,
        public: Option<PublicUrl>,
    },
    /// No argument, `help`, `--help`, `--version`: text for the standard output.
    Print(String),
    Command(Command),
}

/// A client command and the options common to all of them.
#[derive(Debug, PartialEq)]
pub struct Command {
    pub name: Name,
    pub addr: String,
    /// Where `addr` comes from, as `list` and a refused address say it.
    pub addr_source: &'static str,
    pub data: PathBuf,
    pub json: bool,
}

#[derive(Debug, PartialEq)]
pub enum Name {
    /// The forms whose id starts with `prefix`.
    List {
        prefix: String,
        pending: bool,
    },
    Show(String),
    /// The value as JSON text, `-` for the standard input.
    Answer {
        id: String,
        value: Option<String>,
        comment: Option<String>,
    },
    /// The schema's file, `-` for the standard input; the page's file; the
    /// questions it replaces and follows.
    Ask {
        id: String,
        schema: String,
        page: Option<PathBuf>,
        supersedes: Vec<String>,
        follows: Vec<String>,
    },
    /// The page of a question that exists, its first one or the next.
    Upload {
        id: String,
        page: PathBuf,
    },
    /// Cancelled without `superseded_by`.
    Close {
        ids: Vec<String>,
        superseded_by: Option<String>,
        comment: Option<String>,
    },
    Reopen(Vec<String>),
    Link {
        id: String,
        follows: Vec<String>,
    },
    /// Skips the first `after` answers.
    Watch {
        id: String,
        after: usize,
        cycle: Option<watch::Cycle>,
    },
    Publish {
        id: String,
        page: PathBuf,
        resources: Vec<PathBuf>,
    },
    Pages(Option<String>),
    Unpublish(String),
    Dashboard,
    /// `None`: `off`.
    PublicUrl(Option<PublicUrl>),
    Dump(PathBuf),
    Restore(PathBuf),
}

/// The options that go with one command only, and take a value: `--pending`,
/// of `list`, takes none.
const COMMAND_OPTIONS: [&str; 10] = [
    "comment",
    "schema",
    "page",
    "after",
    "cycle",
    "interval-seconds",
    "supersedes",
    "follows",
    "superseded-by",
    "public-url",
];

/// What `command` did not read of its arguments, which refuses it: a word,
/// or an option of another command.
fn leftover(
    mut words: impl Iterator<Item = String>,
    own: &std::collections::BTreeMap<&str, String>,
    command: &str,
) -> Option<String> {
    let word = words.next().map(|w| format!("unexpected argument {w}"));
    let option = || own.keys().next();
    word.or_else(|| option().map(|o| format!("--{o} does not go with {command}")))
}

/// The form id of `command`, which goes into the path of a request: empty,
/// `.` or `..` would make it another path. Any other id goes to the server,
/// since a restored base keeps ids that `ask` refuses now.
fn form_id(word: Option<String>, command: &str) -> Result<String, String> {
    match word {
        None => Err(format!("{command} needs a form id")),
        Some(id) if matches!(id.as_str(), "" | "." | "..") => {
            Err(format!("{command} needs a form id, not \"{id}\""))
        }
        Some(id) => Ok(id),
    }
}

/// `a,b`: question ids, which never hold a comma.
fn id_list(list: Option<String>) -> Vec<String> {
    list.map(|l| l.split(',').map(str::to_owned).collect())
        .unwrap_or_default()
}

const DEFAULT_ADDR: &str = "127.0.0.1:7777";

/// What `addr` names, as the system resolves it (`/etc/hosts`, DNS).
pub async fn resolve(addr: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
    Ok(tokio::net::lookup_host(addr).await?.collect())
}

/// The addresses `serve` listens on, `addr` resolved once by `resolve`:
/// refused if one of them is not loopback, since `localhost` is whatever
/// `/etc/hosts` says (#110).
pub async fn listen_addrs(
    addr: &str,
    resolve: impl AsyncFnOnce(&str) -> std::io::Result<Vec<std::net::SocketAddr>>,
) -> Result<Vec<std::net::SocketAddr>, String> {
    let addrs = resolve(addr).await.map_err(|e| e.to_string())?;
    match addrs.iter().find(|a| !a.ip().is_loopback()) {
        Some(other) => Err(format!(
            "it names {other}, not a loopback address: write 127.0.0.1 or [::1]"
        )),
        None => Ok(addrs),
    }
}

/// Whether the option `name` takes a value.
fn valued(name: &str) -> bool {
    matches!(name, "addr" | "data") || COMMAND_OPTIONS.contains(&name)
}

/// An option in its two parts: `--name`, or `--name=value`. The dashes are
/// left out.
fn option(arg: &str) -> (&str, Option<&str>) {
    let name = arg.trim_start_matches('-');
    match name.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (name, None),
    }
}

/// Whether `--json` is among the options, known before any error so that
/// every error follows it: neither the value of an option
/// (`--comment --json`) nor what follows `--` counts.
fn wants_json(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            return false;
        }
        match option(arg) {
            _ if !arg.starts_with('-') => {}
            ("json", _) => return true,
            (name, None) if valued(name) => {
                args.next();
            }
            _ => {}
        }
    }
    false
}

/// The arguments as text: one that is not UTF-8 is refused (4), it
/// cannot be a JSON value, an id or an option.
pub fn args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Vec<String>, Failure> {
    let args: Vec<std::ffi::OsString> = args.into_iter().collect();
    let json = args.iter().any(|a| a == "--json");
    args.into_iter()
        .map(|a| {
            a.into_string()
                .map_err(|_| Failure::invalid("an argument is not UTF-8 text".into()).json(json))
        })
        .collect()
}

/// Reads the arguments (without the program name). Options are `--long`,
/// before or after the command; `-addr` style still works. `env_addr` is
/// `SERFA_ADDR`.
pub fn parse(
    args: impl IntoIterator<Item = String>,
    env_addr: Option<String>,
    home: PathBuf,
) -> Result<Invocation, Failure> {
    let args: Vec<String> = args.into_iter().collect();
    if args.is_empty() {
        return Ok(Invocation::Print(USAGE.into()));
    }
    let json = wants_json(&args);
    let mut words = Vec::new();
    let (mut addr, mut data, mut options_end) = (None, None, false);
    let mut own = std::collections::BTreeMap::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // `-` is the standard input, `-1` a negative answer.
        let positional = options_end
            || arg.strip_prefix('-').is_none_or(|rest| {
                rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit())
            });
        if positional {
            words.push(arg);
            continue;
        }
        // `--` ends the options: `serfa show -- -x`.
        if arg == "--" {
            options_end = true;
            continue;
        }
        let (name, given) = option(&arg);
        if given.is_some() && !valued(name) {
            let why = match name {
                "help" | "h" | "version" | "json" | "pending" => format!("--{name} takes no value"),
                _ => format!("unknown option --{name}"),
            };
            return Err(Failure::usage(why).json(json));
        }
        let mut value = || {
            given
                .map(str::to_owned)
                .or_else(|| args.next())
                .ok_or_else(|| Failure::usage(format!("{arg} needs a value")).json(json))
        };
        match name {
            "help" | "h" => return Ok(Invocation::Print(USAGE.into())),
            "version" => return Ok(Invocation::Print(crate::VERSION.into())),
            "addr" => addr = Some(value()?),
            "data" => data = Some(PathBuf::from(value()?)),
            "json" => {}
            "pending" => {
                own.insert("pending", String::new());
            }
            name => match COMMAND_OPTIONS.into_iter().find(|o| *o == name) {
                Some(option) => {
                    own.insert(option, value()?);
                }
                None => return Err(Failure::usage(format!("unknown option {arg}")).json(json)),
            },
        }
    }
    // Without HOME (launchd, a cron job) the default would be a path
    // relative to wherever serfa runs. Read once the command is known: a
    // wrong command says so first.
    let data = move || match data {
        Some(data) => Ok(data),
        None if home.is_absolute() => Ok(home.join(".serfa").join("serfa.db")),
        None => Err(Failure::usage("HOME is not set to a folder: give --data PATH").json(json)),
    };
    let mut words = words.into_iter();
    let command = words.next();
    let usage = |what: String| Err(Failure::usage(what).json(json));
    let id_of =
        |word, command| form_id(word, command).map_err(|what| Failure::usage(what).json(json));
    let name = match command.as_deref() {
        // Options alone ran the server up to 0.2.1. An error, not the help:
        // a service written that way must not end as a success.
        None => return usage("no command given: serfa serve runs the server".into()),
        Some("help") => return Ok(Invocation::Print(USAGE.into())),
        Some("serve") => {
            if json {
                return usage("serve does not take --json".into());
            }
            let addr = addr.unwrap_or_else(|| DEFAULT_ADDR.into());
            // The `Host` guard does not keep the network out (#110).
            if let Err(why) = client::loopback_addr(&addr) {
                return Err(Failure::argument(format!("cannot listen on {addr}: {why}")));
            }
            let public = own.remove("public-url").map(|url| PublicUrl::parse(&url));
            let public = public
                .transpose()
                .map_err(|why| Failure::argument(format!("--public-url: {why}")))?;
            return match leftover(words, &own, "serve") {
                Some(why) => usage(why),
                None => Ok(Invocation::Serve {
                    addr,
                    data: data()?,
                    public,
                }),
            };
        }
        Some("list") => Name::List {
            prefix: words.next().unwrap_or_default(),
            pending: own.remove("pending").is_some(),
        },
        Some("show") => Name::Show(id_of(words.next(), "show")?),
        Some("answer") => {
            let id = id_of(words.next(), "answer")?;
            let (value, comment) = (words.next(), own.remove("comment"));
            if value.is_none() && comment.is_none() {
                return usage(
                    "answer needs a JSON value: serfa answer <id> <json>, or serfa answer <id> - \
                     to read it from the standard input; or --comment TEXT alone"
                        .into(),
                );
            }
            Name::Answer { id, value, comment }
        }
        Some("publish") => {
            let (Some(id), Some(page)) = (words.next(), words.next()) else {
                return usage("publish needs a page id and an HTML file".into());
            };
            Name::Publish {
                id,
                page: page.into(),
                resources: words.by_ref().map(PathBuf::from).collect(),
            }
        }
        Some("pages") => Name::Pages(words.next()),
        Some("unpublish") => match words.next() {
            Some(id) => Name::Unpublish(id),
            None => return usage("unpublish needs a page id".into()),
        },
        Some("dashboard") if json => {
            return usage("dashboard does not take --json".into());
        }
        Some("dashboard") => Name::Dashboard,
        Some("public-url") => match words.next().as_deref() {
            None => return usage("public-url needs https://HOST[:PORT], or off".into()),
            Some("off") => Name::PublicUrl(None),
            Some(url) => {
                Name::PublicUrl(Some(PublicUrl::parse(url).map_err(|why| {
                    Failure::argument(format!("public-url: {why}")).json(json)
                })?))
            }
        },
        Some(command @ ("dump" | "restore")) => match words.next() {
            Some(file) if command == "dump" => Name::Dump(file.into()),
            Some(file) => Name::Restore(file.into()),
            None => return usage(format!("{command} needs a file")),
        },
        Some("watch") => {
            let id = id_of(words.next(), "watch")?;
            let after = match own.remove("after").map(|n| n.parse()) {
                None => 0,
                Some(Ok(n)) => n,
                Some(Err(_)) => return usage("--after needs a whole number".into()),
            };
            let cycle = match own.remove("cycle") {
                None if own.contains_key("interval-seconds") => {
                    return usage("--interval-seconds requires --cycle".into());
                }
                None => None,
                Some(_) if !json => return usage("--cycle requires --json".into()),
                Some(n) => Some(
                    watch::Cycle::parse(&n, own.remove("interval-seconds").as_deref())
                        .map_err(|message| Failure::usage(message).json(json))?,
                ),
            };
            Name::Watch { id, after, cycle }
        }
        Some("ask") => {
            let Some(id) = words.next() else {
                return usage("ask needs a form id".into());
            };
            let Some(schema) = own.remove("schema") else {
                return usage("ask needs --schema <file | ->".into());
            };
            let page = own.remove("page").map(PathBuf::from);
            let supersedes = id_list(own.remove("supersedes"));
            let follows = id_list(own.remove("follows"));
            Name::Ask {
                id,
                schema,
                page,
                supersedes,
                follows,
            }
        }
        Some("upload") => {
            let (Some(id), Some(page)) = (words.next(), words.next()) else {
                return usage("upload needs a form id and an HTML file".into());
            };
            Name::Upload {
                id: id_of(Some(id), "upload")?,
                page: page.into(),
            }
        }
        Some("close") => {
            let ids: Vec<String> = words.by_ref().collect();
            if ids.is_empty() {
                return usage("close needs a form id".into());
            }
            Name::Close {
                ids,
                superseded_by: own.remove("superseded-by"),
                comment: own.remove("comment"),
            }
        }
        Some("reopen") => {
            let ids: Vec<String> = words.by_ref().collect();
            if ids.is_empty() {
                return usage("reopen needs a form id".into());
            }
            Name::Reopen(ids)
        }
        Some("link") => {
            let id = id_of(words.next(), "link")?;
            let Some(follows) = own.remove("follows") else {
                return usage("link needs --follows <id,…>".into());
            };
            Name::Link {
                id,
                follows: id_list(Some(follows)),
            }
        }
        Some(other) => return usage(format!("unknown command {other}")),
    };
    if let Some(why) = leftover(words, &own, &command.unwrap_or_default()) {
        return usage(why);
    }
    // It contacts no server.
    if addr.is_some() && matches!(name, Name::PublicUrl(_)) {
        return usage("--addr does not go with public-url".into());
    }
    let (addr, addr_source) = match (addr, env_addr.filter(|a| !a.is_empty())) {
        (Some(addr), _) => (addr, "from --addr"),
        (None, Some(addr)) => (addr, "from SERFA_ADDR"),
        (None, None) => (DEFAULT_ADDR.into(), "the default address"),
    };
    Ok(Invocation::Command(Command {
        name,
        addr,
        addr_source,
        data: data()?,
        json,
    }))
}

impl Command {
    /// Runs the command; the exit code of `docs/cli.md`.
    pub async fn run(self) -> u8 {
        let json = self.json;
        match self.execute().await {
            Ok(()) => 0,
            Err(f) => f.json(json).report(),
        }
    }

    /// The serfa the command talks to, and why that one: never the token.
    fn target(&self) -> String {
        format!("serfa on {} ({})", self.addr, self.addr_source)
    }

    async fn execute(self) -> Result<(), Failure> {
        // Serfa reads it when it starts: it need not run now.
        if let Name::PublicUrl(url) = &self.name {
            return keep_public_url(&self.data, url.as_ref(), self.json);
        }
        // `localhost` names 127.0.0.1 and [::1]: the CLI keeps to the one
        // that proved itself, but the browser resolves it again on each
        // connection, and may reach a squatter on the other.
        if matches!(self.name, Name::Dashboard) && client::names_localhost(&self.addr) {
            return Err(Failure::argument(format!(
                "{} ({}): write 127.0.0.1, not localhost: localhost names two addresses, \
                 and the one that did not prove itself may belong to another account",
                self.addr, self.addr_source
            )));
        }
        let numeric = matches!(
            self.name,
            Name::Publish { .. } | Name::Pages(_) | Name::Unpublish(_)
        );
        let token = self.data.with_file_name("token");
        let client = Client::connect(&self.addr, self.addr_source, &token, numeric).await?;
        let tz = jiff::tz::TimeZone::system();
        match self.name {
            Name::Publish {
                id,
                page,
                resources,
            } => pages::publish(&client, &id, &page, &resources, self.json).await,
            Name::Pages(prefix) => pages::list(&client, prefix.as_deref(), self.json).await,
            Name::Unpublish(id) => pages::unpublish(&client, &id, self.json).await,
            Name::List {
                ref prefix,
                pending,
            } => {
                let body = client.get("/forms").await?;
                let keep = |q: &text::Question| {
                    q.id().starts_with(prefix.as_str()) && (!pending || q.state() == text::PENDING)
                };
                if self.json {
                    let mut listed = Vec::new();
                    for form in client::parse_body::<Vec<&serde_json::value::RawValue>>(&body)? {
                        let question: text::Question = client::parse_body(form.get())?;
                        if keep(&question) {
                            let state = question.state().into();
                            listed.push(with_field(form.get(), "state", &state));
                        }
                    }
                    return out(&text::json_safe(&format!("[{}]", listed.join(","))));
                }
                let mut forms: Vec<text::Question> = client::parse_body(&body)?;
                forms.retain(keep);
                out(&text::list(&forms, &tz))?;
                writeln!(std::io::stderr().lock(), "{}", self.target()).map_err(Failure::output)
            }
            Name::Show(id) => {
                let body = client.get(&client::question_path(&id, "")).await?;
                let page = client.has_page(&id).await?.then(|| client.page_link(&id));
                if self.json {
                    let form = client::check_body(body)?;
                    let form = with_field(&form, "page_url", &page.into());
                    return out(&text::json_safe(&form));
                }
                out(&text::show(
                    &client::parse_body::<text::Question>(&body)?,
                    page,
                    &tz,
                ))
            }
            Name::Answer { id, value, comment } => {
                let body = answer_body(value, comment)?;
                let lost = format!("the answer may have been stored: check with serfa show {id}");
                let path = client::question_path(&id, "/answers");
                let stored = client
                    .post(&path, body, &text::visible(&lost, false))
                    .await?;
                if self.json {
                    return out(&text::json_safe(&client::check_body(stored)?));
                }
                let stored = client::parse_body::<text::Answer>(&stored)?;
                out(&text::stored(&stored, &tz))?;
                if !stored.valid() {
                    eprintln!("{}", text::flagged(&stored));
                }
                Ok(())
            }
            Name::Close {
                ids,
                superseded_by,
                comment,
            } => {
                let body = match superseded_by {
                    Some(by) => serde_json::json!({
                        "ids": ids, "reason": "superseded", "superseded_by": by,
                        "comment": comment.unwrap_or_default(),
                    }),
                    None => serde_json::json!({
                        "ids": ids, "reason": "cancelled", "comment": comment.unwrap_or_default(),
                    }),
                };
                let lost = "the forms may have been closed: check with serfa show";
                let closed = client
                    .post("/closures", body.to_string().into_bytes(), lost)
                    .await?;
                if self.json {
                    return out(&text::json_safe(&client::check_body(closed)?));
                }
                out(&text::closures(&client::parse_body::<Vec<text::ClosedId>>(
                    &closed,
                )?))
            }
            Name::Reopen(ids) => {
                let body = serde_json::json!({ "ids": ids }).to_string();
                let lost = "the forms may have been reopened: check with serfa show";
                let reopened = client.post("/reopenings", body.into_bytes(), lost).await?;
                if self.json {
                    return out(&text::json_safe(&client::check_body(reopened)?));
                }
                out(&text::reopenings(&client::parse_body::<
                    Vec<text::ReopenedId>,
                >(&reopened)?))
            }
            Name::Link { id, follows } => {
                let body = serde_json::json!({ "follows": follows }).to_string();
                let lost = format!("the link may have been recorded: check with serfa show {id}");
                let path = client::question_path(&id, "/links");
                let linked = client
                    .post(&path, body.into_bytes(), &text::visible(&lost, false))
                    .await?;
                if self.json {
                    return out(&text::json_safe(&client::check_body(linked)?));
                }
                let page = client.has_page(&id).await?.then(|| client.page_link(&id));
                out(&text::show(
                    &client::parse_body::<text::Question>(&linked)?,
                    page,
                    &tz,
                ))
            }
            Name::Watch { id, after, cycle } => {
                watch::run(&client, &id, after, self.json, cycle).await
            }
            // Printed, never passed to `open`: `ps` shows arguments to every account.
            Name::Dashboard => out(&client.dashboard_link()),
            // Done above, without a server.
            Name::PublicUrl(_) => Ok(()),
            Name::Dump(file) => {
                let counts = admin::dump(&client, &file).await?;
                let file = std::path::absolute(&file).unwrap_or(file);
                if self.json {
                    let json = serde_json::json!({
                        "forms": counts.questions, "answers": counts.answers,
                        "pages": counts.pages, "file": file.to_string_lossy(),
                    });
                    return out(&text::json_safe(&json.to_string()));
                }
                out(&text::visible(
                    &format!(
                        "dumped {} forms, {} answers, {} form pages to {}",
                        counts.questions,
                        counts.answers,
                        counts.pages,
                        file.display()
                    ),
                    false,
                ))
            }
            Name::Restore(file) => {
                let base = read_base(&file, crate::http::MAX_RESTORE_BODY)?;
                let lost = "the base may have been restored: check with serfa list";
                let restored = client.post_base("/admin/restore", base, lost).await?;
                if self.json {
                    return out(&text::json_safe(&client::check_body(restored)?));
                }
                let r: admin::Restored = client::parse_body(&restored)?;
                out(&text::visible(
                    &format!(
                        "restored {} forms, {} answers, {} form pages; the previous base is in {}",
                        r.questions, r.answers, r.pages, r.backup
                    ),
                    false,
                ))
            }
            Name::Ask {
                id,
                schema,
                page,
                supersedes,
                follows,
            } => {
                let schema = match schema.as_str() {
                    "-" => stdin("the schema", crate::http::MAX_QUESTION_BODY)?,
                    file => read(
                        std::path::Path::new(file),
                        "the schema",
                        crate::http::MAX_QUESTION_BODY,
                    )?,
                };
                let html = page.as_deref().map(read_page).transpose()?;
                let body = question_body(&id, &schema, &supersedes, &follows)?;
                let lost = format!("the form may have been created: check with serfa show {id}");
                let created = client
                    .post("/forms", body, &text::visible(&lost, false))
                    .await?;
                let created = client::check_body(created)?;
                if !self.json {
                    out(&format!("created {}", text::visible(&id, false)))?;
                }
                let url = match html {
                    None => None,
                    Some(html) => {
                        let context = format!(
                            "{id} is created, but not its page; send it with serfa upload {id} <page.html>"
                        );
                        match put_page(&client, &id, html).await {
                            Ok(url) => Some(url),
                            Err(f) => {
                                if self.json {
                                    out(&text::json_safe(&created))?;
                                }
                                return Err(f.context(&text::visible(&context, false)));
                            }
                        }
                    }
                };
                if self.json {
                    // The page link rides along, as in GET /forms.
                    let question = match url {
                        Some(url) => with_field(&created, "page_url", &url.into()),
                        None => created,
                    };
                    return out(&text::json_safe(&question));
                }
                match url {
                    Some(url) => out(&format!("page: {}", text::visible(&url, false))),
                    None => Ok(()),
                }
            }
            Name::Upload { id, page } => {
                let url = put_page(&client, &id, read_page(&page)?).await?;
                if self.json {
                    let json = serde_json::json!({ "url": url });
                    return out(&text::json_safe(&json.to_string()));
                }
                out(&text::visible(&url, false))
            }
        }
    }
}

/// `form`, the JSON text of a form as the server sent it, with one field
/// more. Added to the text, whatever the depth of its schema and answers.
fn with_field(form: &str, name: &str, value: &serde_json::Value) -> String {
    let fields = form.trim_end();
    let fields = fields.strip_suffix('}').unwrap_or(fields);
    format!("{fields},\"{name}\":{value}}}")
}

/// `serfa public-url`: what the next start of serfa reads.
fn keep_public_url(
    data: &std::path::Path,
    url: Option<&PublicUrl>,
    json: bool,
) -> Result<(), Failure> {
    public::keep(data, url).map_err(|e| {
        let file = public::file(data);
        Failure::argument(format!("cannot write {}: {e}", file.display()))
    })?;
    let url = url.map(PublicUrl::origin);
    if json {
        return out(&serde_json::json!({ "public_url": url }).to_string());
    }
    out(&format!(
        "public address: {}, once serfa restarts ({SERVICE} restart serfa)",
        url.unwrap_or("none")
    ))
}

/// Puts `html` as the page of the question; its link.
async fn put_page(client: &Client, id: &str, html: String) -> Result<String, Failure> {
    #[derive(serde::Deserialize)]
    struct Put {
        url: String,
    }
    let path = client::question_path(id, "/page");
    let lost = format!("the page may have been uploaded: check with serfa show {id}");
    let put = client.put_page(&path, html.into_bytes(), &lost).await?;
    Ok(client::parse_body::<Put>(&put)?.url)
}

/// `{"answer": <value>, "comment": "…"}`. The value goes as it was written,
/// bytes included: it is only checked to be JSON, so that it cannot add a
/// field to the body. The server judges it against the schema.
fn answer_body(value: Option<String>, comment: Option<String>) -> Result<Vec<u8>, Failure> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        answer: Option<&'a serde_json::value::RawValue>,
        #[serde(skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    }
    let value = match value.as_deref() {
        Some("-") => Some(stdin("the answer", crate::http::MAX_ANSWER_BODY)?),
        other => other.map(String::from),
    };
    let answer = match &value {
        Some(text) => Some(
            // JSON's own blanks around it are fine; any other byte is not.
            serde_json::from_str::<&serde_json::value::RawValue>(text)
                .map_err(|e| Failure::invalid(format!("the answer is not JSON: {e}")))?,
        ),
        None => None,
    };
    #[allow(
        clippy::expect_used,
        reason = "strings and JSON already parsed always serialize"
    )]
    let body = serde_json::to_vec(&Body { answer, comment }).expect("a body serializes");
    Ok(body)
}

/// `{"id": "…", "schema": <schema>}`, the schema checked to be JSON only:
/// the server judges it; `supersedes` and `follows` when not empty.
fn question_body(
    id: &str,
    schema: &str,
    supersedes: &[String],
    follows: &[String],
) -> Result<Vec<u8>, Failure> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        id: &'a str,
        schema: &'a serde_json::value::RawValue,
        #[serde(skip_serializing_if = "<[String]>::is_empty")]
        supersedes: &'a [String],
        #[serde(skip_serializing_if = "<[String]>::is_empty")]
        follows: &'a [String],
    }
    // JSON's own blanks around it are fine; any other byte is not.
    let schema = serde_json::from_str(schema)
        .map_err(|e| Failure::invalid(format!("the schema is not JSON: {e}")))?;
    #[allow(
        clippy::expect_used,
        reason = "strings and JSON already parsed always serialize"
    )]
    let body = serde_json::to_vec(&Body {
        id,
        schema,
        supersedes,
        follows,
    })
    .expect("a body serializes");
    // The server's limit is on the whole body, the id around the schema
    // included: a schema just under it would still be refused.
    let max = crate::http::MAX_QUESTION_BODY;
    if body.len() > max {
        return Err(Failure::invalid(format!(
            "the form, schema and id together, is larger than the {max} bytes serfa takes"
        )));
    }
    Ok(body)
}

/// The standard input, `max` bytes at most, what the server takes: `<
/// /dev/zero` must not fill the memory, nor a text too large be sent only
/// to be refused. `what` it holds names it in the error.
fn stdin(what: &str, max: usize) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(std::io::stdin(), (max as u64).saturating_add(1)),
        &mut bytes,
    )
    .map_err(|e| Failure::invalid(format!("cannot read {what} on the standard input: {e}")))?;
    if bytes.len() > max {
        return Err(Failure::invalid(format!(
            "{what} on the standard input is larger than {max} bytes"
        )));
    }
    String::from_utf8(bytes).map_err(|_| Failure::invalid(format!("{what} is not UTF-8 text")))
}

/// A file named in the arguments, `max` bytes at most: something else than
/// a file, or a file that cannot be read, is a usage error (2); past `max`,
/// or not UTF-8, it is refused (4), as the server would.
fn read(path: &std::path::Path, what: &str, max: usize) -> Result<String, Failure> {
    let shown = path.display();
    let cannot = |e: std::io::Error| Failure::argument(format!("cannot read {shown}: {e}"));
    let file = std::fs::File::open(path).map_err(cannot)?;
    if !file.metadata().map_err(cannot)?.is_file() {
        return Err(Failure::argument(format!("{shown} is not a file")));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, (max as u64).saturating_add(1)),
        &mut bytes,
    )
    .map_err(cannot)?;
    if bytes.len() > max {
        return Err(Failure::invalid(format!(
            "{shown} is larger than {max} bytes"
        )));
    }
    String::from_utf8(bytes).map_err(|_| Failure::invalid(format!("{what} is not UTF-8 text")))
}

/// The copy for `restore`: a file, `max` bytes at most, what the server
/// takes, checked before a byte is read (`/dev/zero` never ends).
fn read_base(path: &std::path::Path, max: usize) -> Result<Vec<u8>, Failure> {
    let shown = path.display();
    let cannot = |e: std::io::Error| Failure::argument(format!("cannot read {shown}: {e}"));
    let file = std::fs::File::open(path).map_err(cannot)?;
    let meta = file.metadata().map_err(cannot)?;
    if !meta.is_file() {
        return Err(Failure::argument(format!("{shown} is not a file")));
    }
    if meta.len() > max as u64 {
        return Err(Failure::invalid(format!(
            "{shown} is larger than {max} bytes"
        )));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, (max as u64).saturating_add(1)),
        &mut bytes,
    )
    .map_err(cannot)?;
    Ok(bytes)
}

/// The page of `ask` and `upload`, checked as the server would before
/// anything is sent: for `ask`, a page refused afterwards would leave the
/// question without it. One whose script still calls the addresses of before
/// contract v7, as the migration finds them, gets a warning only.
fn read_page(path: &std::path::Path) -> Result<String, Failure> {
    let html = read(path, "the page", serfa_core::MAX_PAGE_BYTES)?;
    if html.is_empty() {
        return Err(Failure::invalid(format!("{} is empty", path.display())));
    }
    if crate::http::shows_nothing(&html) {
        let message = format!("{}: {}", path.display(), crate::http::BLANK_PAGE);
        return Err(Failure::invalid(message));
    }
    if crate::sqlite::with_new_addresses(&html) != html {
        let warning = format!(
            "warning: {}: its script calls /questions/…, which is /forms/… since contract v7: correct it and send the page again",
            path.display()
        );
        writeln!(
            std::io::stderr().lock(),
            "{}",
            text::visible(&warning, false)
        )
        .map_err(Failure::output)?;
    }
    Ok(html)
}

/// Prints the text of [`Invocation::Print`]; the exit code.
pub fn print(text: &str) -> u8 {
    out(text).map_or_else(Failure::report, |()| 0)
}

/// Writes to the standard output, newline added. A closed pipe
/// (`serfa list | head -n 1`) is not an error: whoever reads has had enough.
fn out(text: &str) -> Result<(), Failure> {
    let mut stdout = std::io::stdout().lock();
    match writeln!(stdout, "{text}").and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => Err(Failure::output(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without HOME, the default base would be a relative path: refused.
    #[test]
    fn without_home_the_data_is_asked_for() {
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let parse = |w: &[&str]| super::parse(words(w), None, PathBuf::new());
        assert!(matches!(parse(&["serve"]).map_err(|f| f.exit()), Err(2)));
        assert!(matches!(parse(&["list"]).map_err(|f| f.exit()), Err(2)));
        assert!(parse(&["serve", "--data", "/tmp/s.db"]).is_ok());
        // A wrong command is told first.
        let bogus = parse(&["bogus"]).err().map(|f| f.message().to_owned());
        assert!(bogus.is_some_and(|m| m.contains("unknown command")));
    }

    fn parse(args: &str, env_addr: Option<&str>) -> Result<Invocation, u8> {
        let args = args.split_whitespace().map(String::from);
        super::parse(args, env_addr.map(String::from), "/home/me".into()).map_err(|f| f.exit())
    }

    fn command(name: Name, addr: &str, data: &str, json: bool) -> Invocation {
        let addr_source = match addr {
            DEFAULT_ADDR => "the default address",
            _ => "from --addr",
        };
        Invocation::Command(Command {
            name,
            addr: addr.into(),
            addr_source,
            data: data.into(),
            json,
        })
    }

    /// Options without a command ran the server too: refused, not answered
    /// with the help, so that a service written that way fails.
    #[test]
    fn serfa_alone_prints_the_help() {
        let help = || Ok(Invocation::Print(USAGE.into()));
        for args in ["", "help", "help show", "--help", "-h", "show --help"] {
            assert_eq!(parse(args, Some("127.0.0.1:1")), help(), "{args}");
        }
        for args in ["--addr 127.0.0.1:8", "-data /x.db", "--json", "--"] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn serve_runs_the_server() {
        let serve = |addr: &str, data: &str| {
            Ok(Invocation::Serve {
                addr: addr.into(),
                data: data.into(),
                public: None,
            })
        };
        let default = serve("127.0.0.1:7777", "/home/me/.serfa/serfa.db");
        assert_eq!(parse("serve", None), default);
        // SERFA_ADDR is for the client commands: the plists set no address.
        assert_eq!(parse("serve", Some("127.0.0.1:1")), default);
        assert_eq!(
            parse("-addr 127.0.0.1:8 -data /x.db serve", None),
            serve("127.0.0.1:8", "/x.db")
        );
        assert_eq!(
            parse("serve --addr [::1]:8", None),
            serve("[::1]:8", "/home/me/.serfa/serfa.db")
        );
        assert_eq!(parse("serve extra", None), Err(2));
    }

    /// The server listens where the CLI talks (#110): loopback only, by
    /// the same rule; `:8`, all interfaces for the Go POC, is refused too.
    #[test]
    fn serve_takes_a_loopback_address_only() {
        for ok in ["127.0.0.1:8", "[::1]:8", "localhost:8"] {
            let serve = parse(&format!("serve --addr {ok}"), None);
            assert!(matches!(serve, Ok(Invocation::Serve { .. })), "{ok}");
        }
        for no in ["0.0.0.0:8", "[::]:8", "192.0.2.1:8", ":8", "127.0.0.2:8"] {
            assert_eq!(parse(&format!("serve --addr {no}"), None), Err(2), "{no}");
        }
    }

    /// What `serve` resolves is checked again: past the parser, an address
    /// off loopback is still refused (#110).
    #[tokio::test]
    async fn serve_listens_on_loopback_addresses_only() {
        for ok in ["127.0.0.1:8", "[::1]:8", "localhost:8"] {
            let addrs = listen_addrs(ok, resolve).await.unwrap();
            assert!(
                !addrs.is_empty() && addrs.iter().all(|a| a.port() == 8),
                "{ok}"
            );
        }
        for no in ["0.0.0.0:8", "[::]:8", "192.0.2.1:8"] {
            let why = listen_addrs(no, resolve).await.unwrap_err();
            assert!(why.contains("not a loopback address"), "{no}: {why}");
        }
    }

    #[test]
    fn options_go_before_or_after_the_command() {
        let show = command(Name::Show("q1".into()), "localhost:9", "/d/serfa.db", true);
        assert_eq!(
            parse("show q1 --json --addr localhost:9 --data /d/serfa.db", None),
            Ok(show)
        );
        let show = command(Name::Show("q1".into()), "localhost:9", "/d/serfa.db", true);
        assert_eq!(
            parse("--json --addr localhost:9 --data /d/serfa.db show q1", None),
            Ok(show)
        );
    }

    #[test]
    fn the_address_comes_from_the_option_then_the_environment() {
        for (args, env, target) in [
            (
                "list",
                None,
                "serfa on 127.0.0.1:7777 (the default address)",
            ),
            (
                "list",
                Some(""),
                "serfa on 127.0.0.1:7777 (the default address)",
            ),
            (
                "list",
                Some("[::1]:8"),
                "serfa on [::1]:8 (from SERFA_ADDR)",
            ),
            (
                "list --addr localhost:9",
                Some("[::1]:8"),
                "serfa on localhost:9 (from --addr)",
            ),
        ] {
            let Ok(Invocation::Command(list)) = parse(args, env) else {
                panic!("{args} {env:?}");
            };
            assert_eq!(list.target(), target);
        }
    }

    /// A refused address names its source, by `list`'s words: `SERFA_ADDR`
    /// may be a variable forgotten in the shell. Refused before the token is
    /// read; the empty folder stops a command that would go on.
    #[tokio::test]
    async fn a_refused_address_names_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("serfa.db").display().to_string();
        for (args, env, start) in [
            (
                "list --addr 192.0.2.1:8",
                None,
                "192.0.2.1:8 (from --addr): not a loopback address",
            ),
            (
                "list",
                Some("192.0.2.1:8"),
                "192.0.2.1:8 (from SERFA_ADDR): not a loopback address",
            ),
            (
                "dashboard",
                Some("localhost:8"),
                "localhost:8 (from SERFA_ADDR): write 127.0.0.1",
            ),
        ] {
            let Ok(Invocation::Command(c)) = parse(&format!("{args} --data {data}"), env) else {
                panic!("{args}");
            };
            let refused = c.execute().await.unwrap_err();
            assert_eq!(refused.exit(), 2, "{args}: {refused:?}");
            assert!(refused.message().starts_with(start), "{args}: {refused:?}");
        }
        // The default address is one that no rule refuses.
        assert!(client::loopback_addr(DEFAULT_ADDR).is_ok());
        assert!(!client::names_localhost(DEFAULT_ADDR));
    }

    /// What each command takes, and nothing else: an option it would ignore
    /// is refused. Only parsed: a `serve` that took one would start.
    #[test]
    fn each_command_refuses_the_options_it_does_not_take() {
        for (line, own) in [
            ("serve", &["public-url"][..]),
            ("list", &[]),
            ("show q", &[]),
            ("answer q 1", &["comment"]),
            (
                "ask q --schema s",
                &["schema", "page", "supersedes", "follows"],
            ),
            ("upload q p", &[]),
            ("close q", &["superseded-by", "comment"]),
            ("reopen q", &[]),
            ("link q --follows a", &["follows"]),
            (
                "watch q --cycle 1 --json",
                &["after", "cycle", "interval-seconds"],
            ),
            ("publish r p", &[]),
            ("pages", &[]),
            ("unpublish r", &[]),
            ("dashboard", &[]),
            ("public-url off", &[]),
            ("dump f", &[]),
            ("restore f", &[]),
        ] {
            let takes = |option: &str| parse(&format!("{line} {option}"), None).map(|_| ());
            for option in COMMAND_OPTIONS {
                let value = match option {
                    "public-url" => "https://box.example",
                    "interval-seconds" => "60",
                    _ => "1",
                };
                let expected = if own.contains(&option) {
                    Ok(())
                } else {
                    Err(2)
                };
                let given = format!("--{option} {value}");
                assert_eq!(takes(&given), expected, "{line} {given}");
                let given = format!("--{option}={value}");
                assert_eq!(takes(&given), expected, "{line} {given}");
            }
            let pending = if line == "list" { Ok(()) } else { Err(2) };
            assert_eq!(takes("--pending"), pending, "{line}");
            assert_eq!(takes("--data /x.db"), Ok(()), "{line}");
            // It contacts no server.
            let addr = if line == "public-url off" {
                Err(2)
            } else {
                Ok(())
            };
            assert_eq!(takes("--addr 127.0.0.1:8"), addr, "{line}");
            let json = if ["serve", "dashboard"].contains(&line) {
                Err(2)
            } else {
                Ok(())
            };
            assert_eq!(takes("--json"), json, "{line}");
        }
    }

    #[test]
    fn answer_takes_a_value_a_comment_or_both() {
        let answer = |value: Option<&str>, comment: Option<&str>| {
            Ok(command(
                Name::Answer {
                    id: "q".into(),
                    value: value.map(String::from),
                    comment: comment.map(String::from),
                },
                "127.0.0.1:7777",
                "/home/me/.serfa/serfa.db",
                false,
            ))
        };
        assert_eq!(parse("answer q {}", None), answer(Some("{}"), None));
        assert_eq!(parse("answer q -", None), answer(Some("-"), None));
        // A negative number is a value, not an option.
        assert_eq!(parse("answer q -1.5", None), answer(Some("-1.5"), None));
        assert_eq!(
            parse("answer q --comment ok", None),
            answer(None, Some("ok"))
        );
        assert_eq!(
            parse("--comment ok answer q 3", None),
            answer(Some("3"), Some("ok"))
        );
        // After --, even an option-looking value is one.
        assert_eq!(parse("answer q -- --x", None), answer(Some("--x"), None));
    }

    /// `serfa show "$ID"` with a variable not set: refused here, since the
    /// path would be another route. An id that `ask` refuses now still goes.
    #[test]
    fn an_id_that_is_no_path_segment_is_refused() {
        for args in [
            vec!["show"],
            vec!["answer", "1"],
            vec!["watch"],
            vec!["upload", "p.html"],
            vec!["link", "--follows", "a"],
        ] {
            let with = |id: &str| {
                let mut all: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
                all.insert(1, id.into());
                super::parse(all, None, "/h".into())
            };
            for id in ["", ".", ".."] {
                let refused = with(id).unwrap_err();
                assert_eq!(refused.exit(), 2, "{args:?} {id:?}");
                let why = format!("{} needs a form id, not \"{id}\"", args[0]);
                assert!(refused.message().starts_with(&why), "{refused:?}");
            }
            for id in ["...", "é a/b", "a.b"] {
                assert!(with(id).is_ok(), "{args:?} {id:?}");
            }
        }
    }

    #[test]
    fn options_end_at_a_double_dash() {
        let show = command(
            Name::Show("-x".into()),
            "127.0.0.1:7777",
            "/home/me/.serfa/serfa.db",
            true,
        );
        assert_eq!(parse("show --json -- -x", None), Ok(show));
        assert_eq!(parse("show -- --json", None).map(|_| ()), Ok(()));
    }

    #[test]
    fn json_is_an_option_not_a_value() {
        let answer = command(
            Name::Answer {
                id: "q".into(),
                value: None,
                comment: Some("--json".into()),
            },
            "127.0.0.1:7777",
            "/home/me/.serfa/serfa.db",
            false,
        );
        assert_eq!(parse("answer q --comment --json", None), Ok(answer));
        assert!(!wants_json(&["show".into(), "--".into(), "--json".into()]));
        assert!(wants_json(&["list".into(), "---json".into()]));
        // A form may be named so.
        assert!(!wants_json(&["show".into(), "json".into()]));
        // Given twice, the last wins: `alias serfa='serfa --addr …'` can
        // still be overridden.
        let all = Name::List {
            prefix: String::new(),
            pending: false,
        };
        let list = command(all, ":2", "/home/me/.serfa/serfa.db", false);
        assert_eq!(parse("list --addr :1 --addr :2", None), Ok(list));
    }

    /// `--name=value` is `--name value`, for `wants_json` too: the argument
    /// after it is not its value.
    #[test]
    fn an_option_takes_its_value_after_an_equals_sign() {
        let answer = |comment: &str, json| {
            let name = Name::Answer {
                id: "q".into(),
                value: None,
                comment: Some(comment.into()),
            };
            Ok(command(name, "127.0.0.1:8", "/x.db", json))
        };
        let common = "answer q --addr=127.0.0.1:8 -data=/x.db";
        for (comment, json, given) in [
            ("a=b", true, "--comment=a=b --json"),
            ("--json", false, "--comment=--json"),
            ("", true, "--comment= --json"),
        ] {
            let parsed = parse(&format!("{common} {given}"), None);
            assert_eq!(parsed, answer(comment, json), "{given}");
        }
        for (args, why) in [
            ("list --json=1", "--json takes no value"),
            ("--help=show", "--help takes no value"),
            ("list --pending=1", "--pending takes no value"),
            ("list --nope=1", "unknown option --nope "),
            ("watch q --interval-seconds=60", "requires --cycle"),
        ] {
            let args: Vec<String> = args.split_whitespace().map(String::from).collect();
            let refused = super::parse(args, None, "/h".into()).unwrap_err();
            assert_eq!(refused.exit(), 2, "{refused:?}");
            assert!(refused.message().contains(why), "{refused:?}");
        }
    }

    /// The help has one line per command, and every option, in 80 columns.
    #[test]
    fn the_help_names_every_command_and_option() {
        for command in [
            "serve",
            "public-url",
            "dump",
            "restore",
            "ask",
            "upload",
            "list",
            "show",
            "answer",
            "watch",
            "close",
            "reopen",
            "link",
            "dashboard",
            "publish",
            "pages",
            "unpublish",
        ] {
            // A command with no argument parses as it is, or says what it needs.
            assert!(
                !format!("{:?}", super::parse([command.into()], None, "/h".into()))
                    .contains("unknown command")
            );
            let own = USAGE.lines().take_while(|l| !l.starts_with("Options"));
            let lines = own.filter(|l| l.split_whitespace().next() == Some(command));
            assert_eq!(lines.count(), 1, "{command}");
        }
        for option in COMMAND_OPTIONS
            .iter()
            .chain(&["addr", "data", "json", "pending"])
        {
            let named = [" ", ":"].map(|end| format!("--{option}{end}"));
            assert!(named.iter().any(|n| USAGE.contains(n)), "{option}");
        }
        for line in USAGE.lines() {
            assert!(line.chars().count() <= 80, "{line}");
        }
    }

    #[test]
    fn a_page_is_checked_before_anything_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.html");
        std::fs::write(&empty, "").unwrap();
        assert_eq!(read_page(&empty).unwrap_err().exit(), 4);
        let big = dir.path().join("big.html");
        std::fs::write(&big, "x".repeat(serfa_core::MAX_PAGE_BYTES + 1)).unwrap();
        assert_eq!(read_page(&big).unwrap_err().exit(), 4);
        assert_eq!(read_page(&dir.path().join("none")).unwrap_err().exit(), 2);
        // Not a file: never read, whatever it would give.
        assert_eq!(
            read_page(std::path::Path::new("/dev/zero"))
                .unwrap_err()
                .exit(),
            2
        );
        let latin1 = dir.path().join("latin1.html");
        std::fs::write(&latin1, b"caf\xe9").unwrap();
        assert_eq!(read_page(&latin1).unwrap_err().exit(), 4);
        let blank = dir.path().join("blank.html");
        std::fs::write(&blank, "<title>t</title><!-- rewrite the <h1>Q</h1>").unwrap();
        assert_eq!(read_page(&blank).unwrap_err().exit(), 4);
    }

    #[test]
    fn a_usage_error_follows_json_wherever_it_is() {
        let args = |a: &str| a.split_whitespace().map(String::from).collect::<Vec<_>>();
        for line in ["--json --nope", "--nope --json", "list --json --addr"] {
            let failure = super::parse(args(line), None, "/h".into()).unwrap_err();
            assert!(format!("{failure:?}").contains("json: true"), "{line}");
        }
    }

    #[test]
    fn ask_needs_a_schema() {
        let ask = |page: Option<&str>| {
            Ok(command(
                Name::Ask {
                    id: "q".into(),
                    schema: "-".into(),
                    page: page.map(PathBuf::from),
                    supersedes: Vec::new(),
                    follows: Vec::new(),
                },
                "127.0.0.1:7777",
                "/home/me/.serfa/serfa.db",
                false,
            ))
        };
        assert_eq!(parse("ask q --schema -", None), ask(None));
        assert_eq!(
            parse("--page p.html ask q --schema -", None),
            ask(Some("p.html"))
        );
        for args in [
            "ask q",
            "ask --schema s.json",
            "ask q --schema",
            "list --page p",
            "answer q 1 --schema s",
        ] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn upload_takes_a_question_and_a_file() {
        assert_eq!(
            parse("upload q p.html --json", None),
            Ok(command(
                Name::Upload {
                    id: "q".into(),
                    page: "p.html".into(),
                },
                "127.0.0.1:7777",
                "/home/me/.serfa/serfa.db",
                true,
            ))
        );
        for args in [
            "upload",
            "upload q",
            "upload q p.html more",
            "upload q --page p.html",
        ] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn watch_starts_after_n_answers() {
        let watch = |after| {
            Ok(command(
                Name::Watch {
                    id: "q".into(),
                    after,
                    cycle: None,
                },
                "127.0.0.1:7777",
                "/home/me/.serfa/serfa.db",
                true,
            ))
        };
        assert_eq!(parse("watch q --json", None), watch(0));
        assert_eq!(parse("watch q --after 3 --json", None), watch(3));
        for args in [
            "watch",
            "watch q --after -1",
            "watch q --after x",
            "list --after 1",
            "watch q --cycle 1",
            "watch q --cycle 0 --json",
            "watch q --cycle 15 --json",
            "watch q --interval-seconds 60 --json",
            "watch q --cycle 1 --interval-seconds 0 --json",
            "watch q --cycle 1 --interval-seconds x --json",
        ] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn close_reopen_and_link_name_questions() {
        let data = "/home/me/.serfa/serfa.db";
        let cmd = |name| Ok(command(name, "127.0.0.1:7777", data, false));
        let ids = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse("close a b --superseded-by v2 --comment dup", None),
            cmd(Name::Close {
                ids: ids(&["a", "b"]),
                superseded_by: Some("v2".into()),
                comment: Some("dup".into()),
            })
        );
        assert_eq!(
            parse("close a", None),
            cmd(Name::Close {
                ids: ids(&["a"]),
                superseded_by: None,
                comment: None,
            })
        );
        assert_eq!(
            parse("reopen a b", None),
            cmd(Name::Reopen(ids(&["a", "b"])))
        );
        assert_eq!(
            parse("link v2 --follows v0,v1", None),
            cmd(Name::Link {
                id: "v2".into(),
                follows: ids(&["v0", "v1"]),
            })
        );
        assert_eq!(
            parse("ask v2 --schema - --supersedes v1 --follows v0,x", None),
            cmd(Name::Ask {
                id: "v2".into(),
                schema: "-".into(),
                page: None,
                supersedes: ids(&["v1"]),
                follows: ids(&["v0", "x"]),
            })
        );
        for args in [
            "close",
            "close --superseded-by v2",
            "reopen",
            "reopen a --comment no",
            "link",
            "link v2",
            "link v2 v1 --follows v0",
            "show q --follows v0",
            "answer q 1 --superseded-by v2",
        ] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn public_url_takes_an_address_or_off() {
        let kept = |url: Option<&str>| {
            Ok(command(
                Name::PublicUrl(url.map(|url| PublicUrl::parse(url).unwrap())),
                "127.0.0.1:7777",
                "/home/me/.serfa/serfa.db",
                false,
            ))
        };
        let url = "https://box.example:8443";
        assert_eq!(parse(&format!("public-url {url}"), None), kept(Some(url)));
        assert_eq!(parse("public-url off", None), kept(None));
        for args in [
            "public-url",
            "public-url OFF",
            "public-url http://box.example",
            "public-url https://box.example/",
            "public-url off off",
            "public-url off --comment x",
            "public-url --public-url https://box.example",
        ] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn dump_and_restore_take_a_file() {
        let data = "/home/me/.serfa/serfa.db";
        let dump = command(Name::Dump("c.db".into()), "127.0.0.1:7777", data, false);
        assert_eq!(parse("dump c.db", None), Ok(dump));
        let restore = command(Name::Restore("c.db".into()), "127.0.0.1:7777", data, false);
        assert_eq!(parse("restore c.db", None), Ok(restore));
        for args in ["dump", "restore", "dump a b"] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
    }

    #[test]
    fn a_wrong_invocation_is_a_usage_error() {
        // Nothing to send: never wait for input that will not come.
        for args in ["answer", "answer q", "answer q 1 2", "list --comment x"] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
        for args in [
            "nope",
            "show",
            "show a b",
            "list --nope",
            "list --addr",
            "serve --json",
        ] {
            assert_eq!(parse(args, None), Err(2), "{args}");
        }
        assert!(matches!(parse("--version", None), Ok(Invocation::Print(_))));
        assert!(matches!(
            parse("list --help", None),
            Ok(Invocation::Print(_))
        ));
    }

    /// The arguments come as text; one that is not UTF-8 is refused (4),
    /// in JSON only when `--json` is among them.
    #[test]
    fn the_arguments_are_text() {
        use std::os::unix::ffi::OsStringExt;
        let given = ["list", "--json"].map(std::ffi::OsString::from);
        assert_eq!(args(given).unwrap(), ["list", "--json"]);
        for json in [false, true] {
            let mut given = vec![std::ffi::OsString::from_vec(b"\xff".to_vec())];
            given.extend(json.then(|| "--json".into()));
            let failure = args(given).unwrap_err();
            assert_eq!(failure.exit(), 4);
            assert!(format!("{failure:?}").contains(&format!("json: {json}")));
        }
    }

    /// A file of exactly the limit is read whole: a page of 1 MiB is one
    /// serfa takes.
    #[test]
    fn a_file_at_the_limit_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let page = dir.path().join("page.html");
        std::fs::write(&page, "x".repeat(serfa_core::MAX_PAGE_BYTES)).unwrap();
        assert_eq!(read_page(&page).unwrap().len(), serfa_core::MAX_PAGE_BYTES);
    }

    /// The copy for `restore` is refused past the limit, before it is read;
    /// at the limit, it is sent whole.
    #[test]
    fn a_base_is_bounded_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("copy.db");
        std::fs::write(&base, b"12345").unwrap();
        assert_eq!(read_base(&base, 5).unwrap(), b"12345");
        let refused = read_base(&base, 4).unwrap_err();
        assert_eq!(refused.exit(), 4);
        assert!(refused.message().contains("larger than 4 bytes"));
    }
}
