//! Puts the built web viewer into the binary (D-ui-2): every file of `viewer/` (made by `pnpm --dir web/viewer
//! build` and committed, so a build of the server needs no Node) becomes a row of `FILES` in `ui.rs`.
//! `viewer/index.html` is served at `/`, every other file at its own path (`viewer/ui/x.js` at `/ui/x.js`).

use std::path::{Path, PathBuf};

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("viewer");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files = Vec::new();
    walk(&dir, &dir, &mut files);
    files.sort();
    assert!(files.iter().any(|(rel, _)| rel == "index.html"), "{}: no index.html. Build the viewer: pnpm --dir web/viewer build", dir.display());
    let mut out = String::from("/// Path, content type, body: the built viewer (`crates/server/viewer/`, made by build.rs).\npub const FILES: &[(&str, &str, &[u8])] = &[\n");
    for (rel, abs) in files {
        let path = if rel == "index.html" { "/".to_string() } else { format!("/{rel}") };
        let mime = match rel.rsplit('.').next().unwrap_or("") {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "svg" => "image/svg+xml",
            "woff2" => "font/woff2",
            "txt" => "text/plain; charset=utf-8",
            _ => panic!("viewer/{rel}: no content type for this kind of file (build.rs)"),
        };
        out += &format!("    ({path:?}, {mime:?}, include_bytes!({:?})),\n", abs.display().to_string());
    }
    out += "];\n";
    std::fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("viewer_files.rs"), out).unwrap();
}

/// Every file under `dir`, with its path relative to `root` (`/` between parts). Names that start with a dot
/// (`.DS_Store`) are left out, as in the stamp (`web/viewer/stamp.mjs`).
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}. Build the viewer: pnpm --dir web/viewer build", dir.display())) {
        let path = entry.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap().components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            out.push((rel, path));
        }
    }
}
