// SPDX-License-Identifier: GPL-3.0-or-later
#include "net_rules.hpp"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <cstring>

#include <lexbor/encoding/encoding.h>

namespace helper {

namespace {
bool public_v4(uint32_t a) {  // host order
    struct Net {
        uint32_t at;
        int bits;
    };
    static constexpr Net kNot[] = {{0x00000000, 8}, {0x0A000000, 8}, {0x64400000, 10}, {0x7F000000, 8}, {0xA9FE0000, 16}, {0xAC100000, 12}, {0xC0000000, 24},
                                   {0xC0000200, 24}, {0xC0586300, 24}, {0xC0A80000, 16}, {0xC6120000, 15}, {0xC6336400, 24}, {0xCB007100, 24}, {0xE0000000, 3}};
    return std::none_of(std::begin(kNot), std::end(kNot), [a](const Net &n) { return (a ^ n.at) >> (32 - n.bits) == 0; });
}
std::string lower(std::string s) {
    std::transform(s.begin(), s.end(), s.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return s;
}
}  // namespace

bool public_address(const void *p) {
    const auto *any = static_cast<const sockaddr *>(p);
    if (any->sa_family == AF_INET) {
        sockaddr_in a{};
        std::memcpy(&a, p, sizeof a);
        return public_v4(ntohl(a.sin_addr.s_addr));
    }
    if (any->sa_family != AF_INET6) return false;
    sockaddr_in6 a{};
    std::memcpy(&a, p, sizeof a);
    const uint8_t *b = a.sin6_addr.s6_addr;
    const auto v4 = [b](int at) { return static_cast<uint32_t>(b[at]) << 24 | static_cast<uint32_t>(b[at + 1]) << 16 | static_cast<uint32_t>(b[at + 2]) << 8 | b[at + 3]; };
    if ((b[0] & 0xE0) != 0x20) {
        // Only 2000::/3 is given out; 64:ff9b::/96 is IPv4 behind a translator.
        static constexpr uint8_t kNat64[12] = {0x00, 0x64, 0xFF, 0x9B};
        return std::memcmp(b, kNat64, 12) == 0 && public_v4(v4(12));
    }
    if (b[0] == 0x20 && b[1] == 0x02) return public_v4(v4(2));                                    // 6to4
    if (b[0] == 0x20 && b[1] == 0x01 && b[2] < 0x02) return false;                                // 2001::/23: Teredo, ORCHID
    return !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0x0D && b[3] == 0xB8);                       // documentation
}

std::string host_of(const std::string &url) {
    const std::string start = lower(url.substr(0, 8));
    const size_t at = start.rfind("https://", 0) == 0 ? 8 : start.rfind("http://", 0) == 0 ? 7 : 0;
    if (at == 0) return {};
    std::string host = url.substr(at, url.find_first_of("/?#\\", at) - at);
    if (const size_t user = host.rfind('@'); user != std::string::npos) host.erase(0, user + 1);
    if (!host.empty() && host[0] != '[') host = host.substr(0, host.find(':'));
    while (!host.empty() && host.back() == '.') host.pop_back();
    return lower(host);
}

bool under(const std::string &host, const std::string &domain) {
    if (host.size() == domain.size()) return host == domain;
    return host.size() > domain.size() && host.compare(host.size() - domain.size(), domain.size(), domain) == 0 && host[host.size() - domain.size() - 1] == '.';
}

bool ad_host(const std::string &host) {
    static const char *const kHosts[] = {
        "2mdn.net", "3lift.com", "adform.net", "adnxs.com", "adsafeprotected.com", "adservice.google.com", "adsrvr.org", "amazon-adsystem.com",
        "app-measurement.com", "bat.bing.com", "bidswitch.net", "bluekai.com", "casalemedia.com", "chartbeat.com", "chartbeat.net", "clarity.ms",
        "confiant-integrations.net", "connect.facebook.net", "criteo.com", "criteo.net", "demdex.net", "doubleclick.net", "doubleverify.com", "everesttech.net",
        "flashtalking.com", "google-analytics.com", "googleadservices.com", "googlesyndication.com", "googletagmanager.com", "googletagservices.com",
        "gemius.pl", "hotjar.com", "id5-sync.com", "imrworldwide.com", "indexww.com", "krxd.net", "mathtag.com", "media.net", "moatads.com", "mxpnl.com",
        "nr-data.net", "omtrdc.net", "openx.net", "optimizely.com", "outbrain.com", "permutive.com", "pubmatic.com", "quantserve.com", "rubiconproject.com",
        "scorecardresearch.com", "segment.com", "segment.io", "sharethrough.com", "smartadserver.com", "taboola.com", "teads.tv", "tiqcdn.com", "yieldmo.com",
        "adocean.pl", "zemanta.com"};
    return std::any_of(std::begin(kHosts), std::end(kHosts), [&](const char *d) { return under(host, d); });
}

bool elsewhere(const std::string &url) {
    const std::string host = host_of(url);
    if (host.empty()) return true;  // mailto:, intent: and the like
    for (const char *d : {"reddit.com", "redd.it", "youtube.com", "youtu.be", "gfycat.com", "redgifs.com", "streamable.com", "twitch.tv", "vimeo.com", "tiktok.com", "giphy.com"})
        if (under(host, d)) return true;
    const size_t from = url.find('/', url.find("://") + 3);
    if (from == std::string::npos) return false;
    const std::string path = lower(url.substr(from, url.find_first_of("?#", from) - from));
    for (const char *e : {".gifv", ".mp4", ".webm", ".mov", ".m3u8", ".mp3", ".ogg", ".pdf", ".zip", ".apk", ".exe", ".dmg", ".ipk"})
        if (path.size() > std::strlen(e) && path.compare(path.size() - std::strlen(e), std::string::npos, e) == 0) return true;
    return false;
}

void to_utf8(const std::string &content_type, std::string &body) {
    std::string name;
    const auto named = [](const std::string &s) {
        const size_t at = s.find("charset=");
        if (at == std::string::npos) return std::string();
        size_t from = s.find_first_not_of(" \"'", at + 8);
        if (from == std::string::npos) return std::string();
        return s.substr(from, s.find_first_of(" \"';>/", from) - from);
    };
    if (body.compare(0, 3, "\xEF\xBB\xBF") == 0) {
        body.erase(0, 3);
        return;
    }
    if (body.compare(0, 2, "\xFF\xFE") == 0) name = "utf-16le";
    else if (body.compare(0, 2, "\xFE\xFF") == 0) name = "utf-16be";
    else if ((name = named(lower(content_type))).empty()) name = named(lower(body.substr(0, 4096)));
    if (name.empty()) return;
    const lxb_encoding_data_t *from = lxb_encoding_data_by_pre_name(reinterpret_cast<const lxb_char_t *>(name.data()), name.size());
    if (from == nullptr || from->encoding == LXB_ENCODING_UTF_8) return;
    lxb_encoding_decode_t state;
    if (lxb_encoding_decode_init_single(&state, from) != LXB_STATUS_OK) return;
    std::string out;
    out.reserve(body.size() + body.size() / 8);
    const auto *at = reinterpret_cast<const lxb_char_t *>(body.data()), *end = at + body.size();
    while (at < end) {
        lxb_codepoint_t c = from->decode_single(&state, &at, end);
        if (c == LXB_ENCODING_DECODE_CONTINUE) break;
        if (c > 0x10FFFF) c = 0xFFFD;
        if (c == 0xFEFF && out.empty()) continue;
        if (c < 0x80) out += static_cast<char>(c);
        else if (c < 0x800) out += static_cast<char>(0xC0 | c >> 6), out += static_cast<char>(0x80 | (c & 63));
        else if (c < 0x10000) out += static_cast<char>(0xE0 | c >> 12), out += static_cast<char>(0x80 | (c >> 6 & 63)), out += static_cast<char>(0x80 | (c & 63));
        else out += static_cast<char>(0xF0 | c >> 18), out += static_cast<char>(0x80 | (c >> 12 & 63)), out += static_cast<char>(0x80 | (c >> 6 & 63)), out += static_cast<char>(0x80 | (c & 63));
    }
    body = std::move(out);
}

}  // namespace helper
