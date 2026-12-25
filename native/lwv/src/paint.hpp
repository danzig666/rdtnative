// SPDX-License-Identifier: GPL-3.0-or-later
// Turns the engine's display list into what the app's renderer draws: rectangles in screen pixels, glyphs
// from an atlas, pictures by number. Engine thread.
#pragma once

#include <memory>
#include <unordered_map>
#include <vector>

#include "lightwebview_render.hpp"
#include "text.hpp"
#include "wire.hpp"

namespace helper {

class Painter {
 public:
    Painter(Text &text, Wire &wire) : text_(text), wire_(wire) {}
    void paint(const lwv::render::DisplayList &list, float zoom);
    void canvases();  // pictures of canvases that changed since

 private:
    struct Spot {
        int x = 0, y = 0, w = 0, h = 0, left = 0, top = 0;
    };
    struct Sent {
        std::weak_ptr<const lwv::render::Image> image;
        std::weak_ptr<const lwv::render::LiveImage> live;
        uint32_t id = 0;
        uint64_t version = 0;
        size_t bytes = 0;
        uint64_t used = 0;
    };
    struct Clip {
        float x0, y0, x1, y1;
    };
    void text_op(const lwv::render::Op &op, float zoom, const Clip &clip, int anchor);
    const Spot *spot(int face, int glyph, int px4, int shift);
    void add(Quad q, const Clip &clip);
    void box(float x0, float y0, float x1, float y1, const lwv::render::Color &c, float radius, float line, const Clip &clip, int anchor);
    uint32_t image(const std::shared_ptr<const lwv::render::Image> &img);
    uint32_t image(const std::shared_ptr<const lwv::render::LiveImage> &live);
    size_t upload(uint32_t id, const lwv::render::Image &img);
    void forget();

    Text &text_;
    Wire &wire_;
    std::vector<Quad> quads_;
    std::vector<Placed> placed_;
    std::unordered_map<uint64_t, Spot> spots_;
    int shelf_x_ = 0, shelf_y_ = 0, shelf_h_ = 0;
    bool full_ = false;
    std::unordered_map<const void *, Sent> sent_;
    uint32_t next_id_ = 1;
    uint64_t frame_ = 0;
};

}  // namespace helper
