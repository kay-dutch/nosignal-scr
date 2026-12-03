//! Compiles the one-line `os_log` shim (a C macro, so not callable from
//! Rust directly) that mirrors the saver's log lines to the unified log.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/oslog.c");
        cc::Build::new()
            .file("src/oslog.c")
            // The SDK's os_log macro uses an attribute older compilers warn about.
            .flag("-Wno-unknown-attributes")
            .compile("nosignal_oslog");
    }
}
