//! The per-user token: 32 random bytes in hex, in a file only its owner reads.

use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Reads the token at `path`, or creates it (mode 0600) on first start. A
/// token file other accounts could read is closed back to 0600. A symbolic
/// link is refused: serfa would close and trust its target. Every error
/// names the file and says what to do.
pub fn load_or_create(path: &Path) -> std::io::Result<String> {
    let fault = |why: &dyn std::fmt::Display, remedy: &str| {
        std::io::Error::other(format!("{}: {why}; {remedy}", path.display()))
    };
    let rights = "check that this account can read and write it and its folder";
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(fault(
            &"is a symbolic link",
            "serfa does not follow symbolic links: replace it with the file, or delete it to get a new token",
        ));
    }
    load(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::InvalidData => fault(
            &"not a serfa token (64 hex digits)",
            "delete it to get a new one",
        ),
        _ => fault(&e, rights),
    })
}

fn load(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(token) => {
            if std::fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            }
            let token = token.trim().to_owned();
            if !hex64(&token) {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            Ok(token)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let token = random_hex()?;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)?
                .write_all(format!("{token}\n").as_bytes())?;
            Ok(token)
        }
        Err(e) => Err(e),
    }
}

/// Compares in constant time, so the answer delay leaks nothing about the token.
pub fn matches(token: &str, candidate: &str) -> bool {
    token.len() == candidate.len()
        && token
            .bytes()
            .zip(candidate.bytes())
            .fold(0, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// The key of one question: HMAC-SHA256 of its id under the token. Carried
/// by the page link and its cookie, it opens that question's page routes,
/// never the others nor `PUT`; it survives a restart. Pages share
/// serfa's origin, so a page's script can use the key of any other page
/// this browser opened: pages are trusted (contract v2).
pub fn question_key(token: &str, id: &str) -> String {
    hex(&hmac_sha256::HMAC::mac(id, token))
}

/// The capability of one standalone page, separate from question keys.
pub fn page_key(token: &str, id: &str) -> String {
    hex(&hmac_sha256::HMAC::mac(id, format!("serfa-page:{token}")))
}

/// The key of the dashboard: HMAC-SHA256 of the empty message under the
/// token, that is the key of the empty id, which no question has. Carried
/// by the fragment of the dashboard link and sent as `Authorization:
/// Bearer`, it opens `GET /forms`, `POST /closures` and `POST /reopenings`,
/// and nothing else.
pub fn dashboard_key(token: &str) -> String {
    question_key(token, "")
}

/// The proof that a server holds the token, for a client that has not sent
/// it yet: HMAC-SHA256 of the client's random challenge and of the local
/// address the connection arrived at (`<challenge> 127.0.0.1:7777`), under
/// a key of its own (`serfa-proof:` then the token). The address stops a
/// relay: a program on `[::1]:7777` that passes the challenge on to serfa on
/// `127.0.0.1:7777` gets a proof for that address, not for its own. A page
/// key is HMAC under the token itself, so no challenge can make a proof
/// equal to the key of a question, whatever its id.
pub fn proof(token: &str, challenge: &str, addr: &str) -> String {
    let message = format!("{challenge} {addr}");
    hex(&hmac_sha256::HMAC::mac(
        message,
        format!("serfa-proof:{token}"),
    ))
}

/// The same proof, over the public address too: the CLI starts its links with
/// it. Apart from [`proof`], which a CLI of 0.2.0 checks as it is.
pub fn public_proof(token: &str, challenge: &str, addr: &str, public_url: &str) -> String {
    proof(token, challenge, &format!("{addr} {public_url}"))
}

/// Whether `s` is 64 hex digits: the shape of a token and of a challenge.
pub fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 32 random bytes in hex, from the system's generator.
pub fn random_hex() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    /// A file that is not a token, text or not even UTF-8, says so and
    /// what to do.
    #[test]
    fn a_file_that_is_no_token_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        for content in [&b"not a token"[..], &[0xff, 0xfe][..]] {
            std::fs::write(&path, content).unwrap();
            let e = super::load_or_create(&path).unwrap_err().to_string();
            assert!(
                e.contains("not a serfa token (64 hex digits); delete it to get a new one"),
                "{content:?}: {e}"
            );
        }
    }

    /// Only a token other accounts could read is closed back: one its owner
    /// made read-only stays so.
    #[test]
    fn a_private_token_keeps_its_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let token = super::load_or_create(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(super::load_or_create(&path).unwrap(), token);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o400);
    }
}
