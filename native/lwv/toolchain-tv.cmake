# LG webOS TVs: 32-bit ARM, soft-float ABI, glibc 2.17 symbols, no NEON (the same target as
# tools/zigcc.py). libc++ is zig's, linked statically: the TV's libstdc++ is not used.
#   cmake -DZIG=<zig executable> -DCMAKE_TOOLCHAIN_FILE=toolchain-tv.cmake
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR arm)
set(CMAKE_TRY_COMPILE_PLATFORM_VARIABLES ZIG)
set(CMAKE_C_COMPILER "${ZIG}" cc)
set(CMAKE_CXX_COMPILER "${ZIG}" c++)
set(CMAKE_C_COMPILER_TARGET arm-linux-gnueabi.2.17)
set(CMAKE_CXX_COMPILER_TARGET arm-linux-gnueabi.2.17)
set(CMAKE_C_FLAGS_INIT "-mcpu=cortex_a9-neon")
set(CMAKE_CXX_FLAGS_INIT "-mcpu=cortex_a9-neon -include \"${CMAKE_CURRENT_LIST_DIR}/src/tv_compat.h\"")
set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
# zig's own archiver; object lists go through response files (Windows' command lines are short).
set(CMAKE_NINJA_FORCE_RESPONSE_FILE ON)
foreach (lang C CXX)
    set(CMAKE_${lang}_ARCHIVE_CREATE "\"${ZIG}\" ar qc <TARGET> <OBJECTS>")
    set(CMAKE_${lang}_ARCHIVE_APPEND "\"${ZIG}\" ar q <TARGET> <OBJECTS>")
    set(CMAKE_${lang}_ARCHIVE_FINISH "\"${ZIG}\" ranlib <TARGET>")
endforeach ()
