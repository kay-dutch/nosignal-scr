//! Embed every PNG/JPEG in `assets/testcards` as a built-in picture, so the
//! set of pictures is curated by editing that folder, not this crate.

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let dir = Path::new(&manifest).join("../../assets/testcards");
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            // Hidden files are not pictures: Finder metadata and the "._"
            // resource forks a macOS archive leaves next to each file.
            let hidden = p
                .file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|n| n.starts_with('.'));
            !hidden
                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
                })
        })
        .collect();
    files.sort();

    let mut out = String::from(
        "/// Every built-in picture, generated from assets/testcards.\npub static PICTURES: &[Asset] = &[\n",
    );
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("picture");
        let name = stem.replace(['_', '-'], " ");
        let abs = std::fs::canonicalize(path).expect("canonical path");
        writeln!(
            out,
            "    Asset {{ name: {name:?}, bytes: include_bytes!({:?}) }},",
            abs.to_str().expect("utf-8 path")
        )
        .expect("write");
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("pictures.rs");
    std::fs::write(&dest, out).expect("writing pictures.rs");
}
