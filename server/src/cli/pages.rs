//! Builds the archive from explicitly selected files and sends it via the CLI client.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use reqwest::{Method, Url};
use rustix::fd::AsFd;
use rustix::fs::{Dir, Mode, OFlags, open, openat};
use rustix::io::Errno;
use serde::Deserialize;

use super::{Client, Failure, client, out, text};
use crate::bounds::shortened;
use crate::pages::{Listing, MAX_BYTES, MAX_FILES, content_type, valid_id, valid_path};

const READ: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

/// The most missing references `publish` names; one more line counts the
/// others. A forgotten folder of figures shows whole, and past a hundred
/// names the count says more than the list.
const MAX_MISSING: usize = 100;

pub async fn publish(
    client: &Client,
    id: &str,
    page: &Path,
    resources: &[PathBuf],
    json: bool,
) -> Result<(), Failure> {
    let path = page_path(id)?;
    let tar = archive(page, resources)?;
    let body = client
        .write(
            Method::PUT,
            &path,
            "application/x-tar",
            tar,
            "the page may have been published: check with serfa pages",
        )
        .await?;
    #[derive(Deserialize)]
    struct Published {
        url: String,
    }
    let published: Published = client::parse_body(&body)?;
    if json {
        return out(&text::json_safe(&body));
    }
    out(&text::visible(&published.url, false))
}

pub async fn list(client: &Client, prefix: Option<&str>, json: bool) -> Result<(), Failure> {
    let body = client.get("/pages").await?;
    let mut pages: Vec<Listing> = serde_json::from_str(&body)
        .map_err(|_| client::unexpected("GET /pages gave an invalid list"))?;
    if let Some(prefix) = prefix {
        pages.retain(|page| page.id.starts_with(prefix));
    }
    if json {
        let body = serde_json::to_string(&pages)
            .map_err(|_| client::unexpected("cannot encode the page list"))?;
        return out(&text::json_safe(&body));
    }
    for page in pages {
        out(&text::visible(
            &format!(
                "{}  {} files  {} bytes  {}  {}",
                page.id, page.files, page.bytes, page.updated_at, page.url
            ),
            false,
        ))?;
    }
    Ok(())
}

pub async fn unpublish(client: &Client, id: &str, json: bool) -> Result<(), Failure> {
    client
        .write(
            Method::DELETE,
            &page_path(id)?,
            "application/x-tar",
            Vec::new(),
            "the page may have been removed: check with serfa pages",
        )
        .await?;
    if json {
        return out(&serde_json::json!({ "id": id }).to_string());
    }
    Ok(())
}

fn page_path(id: &str) -> Result<String, Failure> {
    if !valid_id(id) {
        return Err(Failure::invalid(format!(
            "invalid page id: {}",
            text::visible(id, false)
        )));
    }
    Ok(format!("/pages/{id}"))
}

fn archive(page: &Path, resources: &[PathBuf]) -> Result<Vec<u8>, Failure> {
    let absolute = std::path::absolute(page).map_err(|e| local_error(page, e))?;
    let absolute = platform_path(&absolute);
    let (Some(root), Some(name)) = (absolute.parent(), absolute.file_name()) else {
        return Err(local_error(page, "expected an HTML file"));
    };
    let mut directory =
        open("/", READ | OFlags::DIRECTORY, Mode::empty()).map_err(|e| local_error(root, e))?;
    for part in root.components() {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => {
                directory = openat(&directory, name, READ | OFlags::DIRECTORY, Mode::empty())
                    .map_err(|e| local_error(root, e))?;
            }
            _ => return Err(local_error(root, "parent components are not accepted")),
        }
    }
    let index = openat(&directory, name, READ, Mode::empty())
        .map(File::from)
        .map_err(|e| local_error(page, e))?;

    let mut bundle = Bundle {
        tar: tar::Builder::new(Vec::new()),
        paths: BTreeSet::new(),
        remaining: MAX_BYTES,
        root: root.to_owned(),
    };
    let html = bundle.read_file(index, "index.html")?;
    bundle.append("index.html", &html)?;
    for resource in resources {
        let resource = platform_path(resource);
        let relative = if resource.is_absolute() {
            resource
                .strip_prefix(root)
                .map_err(|_| local_error(&resource, "outside the HTML file's folder"))?
        } else {
            resource.as_path()
        };
        bundle.add_resource(&directory, relative)?;
    }
    warn_missing(
        &html,
        outside(&bundle.paths)?,
        MAX_MISSING,
        &mut std::io::stderr().lock(),
    )?;
    bundle.tar.into_inner().map_err(|e| local_error(page, e))
}

