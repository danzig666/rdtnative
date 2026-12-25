# SPDX-License-Identifier: GPL-3.0-or-later
# lwv-page, the web page helper (README.md). Sources come from fetch.sh.
cmake_minimum_required(VERSION 3.20)
project(lwv_page LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if (NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE Release)
endif ()
set(LWV_BUILD_CLI OFF CACHE BOOL "")
set(LWV_BUILD_TESTS OFF CACHE BOOL "")
set(third "${CMAKE_CURRENT_SOURCE_DIR}/third_party")
add_subdirectory("${third}/lightwebview" lightwebview EXCLUDE_FROM_ALL)

file(GLOB webp "${third}/libwebp/src/dec/*.c" "${third}/libwebp/src/demux/demux.c" "${third}/libwebp/src/dsp/*.c" "${third}/libwebp/src/utils/*.c")
add_library(webp_read STATIC ${webp})
target_include_directories(webp_read SYSTEM PUBLIC "${third}/libwebp/src" PRIVATE "${third}/libwebp")
target_compile_options(webp_read PRIVATE -w)

find_package(Threads REQUIRED)
add_executable(lwv-page src/main.cpp src/blocker.cpp src/net_rules.cpp src/paint.cpp src/pictures.cpp src/text.cpp)
target_include_directories(lwv-page SYSTEM PRIVATE "${third}/lightwebview/third_party/kit/third_party/stb")
target_compile_definitions(lwv-page PRIVATE LEXBOR_STATIC)
target_compile_options(lwv-page PRIVATE -Wall -Wextra -Wno-missing-field-initializers -Wno-unused-function)
target_link_libraries(lwv-page PRIVATE lightwebview_render webp_read Threads::Threads ${CMAKE_DL_LIBS} m)
target_link_options(lwv-page PRIVATE -Wl,--gc-sections)

# A test tool: `ninja blocker-check`.
add_executable(blocker-check EXCLUDE_FROM_ALL test/blocker.cpp src/blocker.cpp src/net_rules.cpp)
target_compile_definitions(blocker-check PRIVATE LEXBOR_STATIC)
target_link_libraries(blocker-check PRIVATE lightwebview_render Threads::Threads ${CMAKE_DL_LIBS} m)
