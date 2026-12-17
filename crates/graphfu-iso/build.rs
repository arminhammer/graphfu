//! Index the vendored flat artwork under `artwork/<collection>/<name>.svg`.
use std::{env, fmt::Write as _, fs, io, path::Path};

fn main() -> io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("artwork");
    println!("cargo:rerun-if-changed={}", root.display());
    let out = Path::new(&env::var("OUT_DIR").map_err(io::Error::other)?).join("artwork.rs");
    if env::var_os("CARGO_FEATURE_ARTWORK").is_none() {
        return fs::write(out, "&[]");
    }
    let mut entries = Vec::new();
    for collection in fs::read_dir(&root)? {
        let collection = collection?.path();
        if !collection.is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", collection.display());
        let prefix = collection
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::other("non-UTF-8 collection name"))?
            .to_owned();
        for file in fs::read_dir(&collection)? {
            let path = file?.path();
            if path.extension().is_some_and(|e| e == "svg") {
                let name = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| io::Error::other("non-UTF-8 artwork name"))?;
                entries.push((format!("{prefix}/{name}"), path));
            }
        }
    }
    entries.sort();
    let mut table = String::from("&[\n");
    for (id, path) in entries {
        writeln!(table, "    ({id:?}, include_str!({:?})),", path.display()).unwrap_or_default();
    }
    table.push(']');
    fs::write(out, table)
}
