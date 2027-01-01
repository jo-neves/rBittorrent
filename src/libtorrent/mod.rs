//! Wrapper around the libtorrent C++ library.
//!
//! This is the only module allowed to contain C++ or `unsafe`. It must not use any other
//! module of this package, so that it can be split into its own package later. CI checks this.
#![allow(unsafe_code)]

#[cxx::bridge(namespace = "rbittorrent")]
mod ffi {
    unsafe extern "C++" {
        include!("rbittorrent/src/libtorrent/shim.h");

        /// Returns the version of the linked libtorrent, such as `2.0.16.0`.
        fn libtorrent_version() -> String;
    }
}

pub use ffi::libtorrent_version;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_the_supported_libtorrent_line() {
        let version = libtorrent_version();
        assert!(version.starts_with("2.0."), "linked libtorrent {version}");
    }
}
