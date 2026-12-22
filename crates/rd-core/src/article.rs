//! Reader mode for web links: fetch only the page the user opened (never its pictures, scripts or
//! styles), keep its article as plain text blocks and the links in it.
use anyhow::{anyhow, ensure, Result};
use dom_query::{Document, NodeRef};
use dom_smoothie::{Config, Readability};
use reqwest::{blocking::Client, Url};
use std::{
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    time::Duration,
};

const LIMIT: usize = 2 * 1024 * 1024;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Body,
    Heading,
    Quote,
    Code,
    Bullet,
}
#[derive(Clone, Debug)]
pub struct Article {
    pub title: String,
    pub url: String,
    pub parts: Vec<(Kind, String)>,
    pub links: Vec<(String, String)>,
    pub minutes: usize,
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || a == 100 && (64..128).contains(&b)
                || a == 198 && (18..=19).contains(&b)
                || a == 192 && (b == 0 && c == 0 || b == 88 && c == 99))
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
        }
    }
}
fn checked(raw: &str) -> Result<Url> {
    let u = Url::parse(raw)?;
    ensure!(
        matches!(u.scheme(), "http" | "https")
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none(),
        "unsupported address"
    );
    Ok(u)
}
fn fetch(raw: &str) -> Result<(String, String)> {
    let mut url = checked(raw)?;
    for _ in 0..5 {
        let name = url.host_str().ok_or_else(|| anyhow!("no host"))?;
        let host = name.trim_matches(&['[', ']'][..]);
        let port = url.port_or_known_default().unwrap();
        let addrs: Vec<_> = (host, port).to_socket_addrs()?.collect();
        ensure!(
            !addrs.is_empty() && addrs.iter().all(|a| public(a.ip())),
            "non-public address"
        );
        // Pin the validated answers for this request, then recheck each redirect.
        let c = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(5))
            .resolve_to_addrs(host, &addrs)
            .user_agent(concat!("rdtnative/", env!("CARGO_PKG_VERSION"), " (LG webOS; article reader)"))
            .build()?;
        let res = c
            .get(url.clone())
            .header("Accept", "text/html, application/xhtml+xml, text/plain")
            .send()?
            .error_for_status()?;
        if res.status().is_redirection() {
            let target = url.join(
                res.headers()
                    .get("location")
                    .ok_or_else(|| anyhow!("missing redirect"))?
                    .to_str()?,
            )?;
            ensure!(
                url.scheme() != "https" || target.scheme() == "https",
                "insecure redirect"
            );
            url = checked(target.as_str())?;
            continue;
        }
        let ty = res
            .headers()
            .get("content-type")
            .and_then(|s| s.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mime = ty.split(';').next().unwrap_or("").trim();
        ensure!(
            matches!(mime, "text/html" | "application/xhtml+xml" | "text/plain"),
            "unsupported document"
        );
        ensure!(
            res.content_length().unwrap_or(0) <= LIMIT as u64,
            "large document"
        );
        let mut bytes = Vec::new();
        res.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= LIMIT, "large document");
        let charset = ty
            .split_once("charset=")
            .and_then(|(_, v)| {
                encoding_rs::Encoding::for_label(
                    v.split(';').next()?.trim().trim_matches('"').as_bytes(),
                )
            })
            .or_else(|| meta_charset(&bytes))
            .unwrap_or(encoding_rs::UTF_8);
        let text = charset.decode(&bytes).0;
        let body = if mime == "text/plain" {
            format!(
                "<article><pre>{}</pre></article>",
                html_escape::encode_text(&text)
            )
        } else {
            text.into_owned()
        };
        return Ok((url.to_string(), body));
    }
    Err(anyhow!("too many redirects"))
}
fn clean(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn flush(a: &mut Article, buf: &mut String, k: Kind) {
    let s = clean(buf);
    buf.clear();
    if s.is_empty() || s.eq_ignore_ascii_case(&a.title) {
        return;
    }
    a.parts.push((k, s))
}
fn walk(n: NodeRef<'_>, a: &mut Article, buf: &mut String, k: Kind, depth: usize) {
    if depth > 80 || a.parts.len() >= 4000 {
        return;
    }
    if n.is_text() {
        buf.push_str(&n.text());
        return;
    }
    let tag = n.node_name().unwrap_or_default();
    let name: &str = tag.as_ref();
    let kind = match name {
        "nav" | "header" | "footer" | "aside" | "script" | "style" | "form" | "button"
        | "noscript" | "iframe" | "svg" | "figure" | "picture" | "img" | "video" | "audio"
        | "template" => return,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Kind::Heading,
        "li" => Kind::Bullet,
        "blockquote" => Kind::Quote,
        "pre" => {
            flush(a, buf, k);
            a.parts.push((Kind::Code, n.text().trim_end().to_string()));
            return;
        }
        "a" => {
            if a.links.len() < 100 {
                if let Some(href) = n.attr("href") {
                    if let Ok(url) = Url::parse(&a.url).and_then(|base| base.join(&href)) {
                        let label = clean(&n.text());
                        if !label.is_empty()
                            && checked(url.as_str()).is_ok()
                            && url.as_str().split('#').next() != a.url.split('#').next()
                            && !a.links.iter().any(|(_, v)| v == url.as_str())
                        {
                            a.links.push((label, url.to_string()))
                        }
                    }
                }
            }
            k
        }
        "td" | "th" => {
            buf.push(' ');
            k
        }
        _ => k,
    };
    let boundary = kind != k
        || matches!(
            name,
            "p" | "div" | "section" | "article" | "br" | "hr" | "li" | "tr" | "dt" | "dd"
        );
    if boundary {
        flush(a, buf, k)
    }
    for child in n.children_it(false) {
        walk(child, a, buf, kind, depth + 1)
    }
    if boundary {
        flush(a, buf, kind)
    }
}
fn parse(html: &str, url: &str, title: &str, post: bool) -> Result<Article> {
    let doc = Document::from(html);
    ensure!(
        doc.root().descendants_it().take(35001).count() <= 35000,
        "complex document"
    );
    doc.select("nav,aside,footer,body > header,form,dialog,script,style,noscript,iframe,button,svg,template,[hidden],[aria-hidden=true],[role=navigation],[role=banner],[role=contentinfo],.sidebar,.menu,.newsletter,.advertisement,.cookie-banner,.social-share,.related-posts,.comments,#comments").remove();
    let (doc, headline) = if post {
        (doc, title.to_string())
    } else {
        let mut reader = Readability::with_document(
            doc,
            Some(url),
            Some(Config {
                max_elements_to_parse: 35000,
                ..Default::default()
            }),
        )?;
        let article = reader.parse()?;
        let headline = clean(&article.title);
        (
            Document::from(article.content.as_ref() as &str),
            if title.is_empty() {
                headline
            } else {
                title.to_string()
            },
        )
    };
    let mut a = Article {
        title: headline,
        url: url.to_string(),
        parts: vec![],
        links: vec![],
        minutes: 0,
    };
    let mut buf = String::new();
    walk(doc.root(), &mut a, &mut buf, Kind::Body, 0);
    flush(&mut a, &mut buf, Kind::Body);
    let words = a
        .parts
        .iter()
        .map(|(_, s)| s.split_whitespace().count())
        .sum::<usize>();
    let chars = a
        .parts
        .iter()
        .filter(|(k, _)| *k != Kind::Heading)
        .map(|(_, s)| s.chars().count())
        .sum::<usize>();
    ensure!(chars > 0 && (post || chars >= 140), "no article");
    let start = a
        .parts
        .iter()
        .take(3)
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    ensure!(
        post || ![
            "enable javascript to",
            "verify you are human",
            "checking your browser",
            "just a moment...",
            "please enable cookies"
        ]
        .iter()
        .any(|m| start.contains(m)),
        "interstitial"
    );
    a.minutes = words.div_ceil(220).max(1);
    Ok(a)
}
/// A link worth trying in reader mode: a web page, not a picture, a video, a file or a site
/// that only plays media.
pub fn readable(url: &str) -> bool {
    let Ok(u) = checked(url) else { return false };
    let host = u.host_str().unwrap_or("").trim_start_matches("www.").to_ascii_lowercase();
    const MEDIA_HOSTS: &[&str] = &[
        "reddit.com", "redd.it", "youtube.com", "youtu.be", "imgur.com", "gfycat.com", "redgifs.com",
        "streamable.com", "twitch.tv", "vimeo.com", "tiktok.com", "instagram.com", "giphy.com",
    ];
    if MEDIA_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))) {
        return false;
    }
    let path = u.path().to_ascii_lowercase();
    const FILES: &[&str] = &[
        ".jpg", ".jpeg", ".png", ".gif", ".gifv", ".webp", ".avif", ".svg", ".mp4", ".webm", ".mov",
        ".m3u8", ".mp3", ".ogg", ".pdf", ".zip", ".apk", ".exe", ".dmg", ".ipk",
    ];
    !FILES.iter().any(|e| path.ends_with(e))
}

