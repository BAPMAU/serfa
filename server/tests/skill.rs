//! The agent skill (`skills/serfa`) and the README keep the rules of #17
//! that a reader could undo by one edit: the token goes only through the
//! command, which checks the server first (#68, #71), the working files live in a private
//! folder (#57), and no page is served without serfa (#72).

const SKILL: &str = include_str!("../../skills/serfa/SKILL.md");
/// The rare cases, each in a file beside `SKILL.md` that an agent reads when
/// it meets the case.
const RARE_CASES: [(&str, &str); 2] = [
    (
        "authorization.md",
        include_str!("../../skills/serfa/authorization.md"),
    ),
    (
        "subagent.md",
        include_str!("../../skills/serfa/subagent.md"),
    ),
];
const BRIEFING: &str = include_str!("../../skills/serfa/briefing.html");
const README: &str = include_str!("../../README.md");

/// The agent goes through the `serfa` command, which proves the server
/// before it sends the token: the skill reads the token nowhere, and calls
/// the server no other way.
#[test]
fn the_skill_goes_through_the_command_only() {
    for bypass in ["curl", ".serfa/token", "Authorization", "/events", "MCP"] {
        for (name, text) in RARE_CASES.into_iter().chain([("SKILL.md", SKILL)]) {
            assert!(!text.contains(bypass), "{name} names {bypass}");
        }
    }
    for command in ["serfa ask <id> ", "serfa upload <id> ", "serfa show <id> "] {
        assert!(SKILL.contains(command), "SKILL.md lacks {command}");
    }
}

/// An agent reads the whole of `SKILL.md` for every form, and follows a long
/// text less well. The file had doubled since 0.1.1, to 25,393 bytes,
/// before the rare cases moved out: it is now 19,658. The limit leaves room
/// for a sentence or two. Past it, shorten, or move a rare case to a file of its
/// own, before you raise it.
#[test]
fn the_skill_stays_short() {
    const MAX_BYTES: usize = 20_000;
    let bytes = SKILL.len();
    assert!(bytes <= MAX_BYTES, "SKILL.md: {bytes} bytes");
}

/// A file that `SKILL.md` does not link to is never read.
#[test]
fn the_skill_links_to_its_rare_cases() {
    for (name, _) in RARE_CASES {
        assert!(
            SKILL.contains(&format!("]({name})")),
            "SKILL.md lacks {name}"
        );
    }
}

/// The README answers through `serfa answer`, which proves the server, and
/// never reads the token.
#[test]
fn the_readme_never_reads_the_token() {
    assert!(!README.contains(".serfa/token"));
    assert!(README.contains("serfa answer q1 "));
}

/// The skill ships with the Homebrew formula and in the Linux archive: a
/// line that gives a `brew` command gives the Linux way too.
#[test]
fn each_remedy_of_the_skill_names_both_platforms() {
    let brew: Vec<&str> = SKILL
        .lines()
        .filter(|l| l.contains("`brew ") || l.contains("$(brew "))
        .collect();
    assert!(!brew.is_empty(), "the skill says how to start serfa");
    for line in brew {
        assert!(
            ["systemctl --user", "~/.local/", "docs/linux.md"]
                .iter()
                .any(|linux| line.contains(linux)),
            "a remedy for macOS only: {line}"
        );
    }
}

/// A fixed folder in `/tmp` may belong to another account, which swaps the
/// page before its upload.
#[test]
fn the_skill_writes_in_a_private_folder() {
    for (name, text) in [("SKILL.md", SKILL), ("briefing.html", BRIEFING)] {
        assert!(!text.contains("/tmp/serfa"), "{name} names /tmp/serfa");
    }
    assert!(SKILL.contains(r#"mktemp -d "${TMPDIR:-/tmp}/serfa.XXXXXX""#));
}

/// Without serfa, the question goes to the chat: a server on loopback would
/// show the page to every account of the machine.
#[test]
fn the_skill_never_serves_a_page_itself() {
    for (name, text) in [("SKILL.md", SKILL), ("briefing.html", BRIEFING)] {
        assert!(
            !text.contains("http.server"),
            "{name} serves a page on loopback"
        );
    }
    assert!(SKILL.contains("ask the question in the chat"));
}

/// An agent found `<main>` with `src.index("<main>")` and replaced up to
/// `</main>`: the first `<main>` was a word of the head comment, whose `-->`
/// went away, and the page showed nothing. A comment of an example page names
/// no tag, so a search for a tag finds the tag.
#[test]
fn an_example_page_cut_at_its_main_element_still_shows_something() {
    let start = BRIEFING.find("<main>").unwrap();
    let end = BRIEFING.find("</main>").unwrap() + "</main>".len();
    let cut = format!(
        "{}<main><h1>Q</h1></main>{}",
        &BRIEFING[..start],
        &BRIEFING[end..]
    );
    assert!(
        !serfa::http::shows_nothing(&cut),
        "the cut page shows nothing"
    );
    const PAGE: &str = include_str!("../../skills/serfa/page.html");
    for (name, text) in [("page.html", PAGE), ("briefing.html", BRIEFING)] {
        assert!(!serfa::http::shows_nothing(text), "{name} shows nothing");
        for comment in text.split("<!--").skip(1) {
            let (inside, _) = comment.split_once("-->").expect("a closed comment");
            assert!(
                !inside.contains('<'),
                "{name} names a tag in a comment: {inside}"
            );
        }
    }
}

/// A new contract is the one the skill, the README and the review standards
/// point to: an agent sent to an older one misses the codes added since.
#[test]
fn the_latest_contract_is_the_one_to_read() {
    let docs = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs");
    let latest: u32 = std::fs::read_dir(docs)
        .unwrap()
        .filter_map(|file| {
            let name = file.unwrap().file_name().into_string().ok()?;
            let version = name.strip_prefix("contract-v")?.strip_suffix(".md")?;
            version.parse().ok()
        })
        .max()
        .expect("docs/ holds the contracts");
    let standards = include_str!("../../CODING_STANDARDS.md");
    for (name, text) in [
        ("SKILL.md", SKILL),
        ("README.md", README),
        ("CODING_STANDARDS.md", standards),
    ] {
        let pointer = format!("docs/contract-v{latest}.md");
        assert!(text.contains(&pointer), "{name} does not name {pointer}");
    }
}

/// The screens are in English only, whatever the language of the browser: a
/// text in another language, spotted by its accents, does not come back. The
/// banner of an archived form is in `the_page_link_of_a_closed_question_says_so`.
#[test]
fn the_screens_are_in_english() {
    const PAGE: &str = include_str!("../../skills/serfa/page.html");
    const DASHBOARD: &str = include_str!("../src/dashboard.html");
    const DECISION: &str = include_str!("../../skills/serfa/briefing.json");
    const RELEASE: &str = include_str!("../../examples/quickstart/schema.json");
    for (name, text) in [
        ("dashboard.html", DASHBOARD),
        ("page.html", PAGE),
        ("briefing.html", BRIEFING),
        ("briefing.json", DECISION),
        ("quickstart/schema.json", RELEASE),
    ] {
        if name.ends_with(".html") {
            assert!(text.contains(r#"<html lang="en">"#), "{name}");
            assert!(!text.contains("fr-FR"), "{name}");
        }
        let accented = |c: char| c.is_alphabetic() && !c.is_ascii();
        let line = text.lines().find(|line| line.contains(accented));
        assert_eq!(line, None, "{name}");
    }
}
