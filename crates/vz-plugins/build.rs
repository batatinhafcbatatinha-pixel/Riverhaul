//! Embute todos os `plugins/*.js` do repositório (os plugins que vêm com o
//! programa). Um arquivo novo na pasta entra sem mexer em código.

use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("pasta plugins/")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".js"))
        .collect();
    files.sort();
    let mut out = String::from("pub const SOURCES: &[(&str, &str)] = &[\n");
    for f in &files {
        let path = dir.join(f).canonicalize().unwrap();
        println!("cargo:rerun-if-changed={}", path.display());
        out.push_str(&format!(
            "    ({f:?}, include_str!({:?})),\n",
            path.to_string_lossy()
        ));
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("builtin_sources.rs");
    std::fs::write(dest, out).unwrap();
}
