//! The address the browsers of other machines use, when an HTTPS proxy on
//! this one publishes serfa (`serve --public-url`, contracts v8 and v9). serfa
//! itself still listens on loopback only.

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use reqwest::Url;

/// `https://host[:port]`, as a browser writes this origin: lowercase, and
/// without the default port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicUrl(Arc<str>);

/// Where `serfa public-url` keeps the address: beside the base `data`, as the
/// token. A service, whose command line is not the person's, finds it there.
pub fn file(data: &Path) -> PathBuf {
    data.with_file_name("public-url")
}

/// Keeps `url` for the next start of the serfa that serves `data`; `None`
/// forgets it. The file is made anew: what was there, a symbolic link
/// included, is never written through.
pub fn keep(data: &Path, url: Option<&PublicUrl>) -> std::io::Result<()> {
    let file = file(data);
    match std::fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let Some(url) = url else { return Ok(()) };
    if let Some(dir) = file.parent() {
        // Before the first start: the folder of the store, as it makes it.
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)?
        .write_all(format!("{}\n", url.origin()).as_bytes())
}

/// The address kept beside `data`, if any. One that another account could
/// have written is refused: the links would take their keys to it.
pub fn kept(data: &Path) -> Result<Option<PublicUrl>, String> {
    let file = file(data);
    // None there, or a folder serfa cannot enter: it cannot serve the base
    // either, and says so to every request.
    if file.symlink_metadata().is_err() {
        return Ok(None);
    }
    let open = std::fs::OpenOptions::new()
        .read(true)
        // NONBLOCK: a FIFO in its place cannot hang the start.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&file);
    let read = |open: std::fs::File| {
        let meta = open.metadata().map_err(|e| e.to_string())?;
        // SAFETY: getuid cannot fail and touches no memory.
        let own = meta.uid() == unsafe { libc::getuid() };
        if !meta.is_file() || !own || meta.mode() & 0o022 != 0 {
            return Err(
                "not a file that this account alone can write: run serfa public-url again".into(),
            );
        }
        let mut text = String::new();
        // A host name is 253 bytes at most.
        open.take(1024)
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        PublicUrl::parse(text.trim())
    };
    open.map_err(|e| e.to_string())
        .and_then(read)
        .map(Some)
        .map_err(|why| format!("{}: {why}", file.display()))
}

impl PublicUrl {
    /// Refuses all but `https://host[:port]`: a path would promise an address
    /// under which serfa does not answer, `http://` one that anybody on the
    /// way reads. The refusal never shows `text`, which could hold a password.
    pub fn parse(text: &str) -> Result<Self, String> {
        const FORM: &str = "write https://host or https://host:port, nothing after it";
        let url = Url::parse(text).map_err(|e| format!("{e}: {FORM}"))?;
        if url.scheme() != "https" {
            return Err(format!("not an https:// address: {FORM}"));
        }
        let origin = url.origin().ascii_serialization();
        let written = text.strip_suffix(":443").unwrap_or(text);
        if !written.eq_ignore_ascii_case(&origin) {
            return Err(format!("not an address alone: write {origin}"));
        }
        Ok(Self(origin.into()))
    }

    /// `https://host[:port]`: the start of the links, and the `Origin` of the
    /// pages opened there.
    pub fn origin(&self) -> &str {
        &self.0
    }

    /// Whether a request that names `host` came to this address. The very
    /// `host[:port]`, but for its case: another port is another server.
    pub fn is_host(&self, host: &str) -> bool {
        self.0
            .strip_prefix("https://")
            .is_some_and(|authority| authority.eq_ignore_ascii_case(host))
    }
}

