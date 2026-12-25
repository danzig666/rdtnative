//! Compiles ad filter lists (EasyList, EasyPrivacy, the EasyList Cookie List: Adblock Plus syntax) into one file the page viewer
//! searches as it is, without reading it in: a page starts a process of its own, so there is no time to
//! parse lists on the TV (`native/lwv/src/blocker.cpp` has the other half).
//!
//! The first line names the sections and their lengths, the sections follow. Each is lines sorted by
//! their first field, fields separated by tabs:
//!
//! - `hosts`, `hosts3`: servers nothing (nothing from another site) is loaded from
//! - `block`, `allow`: token, flags, types (hex), sites, pattern
//! - `words`: a class, id or other word a document has, and a selector of what to hide then ("" always)
//! - `sites`, `show`: site, selector to hide there, or not to
//! - `nogeneric`, `nohide`, `off`: sites without the `words` rules, without any hiding, without blocking

use std::collections::{BTreeMap, BTreeSet, HashMap};

const SCRIPT: u32 = 1;
const IMAGE: u32 = 2;
const STYLE: u32 = 4;
const XHR: u32 = 8;
const FRAME: u32 = 16;
const SOCKET: u32 = 32;
const MEDIA: u32 = 64;
const FONT: u32 = 128;
const OTHER: u32 = 256;
const ALL: u32 = 511;

struct Net {
    allow: bool,
    flags: String,
    types: u32,
    sites: String,
    pattern: String,
}

#[derive(Default)]
struct Lists {
    net: Vec<Net>,
    sections: BTreeMap<&'static str, BTreeSet<String>>,
}

impl Lists {
    fn add(&mut self, section: &'static str, line: String) {
        self.sections.entry(section).or_default().insert(line);
    }
}

fn is_host(s: &str) -> bool {
    s.contains('.') && !s.starts_with('.') && !s.ends_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

/// The first word a document must have for `selector` to match anything; "" when that cannot be told.
fn word_of(selector: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    // Several selectors, escapes, or a part that says what must not be there (outside quotes).
    if selector.split('"').step_by(2).any(|x| x.contains([',', '\\', ':'])) {
        return String::new();
    }
    if let Some(at) = selector.find('[') {
        if let Some(name) = selector[..at].split(['.', '#']).nth(1) {
            return name.chars().take_while(|c| word(*c)).collect();
        }
        // The longest whole word of a quoted value.
        let Some(quoted) = selector[at..].split('"').nth(1) else { return String::new() };
        let mut best = "";
        let mut from = None;
        for (i, c) in quoted.char_indices() {
            if word(c) {
                from = from.or(Some(i));
            } else if let Some(f) = from.take() {
                if f > 0 && i - f > best.len() {
                    best = &quoted[f..i];
                }
            }
        }
        return if best.len() >= 3 { best.to_string() } else { String::new() };
    }
    match selector.split(['.', '#']).nth(1) {
        Some(rest) => rest.chars().take_while(|c| word(*c)).collect(),
        None => String::new(),
    }
}

fn hiding(l: &mut Lists, sites: &str, selector: &str, show: bool) {
    // Not CSS: other blockers' own additions.
    if selector.is_empty() || selector.contains(['{', '}', '\t', '<']) || [":-abp-", ":has-text", ":style(", ":remove(", ":upward(", ":xpath(", ":matches-", ":contains(", "+js("].iter().any(|x| selector.contains(x)) {
        return;
    }
    let (hide, unhide) = if show { ("show", "sites") } else { ("sites", "show") };
    let mut only_not = true;
    for s in sites.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match s.strip_prefix('~') {
            Some(not) => l.add(unhide, format!("{}\t{selector}", not.to_lowercase())),
            None => {
                only_not = false;
                l.add(hide, format!("{}\t{selector}", s.to_lowercase()));
            }
        }
    }
    if only_not {
        if show {
            l.add("shown", selector.to_string());
        } else {
            l.add("words", format!("{}\t{selector}", word_of(selector)));
        }
    }
}

