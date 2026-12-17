//! Links and file names: what may be fetched, and what the file it gives
//! is called. Names come from servers, so they're cut down to a plain name
//! in the download folder before anything is written.

use std::path::{Path, PathBuf};

/// Added to a file's name while it downloads. Not one of
/// [`crate::awake::PARTIAL_EXTENSIONS`]: those count as a download in
/// progress, and this may be a paused one.
pub const PARTIAL: &str = "utilifydownload";
/// A file name can be 255 bytes; this leaves room for " (12)" and
/// [`PARTIAL`].
const MAX_NAME: usize = 200;

/// The link in what someone typed, with `https://` added if it has no
/// scheme. `Err` says what's wrong with it.
pub fn parse_url(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("Paste a link first".into());
    }
    if t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("A link can't have spaces in it".into());
    }
    let url = match t.split_once("://") {
        Some((scheme, rest)) => match scheme.to_ascii_lowercase().as_str() {
            s @ ("http" | "https") => format!("{s}://{rest}"),
            _ => return Err("Only http and https links work".into()),
        },
        None if t.starts_with("magnet:") => {
            return Err("Only http and https links work, not torrents".into());
        }
        None => format!("https://{t}"),
    };
    let host = host(&url);
    let plausible = host.contains('.') || host.contains(':') || host == "localhost";
    if host.is_empty() || !plausible || host.starts_with('.') || host.contains("..") {
        return Err("That doesn't look like a link".into());
    }
    Ok(url)
}

/// The host of a link, without a port or a password.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host.starts_with('[') {
        return host.split_inclusive(']').next().unwrap_or(host);
    }
    host.split(':').next().unwrap_or(host)
}

/// `%20` and friends decoded; anything malformed is left as it is.
fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if b[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            )
        {
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// The name at the end of a link's path, if it has one.
pub fn from_url(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let path = rest.split(['?', '#']).next()?;
    let last = path.split_once('/')?.1.rsplit('/').next()?;
    clean(&String::from_utf8_lossy(&percent_decode(last)))
}

/// The name in a `Content-Disposition` header. `filename*` wins over
/// `filename`, as the standard says.
pub fn from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for part in split_params(header) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                // charset'language'percent-encoded
                let mut it = value.trim_matches('"').splitn(3, '\'');
                let (charset, _, text) = (it.next()?, it.next(), it.next());
                let bytes = percent_decode(text.unwrap_or(charset));
                let text = if charset.eq_ignore_ascii_case("iso-8859-1") {
                    bytes.iter().map(|&b| b as char).collect()
                } else {
                    String::from_utf8_lossy(&bytes).into_owned()
                };
                if let Some(name) = clean(&text) {
                    return Some(name);
                }
            }
            "filename" => {
                let text = match value.strip_prefix('"') {
                    Some(v) => unescape(v.strip_suffix('"').unwrap_or(v)),
                    None => value.to_string(),
                };
                // Plenty of servers percent-encode this one too.
                let text = String::from_utf8_lossy(&percent_decode(&text)).into_owned();
                plain = clean(&text);
            }
            _ => {}
        }
    }
    plain
}

