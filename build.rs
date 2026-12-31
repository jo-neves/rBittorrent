fn main() {
    // pkg-config carries libtorrent's compile definitions; a mismatch would break its ABI.
    let lib = pkg_config::Config::new()
        .atleast_version("2.0.16")
        .probe("libtorrent-rasterbar")
        .expect("libtorrent 2.0.16 or later is required (see .github/workflows/spike.yml)");
    let mut build = cxx_build::bridge("src/libtorrent/mod.rs");
    build.file("src/libtorrent/shim.cpp").includes(&lib.include_paths).std("c++17");
    for (key, value) in &lib.defines {
        build.define(key, value.as_deref());
    }
    // MSVC leaves C++ exceptions off, which hides every libtorrent function that throws.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        build.flag("/EHsc");
    }
    build.compile("rbittorrent_shim");
    println!("cargo:rerun-if-changed=src/libtorrent");

    if let Ok(dir) = std::env::var("MPV_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
    }
    println!("cargo:rerun-if-env-changed=MPV_LIB_DIR");
}
