// SPDX-License-Identifier: GPL-3.0-or-later
// Picture files (JPEG, PNG, GIF, BMP, WebP) for the page helper.
#pragma once

#include "lightwebview_render.hpp"

namespace helper {

class Pictures : public lwv::render::ImageDecoder {
 public:
    std::shared_ptr<const lwv::render::Image> decode(const std::string &bytes, int max_width, int max_height) override;
};

// `src` made smaller (each pixel the mean of those it covers).
std::shared_ptr<lwv::render::Image> smaller(const lwv::render::Image &src, int width, int height);

}  // namespace helper
