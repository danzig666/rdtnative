// SPDX-License-Identifier: GPL-3.0-or-later
// Fonts for the page helper: measuring for the engine, glyph pictures for the app's atlas. Both use the
// same faces, sizes and fallbacks, so a text is as wide drawn as it was laid out.
#pragma once

#include <cstdint>
#include <memory>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

#include "lightwebview_render.hpp"

namespace helper {

struct Face;

// One character of a text: which face has it, where it goes (CSS pixels from the text's start).
struct Placed {
    int face = 0;
    int glyph = 0;
    float at = 0;
};

// Coverage of one glyph, its corner relative to the pen on the baseline.
struct Cut {
    int w = 0, h = 0, left = 0, top = 0;
    std::vector<uint8_t> alpha;
};

// Everything here runs on the engine thread.
class Text : public lwv::render::Fonts {
 public:
    Text();
    ~Text() override;
    // web: the page families (Liberation); app: the app's own fonts, for what those lack.
    bool load(const std::string &web, const std::string &app);

    int open(const std::string &families, float size, int weight, bool italic, lwv::render::FontInfo *info) override;
    float width(int font, std::string_view utf8) override;
    bool has(const std::string &family) override;
    int add(std::shared_ptr<const std::vector<uint8_t>> ttf) override;
    int open_added(int face, float size, lwv::render::FontInfo *info) override;
    bool covers(int font, char32_t c) override;
    void letters(int font, std::string_view utf8, float scale, const Letter &fn) override;

    float place(int font, std::string_view utf8, std::vector<Placed> *out);
    float size_of(int font) const;
    // px: pixels per em; shift: 0..1 pixel to the right.
    Cut cut(int face, int glyph, float px, float shift);

 private:
    struct Handle {
        int face = 0;
        float size = 16;
        bool bold = false;
    };
    int opened(int face, float size, bool bold, lwv::render::FontInfo *info);
    Placed resolve(const Handle &h, char32_t c);
    float advance(int face, int glyph);
    float kern(int face, int a, int b);

    std::vector<std::unique_ptr<Face>> faces_;
    std::vector<int> fallback_[2];  // regular, bold
    std::vector<Handle> handles_;
    std::unordered_map<uint64_t, uint64_t> resolved_;  // (face, bold, character) to (face, glyph)
    std::unordered_map<uint64_t, float> kerns_;
};

}  // namespace helper
