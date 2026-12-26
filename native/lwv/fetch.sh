#!/bin/sh
# Fetches what lwv-page is built from into third_party/ (not committed): Lightwebview at a fixed commit
# with its own dependencies and this folder's patches, and libwebp. Needs git, curl, tar and sha256sum
# (on Windows: Git Bash).
set -eu
cd "$(dirname "$0")"
LWV=7dea767
WEBP=1.4.0
WEBP_SHA=61f873ec69e3be1b99535634340d5bde750b2e4447caa1db9f61be3fd49ab1e5
mkdir -p third_party
if [ ! -d third_party/lightwebview ]; then
    rm -rf third_party/lightwebview.tmp
    git -c core.autocrlf=false clone https://github.com/sostk/Lightwebview third_party/lightwebview.tmp
    git -C third_party/lightwebview.tmp config core.autocrlf false
    git -C third_party/lightwebview.tmp checkout -q "$LWV"
    for p in "$PWD"/patches/lightwebview/*.patch; do
        git -C third_party/lightwebview.tmp apply "$p"
    done
    # With core.autocrlf the patches of the dependencies would not apply (Git for Windows).
    (cd third_party/lightwebview.tmp && GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.autocrlf GIT_CONFIG_VALUE_0=false sh tools/fetch-deps.sh)
    mv third_party/lightwebview.tmp third_party/lightwebview
fi
if [ ! -d third_party/libwebp ]; then
    f=third_party/libwebp.tar.gz
    curl -fsSL --retry 3 -o "$f" "https://storage.googleapis.com/downloads.webmproject.org/releases/webp/libwebp-$WEBP.tar.gz"
    echo "$WEBP_SHA  $f" | sha256sum -c -
    tar -xzf "$f" -C third_party
    mv "third_party/libwebp-$WEBP" third_party/libwebp
    rm "$f"
fi
# The ad blocker's lists, as they are today: they change daily. Delete third_party/filters to have newer ones.
if [ ! -f third_party/filters/easylist-cookies.txt ]; then
    rm -rf third_party/filters.tmp
    mkdir third_party/filters.tmp
    for f in easylist easyprivacy; do
        curl -fsSL --retry 3 -o "third_party/filters.tmp/$f.txt" "https://easylist.to/easylist/$f.txt"
        grep -q '^! Title: Easy' "third_party/filters.tmp/$f.txt"
    done
    curl -fsSL --retry 3 -o third_party/filters.tmp/easylist-cookies.txt https://secure.fanboy.co.nz/fanboy-cookiemonster.txt
    grep -q '^! Title: Easylist Cookie' third_party/filters.tmp/easylist-cookies.txt
    rm -rf third_party/filters
    mv third_party/filters.tmp third_party/filters
fi
echo "native/lwv: sources ready"