#[cfg(test)]
mod tests {
    use super::{PublicUrl, file, keep, kept};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_public_url_is_https_a_host_and_a_port() {
        for (text, origin) in [
            ("https://box.example.ts.net", "https://box.example.ts.net"),
            ("https://box.example:8443", "https://box.example:8443"),
            // As a browser writes it in `Host` and `Origin`.
            ("HTTPS://Box.Example", "https://box.example"),
            ("https://box.example:443", "https://box.example"),
            ("https://192.0.2.1:8443", "https://192.0.2.1:8443"),
            ("https://[2001:db8::1]", "https://[2001:db8::1]"),
        ] {
            let url = PublicUrl::parse(text);
            assert_eq!(url.as_ref().map(PublicUrl::origin), Ok(origin), "{text}");
        }
        for no in [
            "",
            "box.example",
            "box.example:8443",
            "https://",
            "http://box.example",
            "ftp://box.example",
            "https://box.example/",
            "https://box.example/serfa",
            "https://box.example?x",
            "https://box.example#x",
            "https://box.example:",
            "https://box.example:08443",
            "https://box.example:65536",
            "https://me@box.example",
            "https://box.example ",
            "https:box.example",
            "https:\\\\box.example",
            "https://box.example,https://other.example",
            "https://*.example/",
            // Punycode, as in `Host`; the refusal gives it.
            "https://boîte.example",
        ] {
            assert!(PublicUrl::parse(no).is_err(), "{no}");
        }
    }

    /// The refusal gives the address to write, and never a password.
    #[test]
    fn a_refused_public_url_says_what_to_write() {
        for (text, write) in [
            ("https://box.example/", "write https://box.example"),
            (
                "https://boîte.example",
                "write https://xn--bote-1pa.example",
            ),
            ("https://me:secret@box.example", "write https://box.example"),
            ("http://box.example", "write https://host"),
            ("box.example", "write https://host"),
        ] {
            let why = PublicUrl::parse(text).unwrap_err();
            assert!(why.contains(write), "{text}: {why}");
            assert!(!why.contains("secret"), "{why}");
        }
    }
    /// Kept in a private file, in a folder made private too, until `None`.
    #[test]
    fn a_public_url_is_kept_beside_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("new").join("serfa.db");
        assert_eq!(kept(&data), Ok(None));
        keep(&data, None).unwrap();
        assert!(!data.parent().unwrap().exists());
        for text in ["https://box.example", "https://other.example:8443"] {
            let url = PublicUrl::parse(text).unwrap();
            keep(&data, Some(&url)).unwrap();
            assert_eq!(kept(&data), Ok(Some(url)));
        }
        let mode = |path: &std::path::Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file(&data)), 0o600);
        assert_eq!(mode(data.parent().unwrap()), 0o700);
        keep(&data, None).unwrap();
        assert_eq!(kept(&data), Ok(None));
    }

    /// What another account could have put there never becomes the start of
    /// the links, and is not written through.
    #[test]
    fn a_public_url_others_could_write_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("serfa.db");
        let (file, target) = (file(&data), dir.path().join("target"));
        let refused = |what: &str| {
            let why = kept(&data).unwrap_err();
            assert!(why.starts_with(file.to_str().unwrap()), "{what}: {why}");
            why
        };
        let chmod = |mode| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        std::fs::write(&file, "https://box.example\n").unwrap();
        // Written by hand, under the usual umask.
        chmod(0o644);
        assert!(matches!(kept(&data), Ok(Some(_))));
        for mode in [0o664, 0o646] {
            chmod(mode);
            refused("writable by others");
        }
        chmod(0o000);
        refused("unreadable");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(refused("a folder").contains("this account alone"));
        assert!(keep(&data, None).is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&target, "https://box.example\n").unwrap();
        // No folder there: serfa starts, and says why it has no base.
        assert_eq!(kept(&target.join("serfa.db")), Ok(None));
        std::os::unix::fs::symlink(&target, &file).unwrap();
        refused("a symbolic link");
        let url = PublicUrl::parse("https://other.example").unwrap();
        keep(&data, Some(&url)).unwrap();
        assert_eq!(kept(&data), Ok(Some(url)));
        let target = std::fs::read_to_string(target).unwrap();
        assert_eq!(target, "https://box.example\n");
    }
}
