//! Links OpenSSL. `OPENSSL_LIB_DIR` or `OPENSSL_DIR` says where it is, if that isn't where the linker looks.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OPENSSL_LIB_DIR");
    println!("cargo:rerun-if-env-changed=OPENSSL_DIR");
    if std::env::var("CARGO_FEATURE_TLS").is_err() {
        return;
    }
    let is_windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let mut folders = Vec::new();
    if let Ok(folder) = std::env::var("OPENSSL_LIB_DIR") {
        folders.push(folder);
    } else if let Ok(folder) = std::env::var("OPENSSL_DIR") {
        folders.push(format!("{}/lib/VC/x64/MD", folder));
        folders.push(format!("{}/lib64", folder));
        folders.push(format!("{}/lib", folder));
    } else if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // macOS has no OpenSSL of its own. These are where Homebrew and MacPorts put it.
        folders.push("/opt/homebrew/opt/openssl@3/lib".to_string());
        folders.push("/usr/local/opt/openssl@3/lib".to_string());
        folders.push("/opt/local/libexec/openssl3/lib".to_string());
    } else if is_windows {
        // Where the usual installers put it.
        folders.push("C:/Program Files/OpenSSL/lib/VC/x64/MD".to_string());
        folders.push("C:/Program Files/OpenSSL-Win64/lib/VC/x64/MD".to_string());
    }
    for folder in folders.iter() {
        if Path::new(folder).is_dir() {
            println!("cargo:rustc-link-search=native={}", folder);
        }
    }
    if is_windows {
        // The static ones need no DLL beside the program.
        let is_static = folders.iter().any(|folder| Path::new(folder).join("libssl_static.lib").is_file());
        for name in if is_static { ["libssl_static", "libcrypto_static"] } else { ["libssl", "libcrypto"] } {
            println!("cargo:rustc-link-lib={}", name);
        }
        for name in ["crypt32", "ws2_32", "user32", "advapi32"] {
            println!("cargo:rustc-link-lib={}", name);
        }
        return;
    }
    println!("cargo:rustc-link-lib=ssl");
    println!("cargo:rustc-link-lib=crypto");
}
