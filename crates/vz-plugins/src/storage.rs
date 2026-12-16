//! `ctx.storage`: chave e valor de cada plugin, salvo em `<pasta>/<id>.json`.
//!
//! Serve para guardar o que vale entre chamadas (um token de API, por
//! exemplo). Cada plugin só enxerga o próprio arquivo.

use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::Mutex;

/// Tamanho máximo do arquivo de um plugin.
pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Debug, Default)]
pub struct Storage {
    /// `None`: só em memória (testes).
    dir: Option<PathBuf>,
    mem: Mutex<std::collections::HashMap<String, Map<String, Value>>>,
}

impl Storage {
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            mem: Mutex::default(),
        }
    }

    pub fn in_memory() -> Self {
        Self::default()
    }

    fn load(&self, plugin: &str) -> Map<String, Value> {
        if let Some(m) = self.mem.lock().unwrap().get(plugin) {
            return m.clone();
        }
        let m = self
            .dir
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join(format!("{plugin}.json"))).ok())
            .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
            .unwrap_or_default();
        self.mem
            .lock()
            .unwrap()
            .insert(plugin.to_string(), m.clone());
        m
    }

    pub fn get(&self, plugin: &str, key: &str) -> Option<Value> {
        self.load(plugin).get(key).cloned()
    }

    /// `None` apaga a chave.
    pub fn set(&self, plugin: &str, key: &str, value: Option<Value>) -> Result<(), String> {
        let mut m = self.load(plugin);
        match value {
            Some(v) => {
                m.insert(key.to_string(), v);
            }
            None => {
                m.remove(key);
            }
        }
        let text = serde_json::to_string(&m).map_err(|e| e.to_string())?;
        if text.len() > MAX_BYTES {
            return Err(format!(
                "storage do plugin passou de {} KB",
                MAX_BYTES / 1024
            ));
        }
        if let Some(d) = &self.dir {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            let tmp = d.join(format!("{plugin}.json.tmp"));
            std::fs::write(&tmp, &text).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, d.join(format!("{plugin}.json"))).map_err(|e| e.to_string())?;
        }
        self.mem.lock().unwrap().insert(plugin.to_string(), m);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_per_plugin() {
        let d = tempfile::tempdir().unwrap();
        let s = Storage::in_dir(d.path().to_path_buf());
        s.set("a", "token", Some(Value::from("x"))).unwrap();
        s.set("b", "token", Some(Value::from(2))).unwrap();
        let again = Storage::in_dir(d.path().to_path_buf());
        assert_eq!(again.get("a", "token"), Some(Value::from("x")));
        assert_eq!(again.get("b", "token"), Some(Value::from(2)));
        again.set("a", "token", None).unwrap();
        assert_eq!(again.get("a", "token"), None);
        let big = "x".repeat(MAX_BYTES);
        assert!(again.set("a", "k", Some(Value::from(big))).is_err());
    }
}
