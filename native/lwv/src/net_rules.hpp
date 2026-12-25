// SPDX-License-Identifier: GPL-3.0-or-later
// What pages may reach, and what is not opened as a page.
#pragma once

#include <string>

namespace helper {

// Whether a struct sockaddr is on the public internet: not this device, not the home network.
bool public_address(const void *sockaddr);
// The host of an http(s) URL in lower case; "" for other URLs.
std::string host_of(const std::string &url);
bool under(const std::string &host, const std::string &domain);  // the domain itself or below it
// Advertising and tracking servers: pages work without them, and they are most of what a TV would spend on one.
bool ad_host(const std::string &host);
// Addresses the app has its own place for (Reddit, videos, files): the rule of rd_core::article::readable.
bool elsewhere(const std::string &url);
// A document in UTF-8, from the encoding its Content-Type, byte order mark or <meta> names.
void to_utf8(const std::string &content_type, std::string &body);

}  // namespace helper
