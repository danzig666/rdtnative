// SPDX-License-Identifier: GPL-3.0-or-later
// The ad blocker: which requests of a page are not made, and what of it is hidden, by the lists that
// xtask/src/blocklist.rs compiled (the file's format is there). The file is searched where it is mapped, so
// starting costs nothing.
#pragma once

#include <map>
#include <string>
#include <string_view>
#include <unordered_set>
#include <vector>

#include "lightwebview.hpp"

namespace helper {

class Blocker {
 public:
    Blocker() = default;
    ~Blocker();
    Blocker(const Blocker &) = delete;
    Blocker &operator=(const Blocker &) = delete;

    bool load(const std::string &file);  // false: not there, nothing is blocked by it
    bool loaded() const { return data_ != nullptr; }
    // A request of a document at `page` for `url`.
    bool blocks(lwv::RequestKind kind, const std::string &url, const std::string &page) const;
    // The style sheet that hides the ads of the document at `url`, for `html` its markup ("": only what the lists
    // have for the site, and what needs no markup to tell).
    std::string hiding(const std::string &url, const std::string &html) const { return hiding(url, html, false); }
    // Only what the words in `words` (classes and ids that came later) add to that.
    std::string hiding_more(const std::string &url, const std::string &words) const { return hiding(url, words, true); }

 private:
    std::string hiding(const std::string &url, const std::string &html, bool words_only) const;
    std::string_view section(const char *name) const;
    const char *data_ = nullptr;
    size_t size_ = 0;
    std::map<std::string, std::string_view, std::less<>> sections_;
};

}  // namespace helper