// macOS exposes its temporary directories under these system aliases.
#[cfg(not(target_os = "macos"))]
fn platform_path(path: &Path) -> PathBuf {
    path.to_owned()
}

#[cfg(target_os = "macos")]
fn platform_path(path: &Path) -> PathBuf {
    for name in ["/tmp", "/var"] {
        if let Ok(suffix) = path.strip_prefix(name) {
            return Path::new("/private")
                .join(name.trim_start_matches('/'))
                .join(suffix);
        }
    }
    path.to_owned()
}

struct Bundle {
    tar: tar::Builder<Vec<u8>>,
    paths: BTreeSet<String>,
    remaining: usize,
    /// The folder of the HTML file, where resources are looked for.
    root: PathBuf,
}

/// What the Finder leaves in a folder that a person opened: skipped in a
/// folder to publish, and the only name that is.
const FINDER_FILE: &str = ".DS_Store";

impl Bundle {
    /// A resource that does not open. One that is not there says where it
    /// was looked for: not in the current folder.
    fn not_opened(&self, path: &Path, e: Errno) -> Failure {
        if e == Errno::NOENT {
            let root = self.root.display();
            return local_error(path, format!("not found in {root}, the HTML file's folder"));
        }
        local_error(path, e)
    }

    fn add_resource(&mut self, root: impl AsFd, path: &Path) -> Result<(), Failure> {
        let relative: PathBuf = path.components().collect();
        let name = relative
            .to_str()
            .filter(|name| valid_path(name))
            .ok_or_else(|| {
                local_error(
                    path,
                    "expected a file or directory beneath the HTML file's folder",
                )
            })?;
        let parts: Vec<_> = name.split('/').collect();
        let Some((file, parents)) = parts.split_last() else {
            return Err(local_error(path, "expected a resource"));
        };
        let mut directory = root
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| local_error(path, e))?;
        for parent in parents {
            directory = openat(&directory, *parent, READ | OFlags::DIRECTORY, Mode::empty())
                .map_err(|e| self.not_opened(path, e))?;
        }
        self.add_entry(&directory, file, name)
    }

    fn add_entry(&mut self, parent: impl AsFd, name: &str, path: &str) -> Result<(), Failure> {
        let here = Path::new(path);
        if !valid_path(path) {
            return Err(local_error(here, "invalid resource path"));
        }
        let file = openat(parent, name, READ, Mode::empty())
            .map(File::from)
            .map_err(|e| self.not_opened(here, e))?;
        if file.metadata().map_err(|e| local_error(here, e))?.is_dir() {
            for entry in Dir::read_from(&file).map_err(|e| local_error(here, e))? {
                let entry = entry.map_err(|e| local_error(here, e))?;
                let name = entry
                    .file_name()
                    .to_str()
                    .map_err(|e| local_error(here, e))?;
                if !matches!(name, "." | ".." | FINDER_FILE) {
                    self.add_entry(&file, name, &format!("{path}/{name}"))?;
                }
            }
            return Ok(());
        }
        let data = self.read_file(file, path)?;
        self.append(path, &data)
    }

    fn read_file(&mut self, file: File, path: &str) -> Result<Vec<u8>, Failure> {
        let here = Path::new(path);
        let meta = file.metadata().map_err(|e| local_error(here, e))?;
        if !meta.is_file() || content_type(path).is_none() {
            return Err(local_error(
                here,
                "expected a regular file with a supported extension",
            ));
        }
        if self.paths.len() == MAX_FILES || meta.len() > self.remaining as u64 {
            return Err(Failure::invalid(
                "standalone pages take up to 64 MiB and 1000 files".into(),
            ));
        }
        if !self.paths.insert(path.to_owned()) {
            return Err(local_error(here, "duplicate resource"));
        }
        let mut data = Vec::new();
        file.take((self.remaining as u64).saturating_add(1))
            .read_to_end(&mut data)
            .map_err(|e| local_error(here, e))?;
        self.remaining = self
            .remaining
            .checked_sub(data.len())
            .ok_or_else(|| Failure::invalid("standalone pages take up to 64 MiB".into()))?;
        Ok(data)
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Failure> {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        self.tar
            .append_data(&mut header, path, data)
            .map_err(|e| local_error(Path::new(path), e))
    }
}

fn local_error(path: &Path, why: impl std::fmt::Display) -> Failure {
    let message = format!("{}: {why}", path.display());
    Failure::invalid(text::visible(&message, false))
}

