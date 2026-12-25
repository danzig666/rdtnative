// SPDX-License-Identifier: GPL-3.0-or-later
#include "blocker.hpp"

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cctype>
#include <charconv>
#include <cstring>

#include "net_rules.hpp"

namespace helper {
namespace {

using Text = std::string_view;

Text field(Text &line) {  // the next one, taken off
    const size_t tab = line.find('\t');
    const Text f = line.substr(0, tab);
    line = tab == Text::npos ? Text() : line.substr(tab + 1);
    return f;
}
Text line_at(Text s, size_t at) { return s.substr(at, s.find('\n', at) - at); }

// Calls fn with what follows the first field of each line that has `key` there, until it returns true.
template <class F>
bool each(Text s, Text key, F fn) {
    size_t lo = 0, hi = s.size();  // starts of lines (hi: or the end)
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        while (mid > lo && s[mid - 1] != '\n') --mid;
        Text line = line_at(s, mid);
        if (field(line) < key) {
            const size_t end = s.find('\n', mid);
            lo = end == Text::npos ? s.size() : end + 1;
        } else {
            hi = mid;
        }
    }
    while (lo < s.size()) {
        Text line = line_at(s, lo);
        lo += line.size() + 1;
        if (field(line) != key) return false;
        if (fn(line)) return true;
    }
    return false;
}
bool has(Text s, Text key) {
    return each(s, key, [](Text) { return true; });
}
// The host and every domain it is below.
template <class F>
bool upwards(Text host, F fn) {
    for (;;) {
        if (fn(host)) return true;
        const size_t dot = host.find('.');
        if (dot == Text::npos) return false;
        host.remove_prefix(dot + 1);
    }
}

// The part of a host its owner registered, closely enough: "bbc.co.uk", "example.com".
Text site(Text host) {
    size_t dots[3] = {Text::npos, Text::npos, Text::npos};
    int n = 0;
    for (size_t i = host.size(); i-- > 0 && n < 3;)
        if (host[i] == '.') dots[n++] = i;
    if (n < 2) return host;
    const Text second = host.substr(dots[1] + 1, dots[0] - dots[1] - 1);
    static constexpr Text kShared[] = {"ac", "co", "com", "edu", "go", "gob", "gov", "gouv", "ltd", "me", "mil", "ne", "net", "nom", "or", "org", "plc", "sch"};
    if (host.size() - dots[0] - 1 == 2 && std::find(std::begin(kShared), std::end(kShared), second) != std::end(kShared)) return n < 3 ? host : host.substr(dots[2] + 1);
    return host.substr(dots[1] + 1);
}

// "example.*" stands for example under any ending.
bool on_site(Text host, Text domain) {
    if (domain.size() > 2 && domain.substr(domain.size() - 2) == ".*") {
        const Text own = site(host), name = domain.substr(0, domain.size() - 2);
        const Text bare = host.substr(0, host.size() - own.size() + std::min(own.find('.'), own.size()));
        return under(std::string(bare), std::string(name));
    }
    return under(std::string(host), std::string(domain));
}
bool on_sites(Text sites, Text host) {
    bool any = false, in = false;
    while (!sites.empty()) {
        const size_t bar = sites.find('|');
        Text d = sites.substr(0, bar);
        sites = bar == Text::npos ? Text() : sites.substr(bar + 1);
        if (d.empty()) continue;
        if (d[0] == '~') {
            if (on_site(host, d.substr(1))) return false;
        } else {
            any = true;
            in = in || on_site(host, d);
        }
    }
    return in || !any;
}

bool separates(char c) { return !(std::isalnum(static_cast<unsigned char>(c)) || c == '_' || c == '-' || c == '.' || c == '%' || static_cast<unsigned char>(c) >= 0x80); }

// The pattern from the start of s: '*' anything, '^' a separator or the end.
bool fits(Text p, Text s, bool to_end) {
    size_t i = 0, j = 0, star = Text::npos, back = 0;
    for (;;) {
        if (i == p.size()) {
            if (!to_end || j == s.size()) return true;
        } else if (p[i] == '*') {
            star = ++i;
            back = j;
            continue;
        } else if (j < s.size() && (p[i] == '^' ? separates(s[j]) : p[i] == s[j])) {
            ++i, ++j;
            continue;
        } else if (j == s.size()) {
            return p.find_first_not_of("^*", i) == Text::npos;
        }
        if (star == Text::npos || back >= s.size()) return false;
        i = star;
        j = ++back;
    }
}
bool matches(Text p, Text flags, Text url) {
    const bool to_end = flags.find('E') != Text::npos;
    if (flags.find('S') != Text::npos) return fits(p, url, to_end);
    if (flags.find('D') != Text::npos) {
        const size_t start = url.find("://") + 3, end = std::min(url.find_first_of("/?#", start), url.size());
        for (size_t i = start; i < end; ++i)
            if ((i == start || url[i - 1] == '.') && fits(p, url.substr(i), to_end)) return true;
        return false;
    }
    for (size_t i = 0; i < url.size(); ++i)
        if ((p.empty() || p[0] == '^' || p[0] == url[i]) && fits(p, url.substr(i), to_end)) return true;
    return false;
}

unsigned type_of(lwv::RequestKind k) {  // as in blocklist.rs
    using K = lwv::RequestKind;
    switch (k) {
        case K::Script: return 1;
        case K::Image: return 2;
        case K::Xhr:
        case K::Fetch: return 8;
        case K::Frame: return 16;
        case K::Socket: return 32;
        case K::Media: return 64;
        default: return 4 | 128 | 256;  // style sheets, fonts and the rest are not told apart
    }
}

}  // namespace

