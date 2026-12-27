//! Links OpenSSL. `OPENSSL_LIB_DIR` or `OPENSSL_DIR` says where it is, if that isn't where the linker looks.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OPENSSL_LIB_DIR");
    println!("cargo:rerun-if-env-changed=OPENSSL_DIR");
    if std::env::var("CARGO_FEATURE_TLS").is_err() {
        return;
    }
    let mut folders = Vec::new();
    if let Ok(folder) = std::env::var("OPENSSL_LIB_DIR") {
        folders.push(folder);
    } else if let Ok(folder) = std::env::var("OPENSSL_DIR") {
        folders.push(format!("{}/lib64", folder));
        folders.push(format!("{}/lib", folder));
    } else if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // macOS has no OpenSSL of its own. These are where Homebrew and MacPorts put it.
        folders.push("/opt/homebrew/opt/openssl@3/lib".to_string());
        folders.push("/usr/local/opt/openssl@3/lib".to_string());
        folders.push("/opt/local/libexec/openssl3/lib".to_string());
    }
    for folder in folders.iter() {
        if Path::new(folder).is_dir() {
            println!("cargo:rustc-link-search=native={}", folder);
        }
    }
    println!("cargo:rustc-link-lib=ssl");
    println!("cargo:rustc-link-lib=crypto");
}
