use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ring::signature::{UnparsedPublicKey, ED25519};
use std::{collections::HashSet, io::Write};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const MAX: usize = 8 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(serde::Deserialize)]
struct Release {
    revision: u64,
    plugins: Vec<String>,
}

impl Registry {
    fn install_signed(
        &self,
        data: &[u8],
        key: &str,
        cache: Option<&Path>,
    ) -> Result<Vec<PluginInfo>> {
        if data.len() > MAX {
            return Err("catálogo muito grande".into());
        }
        let env: Envelope = serde_json::from_slice(data)?;
        let bytes = STANDARD.decode(env.payload)?;
        UnparsedPublicKey::new(&ED25519, STANDARD.decode(key)?)
            .verify(&bytes, &STANDARD.decode(env.signature)?)
            .map_err(|_| "assinatura do catálogo inválida")?;
        let release: Release = serde_json::from_slice(&bytes)?;
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        if release.revision == 0 || release.plugins.len() > 500 {
            return Err("catálogo inválido".into());
        }
        for (index, src) in release.plugins.iter().enumerate() {
            let p = JsPlugin::load(&format!("signed-{index}.js"), src, self.env.clone())
                .map_err(|e| e.to_string())?;
            if !seen.insert(p.manifest().id.clone()) {
                return Err("id repetido".into());
            }
            entries.push(Entry {
                plugin: Arc::new(p),
                source: Source::Signed,
            });
        }
        let mut signed = self.signed.lock().unwrap();
        if release.revision < signed.0 {
            return Err("revisão anterior à instalada".into());
        }
        if release.revision == signed.0 {
            return Ok(vec![]);
        }
        if let Some(path) = cache {
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or("cache inválido")?)?;
            tmp.write_all(data)?;
            tmp.as_file().sync_all()?;
            tmp.persist(path)?;
        }
        let loaded = entries
            .iter()
            .map(|e| PluginInfo::of(&*e.plugin, Source::Signed))
            .collect();
        *signed = (release.revision, entries);
        drop(signed);
        self.publish();
        Ok(loaded)
    }

    pub fn cached_release(&self, cache: &Path, key: &str) -> Result<()> {
        if cache.try_exists()? {
            self.install_signed(&std::fs::read(cache)?, key, None)?;
        }
        Ok(())
    }

    pub async fn update_signed(
        self: Arc<Self>,
        url: String,
        key: String,
        cache: PathBuf,
    ) -> Result<Vec<PluginInfo>> {
        let mut response = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .https_only(true)
            .build()?
            .get(url)
            .send()
            .await?
            .error_for_status()?;
        let mut data = vec![];
        while let Some(chunk) = response.chunk().await? {
            if data.len() + chunk.len() > MAX {
                return Err("catálogo muito grande".into());
            }
            data.extend_from_slice(&chunk);
        }
        tokio::task::spawn_blocking(move || self.install_signed(&data, &key, Some(&cache))).await?
    }
}
#[test]
fn signature_and_rollback() {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let signer = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
    let key = STANDARD.encode(signer.public_key().as_ref());
    let reg = Registry::with_builtins(
        crate::js::tests::env_with(crate::js::tests::Fake::default()),
        &[],
    );
    let make = |revision: u64| {
        let src = r#"export const manifest={id:"signed",version:"1",domains:["example.org"],patterns:["https://example"]};export function resolve(link){return link.url}"#;
        let bytes =
            serde_json::to_vec(&serde_json::json!({"revision":revision,"plugins":[src]})).unwrap();
        serde_json::to_vec(&serde_json::json!({"payload":STANDARD.encode(&bytes),"signature":STANDARD.encode(signer.sign(&bytes).as_ref())})).unwrap()
    };
    assert!(reg.install_signed(&make(2), "AAAA", None).is_err());
    reg.install_signed(&make(2), &key, None).unwrap();
    assert!(reg.install_signed(&make(1), &key, None).is_err());
    assert_eq!(reg.list()[0].source, Source::Signed);
}