/// Fetches `url` and keeps its article (blocking: call it on a worker).
pub fn load(url: &str, title: &str, post: Option<&str>) -> Result<Article> {
    if let Some(html) = post {
        return parse(html, url, title, true);
    }
    let (url, html) = fetch(url)?;
    parse(&html, &url, title, false)
}
/// The encoding a page names in its own `<meta charset>` (or http-equiv) tag.
fn meta_charset(html: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let head = String::from_utf8_lossy(&html[..html.len().min(2048)]).to_ascii_lowercase();
    let v = head.split_once("charset=")?.1.trim_start_matches(['"', '\'', ' ']);
    let end = v.find(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c))).unwrap_or(v.len());
    encoding_rs::Encoding::for_label(&v.as_bytes()[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn charset_from_the_page() {
        let name = |h: &str| super::meta_charset(h.as_bytes()).map(|e| e.name());
        assert_eq!(name("<head><meta charset=\"ISO-8859-2\">"), Some("ISO-8859-2"));
        assert_eq!(name("<meta http-equiv='Content-Type' content='text/html; charset=windows-1251'>"), Some("windows-1251"));
        assert_eq!(name("<head><title>x</title>"), None);
    }

    #[test]
    fn extract() {
        let html = r#"<html><body><header>Brand</header><nav>Menu</nav><main><article><h1>A story</h1><p>This is the first paragraph, and it has a link to <a href="/more">further reading</a>. It contains useful information for anyone interested in the subject.</p><aside>Promotion</aside><h2>Second part</h2><p>Here is the second paragraph, with more detail and another sentence to keep.</p><pre>let n = 2;</pre></article></main><footer>Footer</footer></body></html>"#;
        let a = parse(html, "https://example.org/test", "A story", false).unwrap();
        let s = format!("{:?}", a.parts);
        for bad in ["Brand", "Menu", "Promotion", "Footer"] {
            assert!(!s.contains(bad))
        }
        assert!(
            s.contains("first paragraph") && s.contains("Second part") && s.contains("let n = 2;")
        );
        assert_eq!(a.links[0].1, "https://example.org/more")
    }
    #[test]
    fn readable_links() {
        assert!(readable("https://www.example.org/news/story.html"));
        assert!(readable("http://blog.example.com/"));
        for no in [
            "https://i.redd.it/x.jpg",
            "https://www.reddit.com/r/rust/",
            "https://youtu.be/abc",
            "https://m.youtube.com/watch?v=abc",
            "https://example.org/paper.PDF",
            "https://example.org/a.png",
            "ftp://example.org/",
            "https://user:pw@example.org/",
        ] {
            assert!(!readable(no), "{no}");
        }
    }
    #[test]
    fn blocked() {
        assert!(!public(std::net::Ipv4Addr::LOCALHOST.into()));
        assert!(!public(std::net::Ipv6Addr::LOCALHOST.into()));
        assert!(checked("file:///etc/hosts").is_err());
        assert!(parse("<nav>Menu</nav>", "https://example.org", "test", false).is_err())
    }
    #[test]
    #[ignore]
    fn live_article() {
        let a = load(
            "https://www.paulgraham.com/avg.html",
            "Beating the Averages",
            None,
        )
        .unwrap();
        assert!(a.minutes > 4 && a.parts.len() > 10);
        println!("{} blocks, {} links", a.parts.len(), a.links.len())
    }
}
