//! The agent skill (`skills/serfa`) and the README keep the rules of #17
//! that a reader could undo by one edit: the token goes only to a server that
//! proved it holds it (#68, #71), the working files live in a private
//! folder (#57), and no page is served without serfa (#72).

const SKILL: &str = include_str!("../../skills/serfa/SKILL.md");
const BRIEFING: &str = include_str!("../../skills/serfa/briefing.html");
const README: &str = include_str!("../../README.md");

/// Every command that reads the token runs right after `serfa list`
/// succeeded: on a port another account holds, it would hand it over.
#[test]
fn the_skill_sends_the_token_only_after_a_proof() {
    let reads: Vec<&str> = SKILL
        .lines()
        .filter(|l| l.contains("$(cat ~/.serfa/token)"))
        .collect();
    assert!(
        !reads.is_empty(),
        "the page upload of step 3 reads the token"
    );
    for line in reads {
        assert!(
            line.trim_start().starts_with("serfa list > /dev/null && "),
            "token sent without a proof: {line}"
        );
    }
    assert!(
        !SKILL.contains("/events"),
        "answers are watched by `serfa watch`, which proves the server"
    );
}

/// The README answers through `serfa answer`, which proves the server; a
/// command that reads the token runs only after `serfa list`, as in the skill.
#[test]
fn the_readme_sends_the_token_only_after_a_proof() {
    for line in README.lines().filter(|l| l.contains("~/.serfa/token)")) {
        assert!(
            line.trim_start().starts_with("serfa list > /dev/null && "),
            "token sent without a proof: {line}"
        );
    }
    assert!(README.contains("serfa answer q1 "));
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

/// The README, the skill, the CLI reference and contract v3 register the MCP
/// with the same command: one copy drifted to `$(command -v serfa)`, which
/// pinned the user-level MCP to a clone's debug binary (#95).
#[test]
fn every_doc_registers_the_mcp_with_one_command() {
    const CLI: &str = include_str!("../../docs/cli.md");
    const CONTRACT_V3: &str = include_str!("../../docs/contract-v3.md");
    let expected = r#"claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}""#;
    for (name, text) in [
        ("README.md", README),
        ("SKILL.md", SKILL),
        ("docs/cli.md", CLI),
        ("docs/contract-v3.md", CONTRACT_V3),
    ] {
        let commands: Vec<String> = text
            .split("claude mcp add-json -s user serfa ")
            .skip(1)
            .map(|rest| {
                let (args, _) = rest.split_once(r#"}""#).unwrap_or((rest, ""));
                format!(r#"claude mcp add-json -s user serfa {args}}}""#)
            })
            .collect();
        assert!(!commands.is_empty(), "{name} registers the MCP");
        for command in commands {
            assert_eq!(command, expected, "{name} registers the MCP otherwise");
        }
    }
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