Blocker::~Blocker() {
    if (data_ != nullptr) munmap(const_cast<char *>(data_), size_);
}

bool Blocker::load(const std::string &file) {
    const int fd = ::open(file.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    const off_t size = lseek(fd, 0, SEEK_END);
    void *p = size > 0 ? mmap(nullptr, static_cast<size_t>(size), PROT_READ, MAP_PRIVATE, fd, 0) : MAP_FAILED;
    close(fd);
    if (p == MAP_FAILED) return false;
    data_ = static_cast<const char *>(p);
    size_ = static_cast<size_t>(size);
    const Text all(data_, size_);
    Text head = line_at(all, 0);
    size_t at = head.size() + 1;
    bool good = head.rfind("rdtnative-blocklist-1 ", 0) == 0;
    head = head.substr(std::min(head.size(), head.find(' ') + 1));
    while (good && !head.empty()) {
        const size_t space = head.find(' ');
        const Text part = head.substr(0, space);
        head = space == Text::npos ? Text() : head.substr(space + 1);
        const size_t colon = part.find(':');
        size_t n = 0;
        good = colon != Text::npos && std::from_chars(part.data() + colon + 1, part.data() + part.size(), n).ec == std::errc() && at <= size_ && n <= size_ - at;
        if (good) sections_.emplace(part.substr(0, colon), all.substr(at, n));
        at += n;
    }
    if (good) return true;
    munmap(p, size_);
    data_ = nullptr;
    sections_.clear();
    return false;
}

Text Blocker::section(const char *name) const {
    const auto it = sections_.find(name);
    return it != sections_.end() ? it->second : Text();
}

bool Blocker::blocks(lwv::RequestKind kind, const std::string &address, const std::string &page) const {
    if (data_ == nullptr || kind == lwv::RequestKind::Document) return false;
    std::string url = address.substr(0, 2000);
    std::transform(url.begin(), url.end(), url.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    std::string host = host_of(url);
    if (host.empty()) {  // a socket's: the same server's rules
        if (url.rfind("ws", 0) != 0) return false;
        host = host_of("http" + url.substr(2));
        if (host.empty()) return false;
    }
    const std::string from = host_of(page);
    if (upwards(from, [&](Text h) { return has(section("off"), h); })) return false;
    const bool third = site(host) != site(from);
    const unsigned type = type_of(kind);

    // Its whole words: a rule is found under one of its own.
    std::vector<Text> words{Text()};
    for (size_t i = 0; i < url.size();) {
        size_t j = i;
        while (j < url.size() && std::isalnum(static_cast<unsigned char>(url[j]))) ++j;
        if (j > i) words.push_back(Text(url).substr(i, j - i));
        i = j + 1;
    }
    std::sort(words.begin(), words.end());
    words.erase(std::unique(words.begin(), words.end()), words.end());

    bool important = false;
    const auto any = [&](Text rules) {
        for (const Text w : words) {
            if (each(rules, w, [&](Text line) {
                    const Text flags = field(line);
                    unsigned types = 0;
                    const Text t = field(line);
                    std::from_chars(t.data(), t.data() + t.size(), types, 16);
                    const Text sites = field(line);
                    if ((types & type) == 0 || (flags.find('3') != Text::npos && !third) || (flags.find('1') != Text::npos && third)) return false;
                    if (!matches(line, flags, url) || !on_sites(sites, from)) return false;
                    important = flags.find('!') != Text::npos;
                    return true;
                }))
                return true;
        }
        return false;
    };
    const bool found = upwards(host, [&](Text h) { return has(section("hosts"), h) || (third && has(section("hosts3"), h)); }) || any(section("block"));
    if (!found) return false;
    return important || !any(section("allow"));
}

std::string Blocker::hiding(const std::string &url, const std::string &html, bool words_only) const {
    const std::string host = host_of(url);
    if (data_ == nullptr || host.empty()) return {};
    const auto listed = [&](const char *name) { return upwards(host, [&](Text h) { return has(section(name), h); }); };
    if (listed("off") || listed("nohide")) return {};

    std::vector<Text> found;
    std::unordered_set<Text> shown;
    // Rules for the site, for what it is below, and for its name under any ending.
    const auto of_site = [&](const char *name, auto take) {
        const auto all = [&](Text h) { return each(section(name), h, [&](Text sel) { return take(sel), false; }); };
        upwards(host, all);
        const Text own = site(host);
        const std::string any = host.substr(0, host.size() - own.size() + std::min(own.find('.'), own.size())) + ".*";
        upwards(any, [&](Text h) { return h != "*" && all(h); });
    };
    of_site("show", [&](Text sel) { shown.insert(sel); });
    if (!words_only) of_site("sites", [&](Text sel) { found.push_back(sel); });
    if (!listed("nogeneric")) {
        const Text words = section("words");
        const auto add = [&](Text sel) { return found.push_back(sel), false; };
        if (!words_only) each(words, Text(), add);
        std::unordered_set<Text> seen;
        const auto in_word = [](char c) { return std::isalnum(static_cast<unsigned char>(c)) || c == '_' || c == '-'; };
        for (size_t i = 0; i < html.size();) {
            size_t j = i;
            while (j < html.size() && in_word(html[j])) ++j;
            if (j - i >= 2 && j - i <= 80 && seen.insert(Text(html).substr(i, j - i)).second) each(words, Text(html).substr(i, j - i), add);
            i = j + 1;
        }
    }
    std::string css;
    for (const Text sel : found) {
        if (shown.count(sel) != 0) continue;
        css.append(sel);
        css += "{display:none!important}\n";  // one by one: a selector the engine does not know spoils no other
    }
    return css;
}

}  // namespace helper