/// Whether a reference of the page names a file that `paths` lacks. A full
/// URL, a fragment and an absolute path name no file of the bundle.
fn outside(paths: &BTreeSet<String>) -> Result<impl Fn(&str) -> bool, Failure> {
    let base = Url::parse("http://127.0.0.1/bundle/index.html")
        .map_err(|e| client::unexpected(&e.to_string()))?;
    Ok(move |reference: &str| {
        if reference.is_empty()
            || reference.starts_with(['/', '#'])
            || Url::parse(reference).is_ok()
        {
            return false;
        }
        !base.join(reference).ok().is_some_and(|url| {
            url.path().strip_prefix("/bundle/").is_some_and(|path| {
                crate::pages::decode_path(path).is_some_and(|path| {
                    paths.contains(if path.is_empty() { "index.html" } else { &path })
                })
            })
        })
    })
}

/// One line per reference that is `outside` the bundle, `max` at most, then
/// how many more there are. A line keeps the start and the end of a long
/// reference: no path of a bundle is long enough to be cut. `outside` runs
/// once per distinct reference, however often the page repeats it.
fn warn_missing(
    html: &[u8],
    outside: impl Fn(&str) -> bool,
    max: usize,
    stderr: &mut impl Write,
) -> Result<(), Failure> {
    let (html, read) = crate::http::parse_bounded(&String::from_utf8_lossy(html), true, |_| false);
    if !read {
        return writeln!(
            stderr,
            "warning: references not checked: the HTML file is too complex to analyze"
        )
        .map_err(Failure::output);
    }
    let mut checked: HashMap<&str, bool> = HashMap::new();
    let mut missing: usize = 0;
    for element in html.root_element().descendent_elements() {
        for attribute in ["src", "href"] {
            let Some(reference) = element.attr(attribute).map(str::trim) else {
                continue;
            };
            if !*checked
                .entry(reference)
                .or_insert_with(|| outside(reference))
            {
                continue;
            }
            missing = missing.saturating_add(1);
            if missing <= max {
                writeln!(
                    stderr,
                    "warning: {} references a file outside this bundle",
                    text::visible(&shortened(reference), false)
                )
                .map_err(Failure::output)?;
            }
        }
    }
    let more = missing.saturating_sub(max);
    if more > 0 {
        writeln!(
            stderr,
            "warning: other references outside this bundle, not listed: {more}"
        )
        .map_err(Failure::output)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warnings(html: &str, max: usize) -> String {
        let mut out = Vec::new();
        let paths = BTreeSet::from(["here.png".to_owned()]);
        let outside = outside(&paths).ok().unwrap();
        assert!(warn_missing(html.as_bytes(), outside, max, &mut out).is_ok());
        String::from_utf8(out).unwrap()
    }

    /// Past the bound, one line counts the rest; at the bound, none does. A
    /// file of the bundle counts for neither.
    #[test]
    fn missing_references_past_the_bound_are_counted() {
        let page = "<img src=a.png><img src=here.png><a href=b.html>b</a><img src=c.png>";
        let two = "warning: a.png references a file outside this bundle\n\
                   warning: b.html references a file outside this bundle\n";
        let c = "warning: c.png references a file outside this bundle\n";
        assert_eq!(
            warnings(page, 2),
            format!("{two}warning: other references outside this bundle, not listed: 1\n")
        );
        assert_eq!(warnings(page, 3), format!("{two}{c}"));
    }

    /// A repeated reference is resolved once, and still counts each time.
    #[test]
    fn a_repeated_reference_is_resolved_once() {
        let page = "<img src=a.png><img src=here.png><a href=a.png>a</a>\
                    <img src=here.png><img src=' a.png '><img src=b.png>";
        let paths = BTreeSet::from(["here.png".to_owned()]);
        let outside = outside(&paths).ok().unwrap();
        let resolved = std::cell::RefCell::new(Vec::new());
        let counted = |reference: &str| {
            resolved.borrow_mut().push(reference.to_owned());
            outside(reference)
        };
        let mut out = Vec::new();
        assert!(warn_missing(page.as_bytes(), counted, 2, &mut out).is_ok());
        assert_eq!(*resolved.borrow(), ["a.png", "here.png", "b.png"]);
        let a = "warning: a.png references a file outside this bundle\n";
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{a}{a}warning: other references outside this bundle, not listed: 2\n")
        );
    }

    /// The longest path a bundle takes shows whole, percent-encoded too; past
    /// that, a warning keeps both ends of the reference.
    #[test]
    fn a_warning_shortens_a_long_reference() {
        let longest = "%C3%A9".repeat(128);
        assert!(warnings(&format!("<img src={longest}>"), 1).contains(&longest));
        let line = warnings(&format!("<img src=start{}end.png>", "a".repeat(1_000)), 1);
        assert!(line.starts_with("warning: starta"), "{line}");
        assert!(
            line.contains("a[…]a") && line.contains("aend.png references"),
            "{line}"
        );
        assert!(line.len() < 1_100, "{}", line.len());
    }
}
