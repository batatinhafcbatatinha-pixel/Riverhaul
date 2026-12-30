//! Compila as telas com a tradução para o inglês embutida. O catálogo é o
//! mesmo das mensagens (`vz-core/lang/en.txt`); aqui ele vira o `.po` que o
//! Slint lê. Texto de tela sem tradução derruba a compilação.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;

const CATALOG: &str = "../vz-core/lang/en.txt";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={CATALOG}");
    let catalog = std::fs::read_to_string(CATALOG).expect("ler o catálogo");
    let english: BTreeMap<&str, &str> = catalog
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(" => "))
        .collect();

    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut po = String::from(
        "msgid \"\"\nmsgstr \"\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\"Language: en\\n\"\n",
    );
    let mut missing = Vec::new();
    for text in screen_texts() {
        match english.get(text.as_str()) {
            Some(en) => write!(po, "\nmsgid {}\nmsgstr {}\n", quote(&text), quote(en)).unwrap(),
            None => missing.push(text),
        }
    }
    assert!(
        missing.is_empty(),
        "textos das telas sem tradução em {CATALOG}: {missing:#?}"
    );

    let lang = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("lang");
    let dir = lang.join("en").join("LC_MESSAGES");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("vz-ui.po"), po).unwrap();

    let cfg = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations(lang)
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", cfg).expect("compilar a interface Slint");
}

/// Todos os `@tr("…")` das telas, sem repetir.
fn screen_texts() -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for f in std::fs::read_dir("ui").unwrap() {
        let source = std::fs::read_to_string(f.unwrap().path()).unwrap();
        for part in source.split("@tr(\"").skip(1) {
            let mut text = String::new();
            let mut chars = part.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => text.extend(chars.next()),
                    c => text.push(c),
                }
            }
            out.insert(text);
        }
    }
    out
}
