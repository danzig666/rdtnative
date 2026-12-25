// SPDX-License-Identifier: GPL-3.0-or-later
// Asks the ad blocker about requests: blocker-check LIST < lines of "kind page address" > lines of 0 or 1.
// With "css page file" the style sheet for that page's markup.
#include <fstream>
#include <iostream>
#include <iterator>
#include <sstream>

#include "../src/blocker.hpp"

int main(int argc, char **argv) {
    using K = lwv::RequestKind;
    helper::Blocker b;
    if (argc < 2 || !b.load(argv[1])) return 2;
    std::string line;
    while (std::getline(std::cin, line)) {
        std::istringstream in(line);
        std::string kind, page, url;
        in >> kind >> page >> url;
        if (kind == "css") {
            std::ifstream f(url, std::ios::binary);
            std::cout << b.hiding(page, std::string(std::istreambuf_iterator<char>(f), {}));
            continue;
        }
        const K k = kind == "script" ? K::Script : kind == "image" ? K::Image : kind == "xhr" ? K::Xhr : kind == "frame" ? K::Frame : K::Other;
        std::cout << (b.blocks(k, url, page) ? "1\n" : "0\n");
    }
}