/// Splits at semicolons that aren't inside quotes.
fn split_params(s: &str) -> Vec<&str> {
    let (mut parts, mut from, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                parts.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[from..]);
    parts
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            // \" and \\ only: a Windows path keeps its backslashes.
            '\\' => match chars.next() {
                Some(n @ ('"' | '\\')) => out.push(n),
                Some(n) => out.extend(['\\', n]),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

/// `name` as a plain file name: no folders, no hidden files, nothing that
/// prints backwards or not at all. `None` if nothing is left.
pub fn clean(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = last
        .chars()
        .filter(|c| !c.is_control())
        // Marks that reorder or hide text, which make a program pass for a photo.
        .filter(|c| {
            !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        // Finder shows a colon as a slash.
        .map(|c| if c == ':' { '-' } else { c })
        .collect();
    let name = name.trim().trim_start_matches('.').trim();
    if name.is_empty() {
        return None;
    }
    let (stem, ext) = split_ext(name);
    let ext = if ext.len() > 20 { "" } else { ext };
    let stem = if ext.is_empty() { name } else { stem };
    Some(format!("{}{ext}", cut(stem, MAX_NAME - ext.len())))
}

/// At most `max` bytes of `s`, on a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim_end()
}

/// `("a", ".tar.gz")`, `("b", ".zip")`, `("c", "")`.
fn split_ext(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|&d| d > 0 && d + 1 < name.len()) else {
        return (name, "");
    };
    let dot = match name[..dot].rfind('.') {
        Some(d) if d > 0 && name[d..dot].eq_ignore_ascii_case(".tar") => d,
        _ => dot,
    };
    name.split_at(dot)
}

/// `name`, or `name (1)`, `name (2)`… until neither it nor its partial file
/// exists in `dir`.
pub fn unique(dir: &Path, name: &str) -> String {
    let (stem, ext) = split_ext(name);
    let taken = |n: &str| {
        let there = |p: PathBuf| p.symlink_metadata().is_ok();
        there(dir.join(n)) || there(partial(dir, n))
    };
    std::iter::once(name.to_string())
        .chain((1u32..).map(|i| format!("{stem} ({i}){ext}")))
        .find(|n| !taken(n))
        .unwrap_or_else(|| name.to_string())
}

/// Where `name` is written while it downloads.
pub fn partial(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.{PARTIAL}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        let ok = |s: &str| parse_url(s).unwrap();
        assert_eq!(ok(" https://a.com/x "), "https://a.com/x");
        assert_eq!(ok("HTTP://a.com"), "http://a.com");
        assert_eq!(ok("a.com/x.zip"), "https://a.com/x.zip");
        assert_eq!(ok("http://localhost:8000/x"), "http://localhost:8000/x");
        assert_eq!(ok("http://[::1]:80/x"), "http://[::1]:80/x");
        for bad in [
            "",
            "hello",
            "two words",
            "ftp://a.com/x",
            "magnet:?xt=1",
            "file:///etc/passwd",
            "https://",
            "https:///x",
            "https://a..com",
            "https://a.com/\nHost: b",
        ] {
            assert!(parse_url(bad).is_err(), "{bad:?}");
        }
        assert_eq!(host("https://me:secret@a.com:8443/x@y"), "a.com");
        assert_eq!(host("http://[::1]:80/x"), "[::1]");
    }

    #[test]
    fn names_from_links() {
        let name = |s: &str| from_url(s);
        assert_eq!(
            name("https://a.com/b/My%20File.zip?x=/y").as_deref(),
            Some("My File.zip")
        );
        assert_eq!(
            name("https://a.com/b/100%.zip").as_deref(),
            Some("100%.zip")
        );
        assert_eq!(name("https://a.com/").as_deref(), None);
        assert_eq!(name("https://a.com").as_deref(), None);
        // Encoded slashes don't get out of the folder.
        assert_eq!(
            name("https://a.com/..%2F..%2Fetc%2Fpasswd").as_deref(),
            Some("passwd")
        );
    }

    #[test]
    fn names_from_headers() {
        let name = |s: &str| from_disposition(s);
        assert_eq!(name("attachment; filename=a.zip").as_deref(), Some("a.zip"));
        assert_eq!(
            name(r#"attachment; filename="a; \"b\".zip"; size=1"#).as_deref(),
            Some("a; \"b\".zip")
        );
        assert_eq!(
            name("attachment; filename=\"x.zip\"; filename*=UTF-8''na%C3%AFve.zip").as_deref(),
            Some("naïve.zip")
        );
        assert_eq!(
            name("attachment; filename*=iso-8859-1'en'na%EFve.zip").as_deref(),
            Some("naïve.zip")
        );
        assert_eq!(
            name(r#"a; filename="C:\dir\x.exe""#).as_deref(),
            Some("x.exe")
        );
        assert_eq!(
            name(r#"a; filename="../../.zshrc""#).as_deref(),
            Some("zshrc")
        );
        assert_eq!(name(r#"a; filename="..""#), None);
        assert_eq!(name("inline"), None);
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(clean("a\u{202e}gpj.app").as_deref(), Some("agpj.app"));
        assert_eq!(clean("a\0b\n.txt").as_deref(), Some("ab.txt"));
        assert_eq!(clean("12:30.txt").as_deref(), Some("12-30.txt"));
        assert_eq!(clean(" . "), None);
        let long = clean(&format!("{}.tar.gz", "é".repeat(300))).unwrap();
        assert!(long.len() <= MAX_NAME && long.ends_with("é.tar.gz"));
        assert!(clean(&format!("a.{}", "b".repeat(400))).unwrap().len() <= MAX_NAME);
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(unique(d, "a.tar.gz"), "a.tar.gz");
        std::fs::write(d.join("a.tar.gz"), "").unwrap();
        assert_eq!(unique(d, "a.tar.gz"), "a (1).tar.gz");
        std::fs::write(partial(d, "a (1).tar.gz"), "").unwrap();
        assert_eq!(unique(d, "a.tar.gz"), "a (2).tar.gz");
        std::fs::write(d.join("README"), "").unwrap();
        assert_eq!(unique(d, "README"), "README (1)");
    }
}
