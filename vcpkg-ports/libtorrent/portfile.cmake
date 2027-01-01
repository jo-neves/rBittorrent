# The release tarball bundles try_signal, unlike GitHub's source archives.
vcpkg_download_distfile(ARCHIVE
    URLS "https://github.com/arvidn/libtorrent/releases/download/v${VERSION}/libtorrent-rasterbar-${VERSION}.tar.gz"
    FILENAME "libtorrent-rasterbar-${VERSION}.tar.gz"
    SHA512 266e4bbdf0ac5d6073f8c5bddbba7f2f3c1b4423bb941c5302bf9e0398dc888f90c2394cf6c9921f09857e5a5b2122ee62d5972c31d6afdb870349ad7034d503
)
vcpkg_extract_source_archive(SOURCE_PATH ARCHIVE "${ARCHIVE}")
# aux_/route.h is Apple code under APSL-2.0, which is not GPL compatible. It is only meant for
# iOS, but the original condition also matches macOS. The #error proves no build uses it.
vcpkg_replace_string("${SOURCE_PATH}/src/enum_net.cpp"
    "#if defined TARGET_IPHONE_SIMULATOR || defined TARGET_OS_IPHONE"
    "#if TARGET_OS_IPHONE"
)
file(WRITE "${SOURCE_PATH}/include/libtorrent/aux_/route.h" "#error \"removed: APSL-2.0 code\"\n")

# Line numbers, so that a crash report can lead to the line in libtorrent. They don't end up in the
# app: scripts/split-debug-files.sh takes them out. vcpkg already does this on Windows.
if(NOT VCPKG_TARGET_IS_WINDOWS)
    string(APPEND VCPKG_C_FLAGS " -g1")
    string(APPEND VCPKG_CXX_FLAGS " -g1")
endif()

vcpkg_cmake_configure(
    SOURCE_PATH "${SOURCE_PATH}"
    OPTIONS -Ddeprecated-functions=OFF -Dstatic_runtime=OFF
)
vcpkg_cmake_install()
vcpkg_cmake_config_fixup(PACKAGE_NAME LibtorrentRasterbar CONFIG_PATH lib/cmake/LibtorrentRasterbar)

# libtorrent writes no pkg-config file for MSVC. Take the definitions from its CMake export:
# building against it with different ones would break the ABI.
if(VCPKG_TARGET_IS_WINDOWS)
    file(GLOB targets_file "${CURRENT_PACKAGES_DIR}/share/*/LibtorrentRasterbarTargets.cmake")
    file(READ "${targets_file}" targets)
    if(NOT targets MATCHES "INTERFACE_COMPILE_DEFINITIONS \"([^\"]+)\"")
        message(FATAL_ERROR "No compile definitions in ${targets_file}")
    endif()
    # Only the release library is built, so debug-only definitions do not apply.
    string(REGEX REPLACE "[\\]?[$]<[\\]?[$]<CONFIG:Debug>:[^>]*>;?" "" definitions "${CMAKE_MATCH_1}")
    set(cflags "-I\${includedir}")
    foreach(definition IN LISTS definitions)
        if(definition MATCHES "[$]<")
            message(FATAL_ERROR "Unhandled generator expression: ${definition}")
        endif()
        string(APPEND cflags " -D${definition}")
    endforeach()
    file(WRITE "${CURRENT_PACKAGES_DIR}/lib/pkgconfig/libtorrent-rasterbar.pc"
"prefix=\${pcfiledir}/../..
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: libtorrent-rasterbar
Description: BitTorrent library
Version: ${VERSION}
Requires: libssl libcrypto
Libs: -L\${libdir} -ltorrent-rasterbar -lbcrypt -lmswsock -lws2_32 -liphlpapi -lcrypt32 -ldbghelp -luser32 -ladvapi32
Cflags: ${cflags}
")
endif()
vcpkg_fixup_pkgconfig()
file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/debug/include" "${CURRENT_PACKAGES_DIR}/debug/share")
vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/COPYING")
