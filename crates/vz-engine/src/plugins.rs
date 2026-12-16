//! Liga o registro de plugins ([`vz_plugins::Registry`]) ao engine.

use crate::resolve::{Direct, Expanded, Resolved, Resolver};
use async_trait::async_trait;
use std::sync::Arc;
use vz_core::model::Link;
use vz_plugins::Registry;

/// Usa o plugin que reconhece a URL; sem plugin, a URL já é o arquivo.
pub struct PluginResolver {
    reg: Arc<Registry>,
}

impl PluginResolver {
    pub fn new(reg: Arc<Registry>) -> Self {
        Self { reg }
    }
}

#[async_trait]
impl Resolver for PluginResolver {
    async fn resolve(&self, link: &Link) -> Result<Resolved, String> {
        match self.reg.find(&link.url) {
            Some(p) if p.manifest().matches(&link.url) => {
                p.resolve(link).await.map_err(|e| e.to_string())
            }
            _ => Direct.resolve(link).await,
        }
    }

    fn accepts(&self, url: &str) -> bool {
        self.reg.find(url).is_some()
    }

    fn host_slots(&self, host: &str) -> Option<usize> {
        self.reg
            .for_host(host)
            .and_then(|p| p.manifest().max_downloads.map(usize::from))
    }

    fn expands(&self, url: &str) -> bool {
        self.reg.find(url).is_some_and(|p| p.expands(url))
    }

    async fn expand(&self, link: &Link) -> Result<Vec<Expanded>, String> {
        match self.reg.find(&link.url) {
            Some(p) if p.expands(&link.url) => p.expand(link).await.map_err(|e| e.to_string()),
            _ => Err("nenhum plugin expande este link".into()),
        }
    }
}
