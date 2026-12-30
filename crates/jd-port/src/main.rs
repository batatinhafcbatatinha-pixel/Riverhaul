use base64::{engine::general_purpose::STANDARD, Engine as _};
use regex::Regex;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use std::{collections::BTreeSet, error::Error, fs, path::Path};
use tree_sitter::{Node, Parser};

fn visit(
    node: Node,
    src: &str,
    domains: &mut BTreeSet<String>,
    patterns: &mut BTreeSet<String>,
    base: &mut String,
    limits: &mut Vec<String>,
) {
    let text = &src[node.byte_range()];
    match node.kind() {
        "superclass" if base.is_empty() => {
            *base = text.trim_start_matches("extends").trim().to_string()
        }
        "string_literal" => {
            if let Ok(s) = serde_json::from_str::<String>(text) {
                if s.starts_with("http") && s.contains('\\') {
                    patterns.insert(s);
                } else if s.contains('.')
                    && s.split('.').all(|part| {
                        !part.is_empty()
                            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    && !s.ends_with(".java")
                {
                    domains.insert(s.to_ascii_lowercase());
                }
            }
        }
        "method_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                let name = &src[n.byte_range()];
                if name.to_ascii_lowercase().contains("max")
                    && (name.contains("Chunk") || name.contains("Simultan"))
                {
                    if let Some(body) = node.child_by_field_name("body") {
                        limits.push(format!("{} {}", name, &src[body.byte_range()]));
                    }
                }
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        visit(child, src, domains, patterns, base, limits)
    }
}
fn inventory(parser: &mut Parser, src: &str) -> Value {
    let tree = parser.parse(src, None).unwrap();
    let (mut domains, mut patterns, mut base, mut limits) = Default::default();
    visit(
        tree.root_node(),
        src,
        &mut domains,
        &mut patterns,
        &mut base,
        &mut limits,
    );
    json!({"domains":domains,"patterns":patterns,"base":base,"limits":limits,"parse_errors":tree.root_node().has_error()})
}
fn convert(name: &str, src: &str, info: &Value) -> String {
    let manifest = json!({"id":name.to_ascii_lowercase(),"name":name,"version":"0.1.0","domains":info["domains"],"patterns":info["patterns"],"author":"JDownloader contributors"});
    let mut js=format!("// GPL-3.0-or-later | JDownloader | {name}.java\nexport const manifest = {manifest};\nexport async function resolve(link, ctx) {{\n  let page;\n");
    let page =
        Regex::new(r#"^br\.getPage\((link\.getPluginPatternMatcher\(\)|"(?:[^"\\]|\\.)*")\);$"#)
            .unwrap();
    let regex = Regex::new(
        r#"^(?:final )?String (\w+) = br\.getRegex\(("(?:[^"\\]|\\.)*")\)\.getMatch\(0\);$"#,
    )
    .unwrap();
    for line in src.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(c) = page.captures(line) {
            let expr = if c[1].starts_with("link.") {
                "link.url"
            } else {
                &c[1]
            };
            js.push_str(&format!("  page = await ctx.http.get({expr});\n"));
        } else if let Some(c) = regex.captures(line) {
            js.push_str(&format!(
                "  const {} = ctx.regex(page.text, {});\n",
                &c[1], &c[2]
            ));
        } else {
            js.push_str(&format!(
                "  // TODO(port) {}\n",
                line.replace(['\u{2028}', '\u{2029}'], " ")
            ))
        }
    }
    js.push_str("  throw new Error('Porte incompleto. Revise os TODO(port).');\n}\n");
    js
}

const MAX_ENVELOPE: usize = 8 * 1024 * 1024;

fn parse_seed(text: &str) -> Result<[u8; 32], Box<dyn Error>> {
    let s = text.trim();
    let bytes = if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        (0..32)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        STANDARD.decode(s)?
    };
    bytes
        .try_into()
        .map_err(|_| "a chave deve ter 32 bytes (64 hexadecimais ou Base64)".into())
}

fn build_envelope(
    revision: u64,
    plugins: &[String],
    seed: &[u8; 32],
) -> Result<Vec<u8>, Box<dyn Error>> {
    if revision == 0 {
        return Err("a revisão do catálogo deve ser positiva".into());
    }
    if plugins.len() > 500 {
        return Err("o catálogo aceita no máximo 500 módulos".into());
    }
    let payload = serde_json::to_vec(&json!({"revision": revision, "plugins": plugins}))?;
    let signer = Ed25519KeyPair::from_seed_unchecked(seed)
        .map_err(|_| "chave de assinatura Ed25519 inválida")?;
    let envelope = serde_json::to_vec(&json!({
        "payload": STANDARD.encode(&payload),
        "signature": STANDARD.encode(signer.sign(&payload).as_ref()),
    }))?;
    if envelope.len() > MAX_ENVELOPE {
        return Err("catálogo maior que o limite de 8 MiB".into());
    }
    Ok(envelope)
}

fn sign_catalog(
    dir: &Path,
    revision: u64,
    output: &Path,
    seed: &[u8; 32],
) -> Result<(), Box<dyn Error>> {
    let mut files = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .filter(|n| n.to_string_lossy().ends_with(".js"))
        .collect::<Vec<_>>();
    files.sort();
    let mut plugins = Vec::with_capacity(files.len());
    for name in files {
        plugins.push(fs::read_to_string(dir.join(name))?);
    }
    let data = build_envelope(revision, &plugins, seed)?;
    fs::write(output, data)?;
    Ok(())
}

fn generate_key() -> Result<(), Box<dyn Error>> {
    let rng = SystemRandom::new();
    let mut seed = [0u8; 32];
    rng.fill(&mut seed)
        .map_err(|_| "falha ao gerar a chave aleatória")?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|_| "falha ao derivar a chave Ed25519")?;
    let hex: String = seed.iter().map(|b| format!("{b:02x}")).collect();
    println!("RIVERHAUL_CATALOG_KEY={hex}");
    println!(
        "plugin_public_key={}",
        STANDARD.encode(pair.public_key().as_ref())
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    if mode == "catalog-key" {
        return generate_key();
    }
    if mode == "catalog" {
        let revision = args
            .next()
            .ok_or("jd-port catalog REVISAO PASTA_DE_PLUGINS SAIDA")?
            .parse::<u64>()?;
        let dir = args
            .next()
            .ok_or("jd-port catalog REVISAO PASTA_DE_PLUGINS SAIDA")?;
        let output = args
            .next()
            .ok_or("jd-port catalog REVISAO PASTA_DE_PLUGINS SAIDA")?;
        let key = std::env::var("RIVERHAUL_CATALOG_KEY")
            .map_err(|_| "defina RIVERHAUL_CATALOG_KEY (semente Ed25519 de 32 bytes)")?;
        let seed = parse_seed(&key)?;
        return sign_catalog(Path::new(&dir), revision, Path::new(&output), &seed);
    }
    let input = args
        .next()
        .ok_or("jd-port inventory PASTA | convert ARQUIVO.java")?;
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_java::LANGUAGE.into())?;
    if mode != "convert" && mode != "inventory" {
        return Err("modo inválido".into());
    }
    for file in walkdir::WalkDir::new(input).sort_by_file_name() {
        let file = file?;
        let p = file.path();
        if !file.file_type().is_file() || p.extension().is_none_or(|s| s != "java") {
            continue;
        }
        let src = fs::read_to_string(p)?;
        let mut info = inventory(&mut parser, &src);
        if mode == "convert" {
            println!(
                "{}",
                convert(&p.file_stem().unwrap().to_string_lossy(), &src, &info)
            );
        } else {
            info["file"] = json!(p);
            println!("{info}")
        }
    }
    Ok(())
}
#[test]
fn reads_java() {
    let mut p = Parser::new();
    p.set_language(&tree_sitter_java::LANGUAGE.into()).unwrap();
    let src="class Demo extends XFileSharingProBasic {\n String host=\"example.org\";\n void run(){\nbr.getPage(link.getPluginPatternMatcher());\nString u = br.getRegex(\"(abc)\").getMatch(0);\n}\n}";
    let meta = inventory(&mut p, src);
    assert_eq!(meta["domains"][0], "example.org");
    assert_eq!(meta["base"], "XFileSharingProBasic");
    let js = convert("Demo", src, &meta);
    assert!(js.contains("ctx.http.get(link.url)") && js.contains("ctx.regex"));
}

#[test]
fn signed_catalog_envelope() {
    use ring::signature::{UnparsedPublicKey, ED25519};
    let seed = [7u8; 32];
    let plugins = vec!["export const manifest={id:\"a\"}".to_string()];
    let data = build_envelope(3, &plugins, &seed).unwrap();
    let env: Value = serde_json::from_slice(&data).unwrap();
    let payload = STANDARD.decode(env["payload"].as_str().unwrap()).unwrap();
    let signature = STANDARD.decode(env["signature"].as_str().unwrap()).unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    UnparsedPublicKey::new(&ED25519, pair.public_key().as_ref())
        .verify(&payload, &signature)
        .unwrap();
    let release: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(release["revision"], 3);
    assert_eq!(release["plugins"][0], plugins[0]);
    assert!(build_envelope(0, &plugins, &seed).is_err());
    assert_eq!(parse_seed("07".repeat(32).as_str()).unwrap(), [7u8; 32]);
    assert_eq!(parse_seed(&STANDARD.encode(seed)).unwrap(), seed);
    assert!(parse_seed("curta").is_err());
}
