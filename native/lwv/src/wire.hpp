// SPDX-License-Identifier: GPL-3.0-or-later
// What the page helper writes to its standard output, read by crates/app/src/web/wire.rs. Every message is
// [u32 type][u32 length][length bytes], little-endian. Lengths and positions are screen pixels of the document.
#pragma once

#include <sys/uio.h>
#include <unistd.h>

#include <cerrno>
#include <cstdint>
#include <cstdlib>
#include <mutex>
#include <string>

namespace helper {

enum class Msg : uint32_t {
    Event = 1,   // JSON, {"t": name, ...}
    Atlas = 2,   // u32 x, y, w, h, then w*h coverage bytes; w = 0: the atlas starts empty again
    Image = 3,   // u32 id, w, h, then w*h*4 bytes RGBA, alpha premultiplied
    Drop = 4,    // u32 ids of images that will not be used again
    Frame = 5,   // FrameHead, Stick[sticks], Quad[quads]: the page, with every Atlas and Image before it
    Commit = 6,  // empty: images sent again (canvases) are to be shown
};

struct FrameHead {
    float width, height;
    uint8_t background[4];
    uint32_t sticks, quads;
};
// position: sticky, as lwv::render::Sticky; an inset that is not set is NaN.
struct Stick {
    float box[4], limit[4];
    float left, top, right, bottom;
    int32_t parent;
};
struct Quad {
    float x0, y0, x1, y1;
    float u0, v0, u1, v1;   // Glyph: atlas pixels; Image: 0..1; Fill and Border: from the box's centre
    float hw, hh, radius;   // Fill, Border: half the whole box
    float line;             // Border: its width; or a kind below
    uint8_t color[4];       // straight alpha
    int32_t anchor;         // -1: scrolls with the page; -2: fixed; else a Stick
    uint32_t image;
};
constexpr float kFill = 0, kGlyph = -1, kImage = -2;
static_assert(sizeof(Quad) == 60 && sizeof(Stick) == 52 && sizeof(FrameHead) == 20);

constexpr int kAtlas = 2048;

class Wire {
 public:
    explicit Wire(int fd) : fd_(fd) {}
    void send(Msg type, const void *a, size_t an, const void *b = nullptr, size_t bn = 0, const void *c = nullptr, size_t cn = 0) {
        const uint32_t head[2] = {static_cast<uint32_t>(type), static_cast<uint32_t>(an + bn + cn)};
        std::lock_guard<std::mutex> lock(mutex_);
        put(head, sizeof head);
        put(a, an);
        put(b, bn);
        put(c, cn);
    }
    void event(const std::string &json) { send(Msg::Event, json.data(), json.size()); }

 private:
    void put(const void *p, size_t n) {
        const char *at = static_cast<const char *>(p);
        while (n > 0) {
            const ssize_t w = ::write(fd_, at, n);
            if (w < 0 && errno == EINTR) continue;
            if (w <= 0) _exit(0);  // the app has gone
            at += w;
            n -= static_cast<size_t>(w);
        }
    }
    int fd_;
    std::mutex mutex_;
};

inline std::string json_text(const std::string &s) {
    static const char *const hex = "0123456789abcdef";
    std::string out = "\"";
    for (const char ch : s) {
        const auto c = static_cast<unsigned char>(ch);
        if (c == '"' || c == '\\') out += '\\', out += ch;
        else if (c < 0x20) out += "\\u00", out += hex[c >> 4], out += hex[c & 15];
        else out += ch;
    }
    return out + "\"";
}

}  // namespace helper
