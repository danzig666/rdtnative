// SPDX-License-Identifier: GPL-3.0-or-later
// The family names and the rule for wide characters follow Lightwebview's webview/src/webview.cpp
// (GPL-3.0-or-later).
#include "text.hpp"

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>

#define STBTT_STATIC
#define STB_TRUETYPE_IMPLEMENTATION
#include "stb_truetype.h"

namespace helper {

namespace {
constexpr int kSans = 0, kSerif = 4, kMono = 8, kBundled = 12;
constexpr size_t kMostCached = 60000;

// The next character of a UTF-8 text; U+FFFD for what is not one.
char32_t next(std::string_view s, size_t &at) {
    const auto b = [&](size_t i) { return i < s.size() ? static_cast<unsigned char>(s[i]) : 0u; };
    const unsigned c = b(at);
    const int more = c < 0x80 ? 0 : (c & 0xE0) == 0xC0 ? 1 : (c & 0xF0) == 0xE0 ? 2 : (c & 0xF8) == 0xF0 ? 3 : -1;
    ++at;
    if (more == 0) return c;
    if (more < 0) return 0xFFFD;
    char32_t v = c & (0x3Fu >> more);
    for (int i = 0; i < more; ++i) {
        if ((b(at) & 0xC0) != 0x80) return 0xFFFD;
        v = v << 6 | (b(at++) & 0x3F);
    }
    return v > 0x10FFFF || (v >= 0xD800 && v < 0xE000) ? 0xFFFD : v;
}

// Takes no room and is not drawn: controls, joiners, direction marks, variation selectors, skin tones.
bool unseen(char32_t c) {
    return c < 0x20 || (c >= 0x7F && c < 0xA0) || c == 0xAD || (c >= 0x200B && c <= 0x200F) || (c >= 0x202A && c <= 0x202E) ||
           (c >= 0x2060 && c <= 0x206F) || (c >= 0xFE00 && c <= 0xFE0F) || c == 0xFEFF || (c >= 0x1F3FB && c <= 0x1F3FF) || c >= 0xE0000;
}

int family_of(const std::string &n) {
    for (const char *s : {"sans-serif", "arial", "helvetica", "liberation sans", "system-ui", "ui-sans-serif", "-apple-system", "blinkmacsystemfont",
                          "ui-rounded", "cursive", "fantasy"})
        if (n == s) return kSans;
    for (const char *s : {"monospace", "courier", "courier new", "liberation mono", "ui-monospace"})
        if (n == s) return kMono;
    for (const char *s : {"serif", "times", "times new roman", "liberation serif", "ui-serif"})
        if (n == s) return kSerif;
    return -1;
}
}  // namespace

struct Face {
    stbtt_fontinfo info{};
    float em = 0;  // of a font unit, for a size of 1
    const unsigned char *map = nullptr;
    size_t map_size = 0;
    std::shared_ptr<const std::vector<uint8_t>> bytes;
    std::unordered_map<int, float> advances;
    ~Face() {
        if (map != nullptr) munmap(const_cast<unsigned char *>(map), map_size);
    }
    bool start(const unsigned char *data) {
        const int at = stbtt_GetFontOffsetForIndex(data, 0);
        if (at < 0 || !stbtt_InitFont(&info, data, at)) return false;
        em = stbtt_ScaleForMappingEmToPixels(&info, 1);
        return em > 0 && std::isfinite(em);
    }
};

static std::unique_ptr<Face> from_file(const std::string &path) {
    const int fd = ::open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) return nullptr;
    struct stat st {};
    void *p = MAP_FAILED;
    if (fstat(fd, &st) == 0 && st.st_size > 12) p = mmap(nullptr, static_cast<size_t>(st.st_size), PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);
    if (p == MAP_FAILED) return nullptr;
    auto f = std::make_unique<Face>();
    f->map = static_cast<const unsigned char *>(p);
    f->map_size = static_cast<size_t>(st.st_size);
    return f->start(f->map) ? std::move(f) : nullptr;
}

Text::Text() = default;
Text::~Text() = default;

