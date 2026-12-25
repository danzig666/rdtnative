// SPDX-License-Identifier: GPL-3.0-or-later
#include "paint.hpp"

#include <algorithm>
#include <cmath>

#include "pictures.hpp"

namespace helper {

using lwv::render::Color;
using lwv::render::Image;
using lwv::render::Op;

namespace {
constexpr size_t kMostQuads = 60000;
constexpr size_t kMostImageBytes = 64u << 20;  // of pictures not on the page now, kept for scrolling back
constexpr int kMostSide = 4096;                // of a texture
constexpr float kFar = 1e9f;
float inset(const std::optional<float> &v, float zoom) { return v ? *v * zoom : NAN; }
}  // namespace

void Painter::add(Quad q, const Clip &c) {
    if (quads_.size() >= kMostQuads || !(q.x1 > q.x0) || !(q.y1 > q.y0) || q.color[3] == 0) return;
    const float w = q.x1 - q.x0, h = q.y1 - q.y0, uw = q.u1 - q.u0, vh = q.v1 - q.v0;
    const float x0 = std::max(q.x0, c.x0), x1 = std::min(q.x1, c.x1), y0 = std::max(q.y0, c.y0), y1 = std::min(q.y1, c.y1);
    if (!(x1 > x0) || !(y1 > y0)) return;
    q.u1 = q.u0 + uw * (x1 - q.x0) / w;
    q.u0 += uw * (x0 - q.x0) / w;
    q.v1 = q.v0 + vh * (y1 - q.y0) / h;
    q.v0 += vh * (y0 - q.y0) / h;
    q.x0 = x0, q.x1 = x1, q.y0 = y0, q.y1 = y1;
    quads_.push_back(q);
}

// Edges on whole pixels: boxes that touch leave no seam and thin lines stay sharp.
void Painter::box(float x0, float y0, float x1, float y1, const Color &c, float radius, float line, const Clip &clip, int anchor) {
    if (!(x1 > x0) || !(y1 > y0)) return;
    x0 = std::round(x0), y0 = std::round(y0);
    x1 = std::max(x0 + 1, std::round(x1)), y1 = std::max(y0 + 1, std::round(y1));
    const float hw = (x1 - x0) / 2, hh = (y1 - y0) / 2;
    add({x0, y0, x1, y1, -hw, -hh, hw, hh, hw, hh, std::clamp(radius, 0.0f, std::min(hw, hh)), line, {c.r, c.g, c.b, c.a}, anchor, 0}, clip);
}

const Painter::Spot *Painter::spot(int face, int glyph, int px4, int shift) {
    const uint64_t key = static_cast<uint64_t>(face) << 42 | static_cast<uint64_t>(glyph & 0xFFFFF) << 22 | static_cast<uint64_t>(px4) << 2 | static_cast<uint64_t>(shift);
    if (const auto it = spots_.find(key); it != spots_.end()) return &it->second;
    const Cut c = text_.cut(face, glyph, static_cast<float>(px4) / 4, static_cast<float>(shift) / 4);
    Spot s{0, 0, c.w, c.h, c.left, c.top};
    if (c.w > 0) {
        if (shelf_x_ + c.w + 1 > kAtlas) shelf_x_ = 0, shelf_y_ += shelf_h_, shelf_h_ = 0;
        if (shelf_y_ + c.h + 1 > kAtlas) {
            full_ = true;
            return nullptr;
        }
        s.x = shelf_x_;
        s.y = shelf_y_;
        shelf_x_ += c.w + 1;
        shelf_h_ = std::max(shelf_h_, c.h + 1);
        const uint32_t at[4] = {static_cast<uint32_t>(s.x), static_cast<uint32_t>(s.y), static_cast<uint32_t>(c.w), static_cast<uint32_t>(c.h)};
        wire_.send(Msg::Atlas, at, sizeof at, c.alpha.data(), c.alpha.size());
    }
    return &(spots_[key] = s);
}

void Painter::text_op(const Op &op, float zoom, const Clip &clip, int anchor) {
    placed_.clear();
    text_.place(op.font, op.text, &placed_);
    const float px = text_.size_of(op.font) * zoom * op.scale;
    const int px4 = static_cast<int>(std::lround(px * 4));
    if (px4 < 8 || px > 700) return;
    const float base = std::round(op.box.y * zoom);
    int nth = 0;
    for (const Placed &p : placed_) {
        const float at = (op.box.x + (p.at + op.spacing * static_cast<float>(nth++)) * op.scale) * zoom;
        if (p.glyph < 0) continue;
        const float quarter = std::floor(at * 4 + 0.5f), whole = std::floor(quarter / 4);
        const Spot *s = spot(p.face, p.glyph, px4, static_cast<int>(quarter - whole * 4));
        if (s == nullptr || s->w == 0) continue;
        const float x = whole + static_cast<float>(s->left), y = base + static_cast<float>(s->top);
        const auto u = static_cast<float>(s->x), v = static_cast<float>(s->y), w = static_cast<float>(s->w), h = static_cast<float>(s->h);
        add({x, y, x + w, y + h, u, v, u + w, v + h, 0, 0, 0, kGlyph, {op.color.r, op.color.g, op.color.b, op.color.a}, anchor, 0}, clip);
    }
}

size_t Painter::upload(uint32_t id, const Image &whole) {
    const Image *img = &whole;
    std::shared_ptr<Image> less;
    if (img->width > kMostSide || img->height > kMostSide) {
        const float s = std::min(static_cast<float>(kMostSide) / static_cast<float>(img->width), static_cast<float>(kMostSide) / static_cast<float>(img->height));
        less = smaller(whole, static_cast<int>(static_cast<float>(whole.width) * s), static_cast<int>(static_cast<float>(whole.height) * s));
        img = less.get();
    }
    const size_t n = static_cast<size_t>(img->width) * static_cast<size_t>(img->height) * 4;
    const uint8_t *p = img->rgba.data();
    std::vector<uint8_t> times;
    for (size_t i = 3; i < n; i += 4) {
        if (p[i] == 255) continue;
        times.assign(p, p + n);
        for (size_t k = i - 3; k < n; k += 4) {
            const unsigned a = times[k + 3];
            for (size_t j = 0; j < 3; ++j) times[k + j] = static_cast<uint8_t>((times[k + j] * a + 127) / 255);
        }
        p = times.data();
        break;
    }
    const uint32_t head[3] = {id, static_cast<uint32_t>(img->width), static_cast<uint32_t>(img->height)};
    wire_.send(Msg::Image, head, sizeof head, p, n);
    return n;
}

uint32_t Painter::image(const std::shared_ptr<const Image> &img) {
    Sent &s = sent_[img.get()];
    if (s.id == 0 || s.image.lock() != img) {  // (another picture may have come to the same address)
        if (s.id != 0) wire_.send(Msg::Drop, &s.id, sizeof s.id);
        s = Sent{};
        s.image = img;
        s.id = next_id_++;
        s.bytes = upload(s.id, *img);
    }
    s.used = frame_;
    return s.id;
}

uint32_t Painter::image(const std::shared_ptr<const lwv::render::LiveImage> &live) {
    uint64_t version = 0;
    const auto img = live->get(&version);
    if (!img || img->width <= 0) return 0;
    Sent &s = sent_[live.get()];
    if (s.id == 0 || s.live.lock() != live) {
        if (s.id != 0) wire_.send(Msg::Drop, &s.id, sizeof s.id);
        s = Sent{};
        s.live = live;
        s.id = next_id_++;
        s.version = ~version;
    }
    if (s.version != version) s.bytes = upload(s.id, *img), s.version = version;
    s.used = frame_;
    return s.id;
}

void Painter::canvases() {
    for (auto &[k, s] : sent_) {
        (void)k;
        const auto live = s.live.lock();
        if (!live) continue;
        uint64_t version = 0;
        const auto img = live->get(&version);
        if (!img || img->width <= 0 || version == s.version) continue;
        s.bytes = upload(s.id, *img);
        s.version = version;
    }
    wire_.send(Msg::Commit, nullptr, 0);
}

void Painter::forget() {
    size_t idle = 0;
    std::vector<uint32_t> gone;
    std::vector<std::pair<uint64_t, const void *>> old;
    for (auto it = sent_.begin(); it != sent_.end();) {
        const Sent &s = it->second;
        if (s.used != frame_ && s.image.expired() && s.live.expired()) {
            gone.push_back(s.id);
            it = sent_.erase(it);
            continue;
        }
        if (s.used != frame_) idle += s.bytes, old.emplace_back(s.used, it->first);
        ++it;
    }
    std::sort(old.begin(), old.end());
    for (const auto &[used, key] : old) {
        (void)used;
        if (idle <= kMostImageBytes) break;
        idle -= sent_[key].bytes;
        gone.push_back(sent_[key].id);
        sent_.erase(key);
    }
    if (!gone.empty()) wire_.send(Msg::Drop, gone.data(), gone.size() * 4);
}

void Painter::paint(const lwv::render::DisplayList &list, float zoom) {
    ++frame_;
    // A second round when the atlas filled up on the way: with only this page's glyphs in it.
    for (int round = 0; round < 2; ++round) {
        if (full_) {
            const uint32_t none[4] = {0, 0, 0, 0};
            wire_.send(Msg::Atlas, none, sizeof none);
            spots_.clear();
            shelf_x_ = shelf_y_ = shelf_h_ = 0;
        }
        full_ = false;
        quads_.clear();
        for (const Op &op : list.ops) {
            const int anchor = op.fixed ? -2 : op.stick;
            Clip clip{-kFar, -kFar, kFar, kFar};
            if (op.clipped) clip = {std::round(op.clip.x * zoom), std::round(op.clip.y * zoom), std::round((op.clip.x + op.clip.w) * zoom), std::round((op.clip.y + op.clip.h) * zoom)};
            const float x0 = op.box.x * zoom, y0 = op.box.y * zoom, x1 = (op.box.x + op.box.w) * zoom, y1 = (op.box.y + op.box.h) * zoom;
            switch (op.kind) {
                case Op::Kind::Fill: box(x0, y0, x1, y1, op.color, op.radius * zoom, kFill, clip, anchor); break;
                case Op::Kind::Border:
                    if (op.width > 0) box(x0, y0, x1, y1, op.color, op.radius * zoom, std::max(1.0f, std::round(op.width * zoom)), clip, anchor);
                    break;
                case Op::Kind::Text: text_op(op, zoom, clip, anchor); break;
                case Op::Kind::Image: {
                    if (std::min(x1, clip.x1) <= std::max(x0, clip.x0) || std::min(y1, clip.y1) <= std::max(y0, clip.y0)) break;
                    const uint32_t id = op.live ? image(op.live) : op.image && op.image->width > 0 ? image(op.image) : 0;
                    if (id == 0) break;
                    add({std::round(x0), std::round(y0), std::round(x1), std::round(y1), op.uv.x, op.uv.y, op.uv.x + op.uv.w, op.uv.y + op.uv.h, 0, 0, 0, kImage,
                         {op.color.r, op.color.g, op.color.b, op.color.a}, anchor, id}, clip);
                    break;
                }
                case Op::Kind::Video: box(x0, y0, x1, y1, {24, 24, 26, 255}, 0, kFill, clip, anchor); break;  // not played here
            }
        }
        if (!full_) break;
    }
    std::vector<Stick> sticks;
    for (const auto &s : list.sticks)
        sticks.push_back({{s.box.x * zoom, s.box.y * zoom, s.box.w * zoom, s.box.h * zoom},
                          {s.limit.x * zoom, s.limit.y * zoom, s.limit.w * zoom, s.limit.h * zoom},
                          inset(s.left, zoom), inset(s.top, zoom), inset(s.right, zoom), inset(s.bottom, zoom), s.parent});
    const FrameHead head{list.width * zoom, list.height * zoom, {list.background.r, list.background.g, list.background.b, list.background.a},
                         static_cast<uint32_t>(sticks.size()), static_cast<uint32_t>(quads_.size())};
    wire_.send(Msg::Frame, &head, sizeof head, sticks.data(), sticks.size() * sizeof(Stick), quads_.data(), quads_.size() * sizeof(Quad));
    forget();
}

}  // namespace helper
