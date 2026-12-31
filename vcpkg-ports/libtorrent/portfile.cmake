# The release tarball bundles try_signal, unlike GitHub's source archives.
vcpkg_download_distfile(ARCHIVE
    URLS "https://github.com/arvidn/libtorrent/releases/download/v${VERSION}/libtorrent-rasterbar-${VERSION}.tar.gz"
    FILENAME "libtorrent-rasterbar-${VERSION}.tar.gz"
    SHA512 266e4bbdf0ac5d6073f8c5bddbba7f2f3c1b4423bb941c5302bf9e0398dc888f90c2394cf6c9921f09857e5a5b2122ee62d5972c31d6afdb870349ad7034d503
)
vcpkg_extract_source_archive(SOURCE_PATH ARCHIVE "${ARCHIVE}")
vcpkg_cmake_configure(
    SOURCE_PATH "${SOURCE_PATH}"
    OPTIONS -Ddeprecated-functions=OFF -Dstatic_runtime=OFF
)
vcpkg_cmake_install()
vcpkg_cmake_config_fixup(PACKAGE_NAME LibtorrentRasterbar CONFIG_PATH lib/cmake/LibtorrentRasterbar)
vcpkg_fixup_pkgconfig()
file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/debug/include" "${CURRENT_PACKAGES_DIR}/debug/share")
vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/COPYING")