bool Text::load(const std::string &web, const std::string &app) {
    static const char *const kFiles[kBundled] = {
        "LiberationSans-Regular",  "LiberationSans-Bold",  "LiberationSans-Italic",  "LiberationSans-BoldItalic",
        "LiberationSerif-Regular", "LiberationSerif-Bold", "LiberationSerif-Italic", "LiberationSerif-BoldItalic",
        "LiberationMono-Regular",  "LiberationMono-Bold",  "LiberationMono-Italic",  "LiberationMono-BoldItalic"};
    for (const char *f : kFiles) faces_.push_back(from_file(web + "/" + f + ".ttf"));
    if (!faces_[0]) return false;
    for (const char *n : {"appfont", "appfont-arabic", "appfont-hebrew", "appfont-cjk", "appfont-emoji"}) {
        for (int bold = 0; bold < 2; ++bold) {
            auto f = from_file(app + "/" + n + (bold ? "-bold.ttf" : ".ttf"));
            if (f) {
                faces_.push_back(std::move(f));
                fallback_[bold].push_back(static_cast<int>(faces_.size()) - 1);
            } else if (bold && !fallback_[0].empty()) {
                fallback_[1].push_back(fallback_[0].back());
            }
        }
    }
    return true;
}

bool Text::has(const std::string &family) { return family_of(family) >= 0; }

int Text::open(const std::string &families, float size, int weight, bool italic, lwv::render::FontInfo *info) {
    int family = kSerif;  // what browsers use when nothing in the list is there
    for (const std::string &n : lwv::render::family_names(families)) {
        const int known = family_of(n);
        if (known < 0) continue;
        family = known;
        break;
    }
    const bool bold = weight >= 600;
    int face = 0;
    for (int f : {family + (bold ? 1 : 0) + (italic ? 2 : 0), family + (bold ? 1 : 0), family, 0}) {
        face = f;
        if (faces_[static_cast<size_t>(f)]) break;
    }
    return opened(face, size, bold, info);
}

int Text::add(std::shared_ptr<const std::vector<uint8_t>> ttf) {
    if (!ttf || ttf->size() < 12) return 0;
    auto f = std::make_unique<Face>();
    f->bytes = std::move(ttf);
    if (!f->start(f->bytes->data())) return 0;
    faces_.push_back(std::move(f));
    return static_cast<int>(faces_.size()) - 1;
}

int Text::open_added(int face, float size, lwv::render::FontInfo *info) {
    return face >= kBundled && face < static_cast<int>(faces_.size()) ? opened(face, size, false, info) : 0;
}

int Text::opened(int face, float size, bool bold, lwv::render::FontInfo *info) {
    const Face &f = *faces_[static_cast<size_t>(face)];
    if (info != nullptr) {
        int up = 0, down = 0, gap = 0;
        stbtt_GetFontVMetrics(&f.info, &up, &down, &gap);
        const float s = f.em * size;
        info->ascent = std::round(static_cast<float>(up) * s);  // whole pixels, as browsers have them
        info->descent = std::round(static_cast<float>(-down) * s);
        info->height = info->ascent + info->descent + std::round(static_cast<float>(gap) * s);
        int x0 = 0, y0 = 0, x1 = 0, y1 = 0;
        info->x_height = stbtt_GetCodepointBox(&f.info, 'x', &x0, &y0, &x1, &y1) ? static_cast<float>(y1) * s : size / 2;
        int tu = 0, td = 0, tg = 0;
        if (stbtt_GetFontVMetricsOS2(&f.info, &tu, &td, &tg) && tu > 0 && td <= 0) info->em_ascent = size * static_cast<float>(tu) / static_cast<float>(tu - td);
    }
    for (size_t i = 0; i < handles_.size(); ++i)
        if (handles_[i].face == face && handles_[i].size == size && handles_[i].bold == bold) return static_cast<int>(i) + 1;
    handles_.push_back({face, size, bold});
    return static_cast<int>(handles_.size());
}

bool Text::covers(int font, char32_t c) {
    if (font <= 0 || font > static_cast<int>(handles_.size())) return false;
    return stbtt_FindGlyphIndex(&faces_[static_cast<size_t>(handles_[static_cast<size_t>(font) - 1].face)]->info, static_cast<int>(c)) != 0;
}

float Text::size_of(int font) const { return font > 0 && font <= static_cast<int>(handles_.size()) ? handles_[static_cast<size_t>(font) - 1].size : 0; }