fn network(l: &mut Lists, line: &str) {
    let (allow, rule) = line.strip_prefix("@@").map_or((false, line), |r| (true, r));
    // A regular expression.
    if rule.starts_with('/') && (rule.ends_with('/') || rule.contains("/$")) && rule.contains(['\\', '(', '[']) {
        return;
    }
    let (pattern, options) = match rule.rfind('$') {
        Some(i) if rule[i + 1..].starts_with(|c: char| c.is_ascii_lowercase() || c == '~') && !rule[i + 1..].contains('/') => (&rule[..i], &rule[i + 1..]),
        _ => (rule, ""),
    };
    let (mut yes, mut no, mut named) = (0, 0, false);
    let (mut flags, mut sites) = (String::new(), String::new());
    let mut hosts_only = None;
    for o in options.split(',').filter(|o| !o.is_empty()) {
        let (not, name) = o.strip_prefix('~').map_or((false, o), |n| (true, n));
        let (name, value) = name.split_once('=').unwrap_or((name, ""));
        let kind = match name {
            "script" => SCRIPT,
            "image" => IMAGE,
            "stylesheet" | "css" => STYLE,
            "xmlhttprequest" | "xhr" => XHR,
            "subdocument" | "frame" => FRAME,
            "websocket" => SOCKET,
            "media" => MEDIA,
            "font" => FONT,
            "other" | "object" | "ping" => OTHER,
            // No windows open here, and the page itself is what the user asked for.
            "popup" | "document" | "doc" | "webrtc" => {
                named |= !not;
                if allow && !not && name.starts_with("doc") {
                    hosts_only = Some("off");
                }
                continue;
            }
            "third-party" | "3p" => {
                flags.push(if not { '1' } else { '3' });
                continue;
            }
            "first-party" | "1p" => {
                flags.push(if not { '3' } else { '1' });
                continue;
            }
            "important" => {
                flags.push('!');
                continue;
            }
            // (What would be put in its place is not: the request is just not made.)
            "match-case" | "redirect" => continue,
            "domain" | "from" => {
                sites = value.to_lowercase();
                continue;
            }
            "generichide" | "ghide" if allow => {
                hosts_only = Some("nogeneric");
                continue;
            }
            "elemhide" | "ehide" if allow => {
                hosts_only = Some("nohide");
                continue;
            }
            _ => return,
        };
        if not {
            no |= kind;
        } else {
            named = true;
            yes |= kind;
        }
    }
    let host = pattern.strip_prefix("||").map(|p| p.trim_end_matches(['^', '|', '*'])).filter(|h| is_host(h)).map(str::to_lowercase);
    if let Some(section) = hosts_only {
        if let Some(h) = host {
            l.add(section, h);
        }
        return;
    }
    let types = if named { yes } else { ALL } & !no;
    if types == 0 {
        return;
    }
    if let (Some(h), false, ALL, true, true) = (&host, allow, types, sites.is_empty(), pattern.ends_with('^')) {
        if flags.is_empty() || flags == "3" {
            l.add(if flags.is_empty() { "hosts" } else { "hosts3" }, h.clone());
            return;
        }
    }
    let mut p = pattern;
    if let Some(r) = p.strip_prefix("||") {
        flags.push('D');
        p = r;
    } else if let Some(r) = p.strip_prefix('|') {
        flags.push('S');
        p = r;
    }
    if let Some(r) = p.strip_suffix('|') {
        flags.push('E');
        p = r;
    }
    let p = p.trim_matches('*');
    if p.contains('\t') || (p.len() < 3 && sites.is_empty()) {
        return;
    }
    l.net.push(Net { allow, flags, types, sites, pattern: p.to_lowercase() });
}

/// The whole words of a pattern: an address it matches has them as whole words too.
fn tokens(n: &Net) -> Vec<&str> {
    let p = n.pattern.as_str();
    let b = p.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let from = i;
        while i < b.len() && b[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let starts = if from == 0 { n.flags.contains(['D', 'S']) } else { b[from - 1] != b'*' };
        let ends = if i == b.len() { n.flags.contains('E') } else { b[i] != b'*' };
        if starts && ends && !["http", "https", "www", "com"].contains(&&p[from..i]) {
            out.push(&p[from..i]);
        }
    }
    out
}

/// Without the servers that are below another one of the list.
fn topmost(hosts: &BTreeSet<String>, also: &BTreeSet<String>) -> BTreeSet<String> {
    let above = |h: &str| h.match_indices('.').any(|(i, _)| hosts.contains(&h[i + 1..]) || also.contains(&h[i + 1..]));
    hosts.iter().filter(|h| !above(h) && !also.contains(*h)).cloned().collect()
}

