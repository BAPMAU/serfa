//! The address the browsers of other machines use, when an HTTPS proxy on
//! this one publishes serfa (`serve --public-url`, contracts v8 and v9). serfa
//! itself still listens on loopback only.

use std::sync::Arc;

use reqwest::Url;

/// `https://host[:port]`, as a browser writes this origin: lowercase, and
/// without the default port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicUrl(Arc<str>);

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
    use super::PublicUrl;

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
}