Placed Text::resolve(const Handle &h, char32_t c) {
    const uint64_t key = static_cast<uint64_t>(h.face) << 32 | (h.bold ? uint64_t{1} << 31 : 0) | c;
    if (const auto it = resolved_.find(key); it != resolved_.end()) return {static_cast<int>(it->second >> 32), static_cast<int>(it->second & 0xFFFFFFFF), 0};
    Placed p{h.face, stbtt_FindGlyphIndex(&faces_[static_cast<size_t>(h.face)]->info, static_cast<int>(c)), 0};
    if (p.glyph == 0) {
        for (int f : fallback_[h.bold ? 1 : 0]) {
            const int g = stbtt_FindGlyphIndex(&faces_[static_cast<size_t>(f)]->info, static_cast<int>(c));
            if (g == 0) continue;
            p.face = f;
            p.glyph = g;
            break;
        }
    }
    if (resolved_.size() > kMostCached) resolved_.clear();
    resolved_[key] = static_cast<uint64_t>(p.face) << 32 | static_cast<uint32_t>(p.glyph);
    return p;
}

float Text::advance(int face, int glyph) {
    Face &f = *faces_[static_cast<size_t>(face)];
    const auto [it, fresh] = f.advances.try_emplace(glyph, 0.0f);
    if (fresh) {
        int a = 0, l = 0;
        stbtt_GetGlyphHMetrics(&f.info, glyph, &a, &l);
        it->second = static_cast<float>(a) * f.em;
    }
    return it->second;
}

float Text::kern(int face, int a, int b) {
    const uint64_t key = static_cast<uint64_t>(face) << 40 | static_cast<uint64_t>(a & 0xFFFFF) << 20 | static_cast<uint64_t>(b & 0xFFFFF);
    if (const auto it = kerns_.find(key); it != kerns_.end()) return it->second;
    if (kerns_.size() > kMostCached) kerns_.clear();
    const Face &f = *faces_[static_cast<size_t>(face)];
    return kerns_[key] = static_cast<float>(stbtt_GetGlyphKernAdvance(&f.info, a, b)) * f.em;
}

float Text::place(int font, std::string_view utf8, std::vector<Placed> *out) {
    if (font <= 0 || font > static_cast<int>(handles_.size())) return 0;
    const Handle h = handles_[static_cast<size_t>(font) - 1];
    float pen = 0;
    int face = -1, prev = 0;
    for (size_t at = 0; at < utf8.size();) {
        const char32_t c = next(utf8, at);
        Placed p = unseen(c) ? Placed{h.face, -1, 0} : resolve(h, c);
        if (p.glyph >= 0) {
            if (prev != 0 && face == p.face) pen += kern(p.face, prev, p.glyph) * h.size;
            p.at = pen;
            pen += advance(p.face, p.glyph) * h.size;
            face = p.face;
            prev = p.glyph;
        } else {
            p.at = pen;
        }
        if (out != nullptr) out->push_back(p);  // one for each character: letter-spacing counts them
    }
    return pen;
}

float Text::width(int font, std::string_view utf8) { return place(font, utf8, nullptr); }

Cut Text::cut(int face, int glyph, float px, float shift) {
    Cut c;
    const Face &f = *faces_[static_cast<size_t>(face)];
    const float s = f.em * px;
    int x0 = 0, y0 = 0, x1 = 0, y1 = 0;
    stbtt_GetGlyphBitmapBoxSubpixel(&f.info, glyph, s, s, shift, 0, &x0, &y0, &x1, &y1);
    if (x1 <= x0 || y1 <= y0 || x1 - x0 > 1000 || y1 - y0 > 1000) return c;
    c = {x1 - x0, y1 - y0, x0, y0, {}};
    c.alpha.assign(static_cast<size_t>(c.w) * static_cast<size_t>(c.h), 0);
    stbtt_MakeGlyphBitmapSubpixel(&f.info, c.alpha.data(), c.w, c.h, c.w, s, s, shift, 0, glyph);
    return c;
}

void Text::letters(int font, std::string_view utf8, float scale, const Letter &fn) {
    std::vector<Placed> all;
    place(font, utf8, &all);
    for (const Placed &p : all) {
        if (p.glyph < 0) continue;
        Cut c = cut(p.face, p.glyph, size_of(font) * scale, 0);
        fn(p.at, c.w, c.h, c.left, c.top, std::make_shared<const std::vector<uint8_t>>(std::move(c.alpha)));
    }
}

}  // namespace helper