/// `always`: selectors hidden whether or not the markup has them.
pub fn compile(lists: &[&str], always: &[&str]) -> Vec<u8> {
    let mut l = Lists::default();
    for selector in always {
        l.add("words", format!("\t{selector}"));
    }
    for line in lists.iter().flat_map(|t| t.lines()).map(str::trim) {
        if line.is_empty() || line.starts_with(['!', '[']) {
            continue;
        }
        if let Some((sites, selector)) = line.split_once("#@#") {
            hiding(&mut l, sites, selector, true);
        } else if let Some((sites, selector)) = line.split_once("##") {
            hiding(&mut l, sites, selector, false);
        } else if !["#?#", "#$#", "#@?#", "#@$#", "#%#"].iter().any(|x| line.contains(x)) {
            network(&mut l, line);
        }
    }
    let empty = BTreeSet::new();
    let hosts = topmost(l.sections.get("hosts").unwrap_or(&empty), &empty);
    let hosts3 = topmost(l.sections.get("hosts3").unwrap_or(&empty), &hosts);
    // Selectors shown again everywhere are not there at all.
    let shown = l.sections.remove("shown").unwrap_or_default();
    if let Some(words) = l.sections.get_mut("words") {
        words.retain(|w| !shown.contains(w.split_once('\t').map_or("", |x| x.1)));
    }
    l.sections.insert("hosts", hosts);
    l.sections.insert("hosts3", hosts3);

    // Each rule goes under the word of it that the fewest rules have.
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for t in l.net.iter().flat_map(tokens) {
        *seen.entry(t).or_default() += 1;
    }
    let (mut block, mut allow) = (BTreeSet::new(), BTreeSet::new());
    for n in &l.net {
        let token = tokens(n).into_iter().min_by_key(|t| (seen[t], std::cmp::Reverse(t.len()))).unwrap_or("");
        let line = format!("{token}\t{}\t{:x}\t{}\t{}", n.flags, n.types, n.sites, n.pattern);
        if n.allow { &mut allow } else { &mut block }.insert(line);
    }
    l.sections.insert("block", block);
    l.sections.insert("allow", allow);

    let (mut head, mut body) = (String::from("rdtnative-blocklist-1"), String::new());
    for (name, lines) in &l.sections {
        // Sorted by the first field alone, as it is searched by it.
        let mut lines: Vec<&String> = lines.iter().collect();
        lines.sort_by_key(|x| x.split('\t').next().unwrap_or("").as_bytes());
        let from = body.len();
        for x in lines {
            body.push_str(x);
            body.push('\n');
        }
        head.push_str(&format!(" {name}:{}", body.len() - from));
    }
    head.push('\n');
    (head + &body).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(out: &[u8], name: &str) -> Vec<String> {
        let text = std::str::from_utf8(out).unwrap();
        let (head, mut body) = text.split_once('\n').unwrap();
        for part in head.split(' ').skip(1) {
            let (n, len) = part.split_once(':').unwrap();
            let (here, rest) = body.split_at(len.parse().unwrap());
            if n == name {
                return here.lines().map(str::to_string).collect();
            }
            body = rest;
        }
        Vec::new()
    }

    #[test]
    fn servers_and_patterns() {
        let out = compile(&["[Adblock Plus 2.0]\n! note\n||ads.example^\n||x.ads.example^\n||track.example^$third-party\n||pop.example^$popup\n-banner-ad.$image,domain=a.com|~b.a.com\n@@||ads.example/ok.js$script\n/^https?:\\/\\/x/$script\n||odd.example^$csp=x\n@@||shop.example^$generichide\n"], &[]);
        assert_eq!(section(&out, "hosts"), ["ads.example"]);
        assert_eq!(section(&out, "hosts3"), ["track.example"]);
        assert_eq!(section(&out, "block"), ["banner\t\t2\ta.com|~b.a.com\t-banner-ad."]);
        assert_eq!(section(&out, "allow"), ["example\tD\t1\t\tads.example/ok.js"]);
        assert_eq!(section(&out, "nogeneric"), ["shop.example"]);
    }

    #[test]
    fn hiding_rules() {
        let out = compile(&["##.ad-box\n###top_ad\n##.shown\n#@#.shown\n##a[href^=\"https://go.adsite.com/\"]\n##div[id^=\"google_ads\"]\na.com,~b.a.com##.promo\n~c.com##.ad.big\na.com#?#.x:-abp-has(b)\nd.com#@#.ad-box\n"], &["#consent"]);
        assert_eq!(section(&out, "words"), ["\t#consent", "\tdiv[id^=\"google_ads\"]", "ad\t.ad.big", "ad-box\t.ad-box", "adsite\ta[href^=\"https://go.adsite.com/\"]", "top_ad\t#top_ad"]);
        assert_eq!(section(&out, "sites"), ["a.com\t.promo"]);
        assert_eq!(section(&out, "show"), ["b.a.com\t.promo", "c.com\t.ad.big", "d.com\t.ad-box"]);
    }

    #[test]
    fn words_a_document_must_have() {
        for (s, w) in [(".a-b > .c", "a-b"), ("div.x", "x"), ("[data-ad]", ""), (".a:not(.b)", ""), (".a, .b", ""), ("iframe", ""), (".q[style]", "q")] {
            assert_eq!(word_of(s), w, "{s}");
        }
    }
}
