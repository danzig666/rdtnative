// SPDX-License-Identifier: GPL-3.0-or-later
#include "pictures.hpp"

#include <webp/decode.h>
#include <webp/demux.h>

#include <algorithm>
#include <mutex>

#define STB_IMAGE_STATIC
#define STB_IMAGE_IMPLEMENTATION
#define STBI_NO_STDIO
#define STBI_NO_HDR
#define STBI_NO_LINEAR
#define STBI_NO_PSD
#define STBI_NO_PIC
#define STBI_NO_PNM
#define STBI_NO_TGA
#define STBI_MAX_DIMENSIONS 16384
#include "stb_image.h"

namespace helper {

using lwv::render::Image;

namespace {
constexpr int64_t kMostPixels = 24'000'000;  // 96 MB while it is decoded
std::mutex big_one;                          // large ones one at a time: several at once would not fit in memory

void fit(int w, int h, int max_w, int max_h, int *to_w, int *to_h) {
    float s = 1;
    if (max_w > 0) s = std::min(s, static_cast<float>(max_w) / static_cast<float>(w));
    if (max_h > 0) s = std::min(s, static_cast<float>(max_h) / static_cast<float>(h));
    *to_w = std::max(1, static_cast<int>(static_cast<float>(w) * s + 0.5f));
    *to_h = std::max(1, static_cast<int>(static_cast<float>(h) * s + 0.5f));
}

std::shared_ptr<const Image> webp(const std::string &bytes, int max_w, int max_h) {
    const auto *data = reinterpret_cast<const uint8_t *>(bytes.data());
    size_t size = bytes.size();
    WebPDecoderConfig c;
    if (!WebPInitDecoderConfig(&c) || WebPGetFeatures(data, size, &c.input) != VP8_STATUS_OK) return nullptr;
    WebPDemuxer *frames = nullptr;
    WebPIterator first{};
    if (c.input.has_animation) {  // its first frame
        const WebPData all{data, size};
        frames = WebPDemux(&all);
        if (frames == nullptr || !WebPDemuxGetFrame(frames, 1, &first)) {
            WebPDemuxDelete(frames);
            return nullptr;
        }
        data = first.fragment.bytes;
        size = first.fragment.size;
        WebPGetFeatures(data, size, &c.input);
    }
    std::shared_ptr<Image> img;
    if (static_cast<int64_t>(c.input.width) * c.input.height <= kMostPixels && c.input.width > 0) {
        img = std::make_shared<Image>();
        fit(c.input.width, c.input.height, max_w, max_h, &img->width, &img->height);
        img->rgba.resize(static_cast<size_t>(img->width) * static_cast<size_t>(img->height) * 4);
        c.options.use_scaling = img->width != c.input.width || img->height != c.input.height;
        c.options.scaled_width = img->width;
        c.options.scaled_height = img->height;
        c.output.colorspace = MODE_RGBA;
        c.output.is_external_memory = 1;
        c.output.u.RGBA = {img->rgba.data(), img->width * 4, img->rgba.size()};
        if (WebPDecode(data, size, &c) != VP8_STATUS_OK) img.reset();
        WebPFreeDecBuffer(&c.output);
    }
    if (frames != nullptr) {
        WebPDemuxReleaseIterator(&first);
        WebPDemuxDelete(frames);
    }
    return img;
}
}  // namespace

std::shared_ptr<Image> smaller(const Image &src, int width, int height) {
    auto out = std::make_shared<Image>();
    out->width = std::clamp(width, 1, src.width);
    out->height = std::clamp(height, 1, src.height);
    out->rgba.resize(static_cast<size_t>(out->width) * static_cast<size_t>(out->height) * 4);
    uint8_t *to = out->rgba.data();
    for (int y = 0; y < out->height; ++y) {
        const int y0 = static_cast<int>(static_cast<int64_t>(y) * src.height / out->height);
        const int y1 = std::max(y0 + 1, static_cast<int>(static_cast<int64_t>(y + 1) * src.height / out->height));
        for (int x = 0; x < out->width; ++x, to += 4) {
            const int x0 = static_cast<int>(static_cast<int64_t>(x) * src.width / out->width);
            const int x1 = std::max(x0 + 1, static_cast<int>(static_cast<int64_t>(x + 1) * src.width / out->width));
            uint64_t r = 0, g = 0, b = 0, a = 0;
            for (int v = y0; v < y1; ++v) {
                const uint8_t *p = &src.rgba[(static_cast<size_t>(v) * static_cast<size_t>(src.width) + static_cast<size_t>(x0)) * 4];
                for (int u = x0; u < x1; ++u, p += 4) r += p[0] * p[3], g += p[1] * p[3], b += p[2] * p[3], a += p[3];
            }
            const uint64_t n = static_cast<uint64_t>(x1 - x0) * static_cast<uint64_t>(y1 - y0);
            to[0] = a ? static_cast<uint8_t>(r / a) : 0;
            to[1] = a ? static_cast<uint8_t>(g / a) : 0;
            to[2] = a ? static_cast<uint8_t>(b / a) : 0;
            to[3] = static_cast<uint8_t>(a / n);
        }
    }
    return out;
}

std::shared_ptr<const Image> Pictures::decode(const std::string &bytes, int max_w, int max_h) {
    if (bytes.size() > 12 && bytes.compare(0, 4, "RIFF") == 0 && bytes.compare(8, 4, "WEBP") == 0) return webp(bytes, max_w, max_h);
    const auto *data = reinterpret_cast<const stbi_uc *>(bytes.data());
    const int size = static_cast<int>(bytes.size());
    int w = 0, h = 0, n = 0;
    if (!stbi_info_from_memory(data, size, &w, &h, &n) || w <= 0 || h <= 0 || static_cast<int64_t>(w) * h > kMostPixels) return nullptr;
    std::unique_lock<std::mutex> alone(big_one, std::defer_lock);
    if (static_cast<int64_t>(w) * h > 2'000'000) alone.lock();
    stbi_uc *p = stbi_load_from_memory(data, size, &w, &h, &n, 4);
    if (p == nullptr) return nullptr;
    auto img = std::make_shared<Image>();
    img->width = w;
    img->height = h;
    int to_w = w, to_h = h;
    fit(w, h, max_w, max_h, &to_w, &to_h);
    img->rgba.assign(p, p + static_cast<size_t>(w) * static_cast<size_t>(h) * 4);
    stbi_image_free(p);
    if (to_w != w || to_h != h) return smaller(*img, to_w, to_h);
    return img;
}

}  // namespace helper
