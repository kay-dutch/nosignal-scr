//! Test cards and billboards compiled into the binary: every PNG or JPEG in
//! `assets/testcards` at build time (see `build.rs`).

/// An embedded image: a short name and its PNG or JPEG bytes.
#[derive(Debug, Clone, Copy)]
pub struct Asset {
    /// Name shown in logs and dumps, from the file name.
    pub name: &'static str,
    /// The encoded image file.
    pub bytes: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/pictures.rs"));
