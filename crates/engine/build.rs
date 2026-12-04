//! Links the static libtorrent that vcpkg built. `T7_VCPKG` points at the vcpkg folder
//! when it is not in the usual place.

use std::{env, path::PathBuf};

fn main() {
    let windows = env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows";
    let arm = env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "aarch64";
    let triplet = match (windows, arm) {
        (true, false) => "x64-windows-static",
        (true, true) => "arm64-windows-static",
        (false, false) => "x64-linux",
        (false, true) => "arm64-linux",
    };
    let root = env::var_os("T7_VCPKG")
        .or_else(|| env::var_os("VCPKG_ROOT"))
        .map(PathBuf::from)
        .or_else(|| env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("vcpkg")))
        .expect("set T7_VCPKG to the vcpkg folder");
    let installed = root.join("installed").join(triplet);
    let lib = installed.join("lib");
    assert!(
        installed.join("include/libtorrent").is_dir(),
        "libtorrent not found in {}. Run: vcpkg install libtorrent[core]:{triplet}",
        installed.display()
    );

    let mut build = cxx_build::bridge("src/ffi.rs");
    build.file("cpp/shim.cpp").include("cpp").include(installed.join("include")).std("c++17");
    // These must match how the library itself was built, or the struct layouts differ.
    for def in [
        "BOOST_ASIO_NO_DEPRECATED",
        "BOOST_SYSTEM_USE_UTF8",
        "BOOST_ALL_NO_LIB",
        "TORRENT_USE_OPENSSL",
        "TORRENT_USE_LIBCRYPTO",
        "TORRENT_SSL_PEERS",
        "OPENSSL_NO_SSL2",
        "OPENSSL_NO_SSL3",
        "OPENSSL_NO_TLS1",
        "OPENSSL_NO_TLS1_1",
        "OPENSSL_NO_DTLS1",
    ] {
        build.define(def, None);
    }
    build.define("TORRENT_ABI_VERSION", "100").define("TORRENT_USE_RTC", "0");
    if windows {
        for def in ["BOOST_ASIO_ENABLE_CANCELIO", "WIN32_LEAN_AND_MEAN", "_CRT_SECURE_NO_DEPRECATE"] {
            build.define(def, None);
        }
        build.flag("/EHsc").flag("/utf-8");
    }
    build.compile("t7shim");

    println!("cargo:rustc-link-search=native={}", lib.display());
    // Boost's file names carry the toolset and version, so take whatever is there.
    let mut libs: Vec<String> = std::fs::read_dir(&lib)
        .expect("lib folder")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|name| {
            if windows {
                name.strip_suffix(".lib").map(String::from)
            } else {
                name.strip_prefix("lib")?.strip_suffix(".a").map(String::from)
            }
        })
        .filter(|n| n.starts_with("boost_"))
        .collect();
    libs.sort();
    println!("cargo:rustc-link-lib=static=torrent-rasterbar");
    for name in &libs {
        println!("cargo:rustc-link-lib=static={name}");
    }
    if windows {
        println!("cargo:rustc-link-lib=static=libssl");
        println!("cargo:rustc-link-lib=static=libcrypto");
        for sys in ["bcrypt", "mswsock", "ws2_32", "iphlpapi", "crypt32", "advapi32", "user32"] {
            println!("cargo:rustc-link-lib={sys}");
        }
    } else {
        println!("cargo:rustc-link-lib=static=ssl");
        println!("cargo:rustc-link-lib=static=crypto");
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=dl");
    }

    for f in ["src/ffi.rs", "cpp/shim.cpp", "cpp/shim.h"] {
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rerun-if-env-changed=T7_VCPKG");
}
