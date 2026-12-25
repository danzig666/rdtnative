// SPDX-License-Identifier: GPL-3.0-or-later
// Included before everything else in the TV build (toolchain-tv.cmake).
//
// zig's stat family for old 32-bit ARM glibcs does not work on the TV (it fails or crashes), so these ask
// the kernel. And Lightwebview uses sysconf() names that libstdc++ brings in by itself and libc++ does not.
#pragma once
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

#include <cstring>

// The kernel's struct stat64 (arch/arm/include/uapi/asm/stat.h).
struct tv_stat64 {
    unsigned long long st_dev;
    unsigned char pad0[4];
    unsigned long ino32;
    unsigned int st_mode, st_nlink;
    unsigned long st_uid, st_gid;
    unsigned long long st_rdev;
    unsigned char pad3[4];
    long long st_size;
    unsigned long st_blksize;
    unsigned long long st_blocks;
    unsigned long at, at_ns, mt, mt_ns, ct, ct_ns;
    unsigned long long st_ino;
};

inline int tv_stat(long r, const tv_stat64 &k, struct stat *s) {
    if (r != 0) return -1;
    std::memset(s, 0, sizeof *s);
    s->st_mode = k.st_mode;
    s->st_nlink = k.st_nlink;
    s->st_uid = k.st_uid;
    s->st_gid = k.st_gid;
    s->st_size = static_cast<off_t>(k.st_size);
    s->st_ino = static_cast<ino_t>(k.st_ino);
    s->st_atim.tv_sec = static_cast<time_t>(k.at);
    s->st_mtim.tv_sec = static_cast<time_t>(k.mt);
    s->st_mtim.tv_nsec = static_cast<long>(k.mt_ns);
    s->st_ctim.tv_sec = static_cast<time_t>(k.ct);
    return 0;
}
inline int tv_fstat(int fd, struct stat *s) {
    tv_stat64 k;
    return tv_stat(syscall(197, fd, &k), k, s);
}
inline int tv_stat_path(const char *path, struct stat *s) {
    tv_stat64 k;
    return tv_stat(syscall(195, path, &k), k, s);
}
inline int tv_lstat(const char *path, struct stat *s) {
    tv_stat64 k;
    return tv_stat(syscall(196, path, &k), k, s);
}
#define fstat(fd, s) tv_fstat(fd, s)
#define stat(path, s) tv_stat_path(path, s)
#define lstat(path, s) tv_lstat(path, s)
