//! Compiles the C++ side of `src/libtorrent` and links libtorrent.

fn main() {
    let mut pkg_config = pkg_config::Config::new();
    pkg_config.atleast_version("2.0.16").cargo_metadata(false);
    // pkg-config carries libtorrent's compile definitions; a mismatch would break its ABI.
    let libtorrent = probe_libtorrent(&pkg_config);

    let mut build = cxx_build::bridge("src/libtorrent/mod.rs");
    build
        .file("src/libtorrent/shim.cpp")
        .includes(&libtorrent.include_paths)
        .std("c++17");
    for (key, value) in &libtorrent.defines {
        build.define(key, value.as_deref());
    }
    // MSVC leaves C++ exceptions off, which hides every libtorrent function that throws.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        build.flag("/EHsc");
    }
    build.compile("rbittorrent_libtorrent");
    // Linkers read libraries from left to right, so libtorrent has to follow the code that uses it.
    probe_libtorrent(pkg_config.cargo_metadata(true));

    println!("cargo:rerun-if-changed=src/libtorrent");
}

/// Finds libtorrent, and also tells Cargo to link it if `pkg_config` emits Cargo metadata.
fn probe_libtorrent(pkg_config: &pkg_config::Config) -> pkg_config::Library {
    pkg_config
        .probe("libtorrent-rasterbar")
        .expect("libtorrent 2.0.16 or later is required; see \"Build from source\" in README.md")
}
