//! Registro dos plugins ativos e recarga ao vivo da pasta `plugins/`.
//!
//! - Plugins embutidos vêm com o programa ([`crate::builtin`]).
//! - Plugins da pasta do usuário substituem um embutido com o mesmo `id`.
//! - Quando um arquivo muda, só ele é recompilado. Se o arquivo novo tiver
//!   erro, a versão anterior continua valendo e o erro é informado.
//! - A troca é atômica (`arc-swap`): quem já pegou um plugin (um download em
//!   andamento) termina com ele; as próximas buscas já veem o novo.

use crate::js::{Env, JsPlugin};
use crate::HostPlugin;
use arc_swap::ArcSwap;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
mod signed;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Builtin,
    Signed,
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub domains: Vec<String>,
    pub source: Source,
}

impl PluginInfo {
    fn of(p: &dyn HostPlugin, source: Source) -> Self {
        let m = p.manifest();
        Self {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            author: m.author.clone(),
            domains: m.domains.clone(),
            source,
        }
    }
}

/// O que mudou numa recarga.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReloadReport {
    /// Carregados ou atualizados.
    pub loaded: Vec<PluginInfo>,
    /// Ids que saíram (arquivo apagado).
    pub removed: Vec<String>,
    /// `(arquivo, erro)`: a versão anterior, se havia, continua ativa.
    pub errors: Vec<(PathBuf, String)>,
}

impl ReloadReport {
    pub fn is_empty(&self) -> bool {
        self.loaded.is_empty() && self.removed.is_empty() && self.errors.is_empty()
    }
}

#[derive(Clone)]
struct Entry {
    plugin: Arc<dyn HostPlugin>,
    source: Source,
}

pub struct Registry {
    env: Arc<Env>,
    builtin: Vec<Entry>,
    signed: Mutex<(u64, Vec<Entry>)>,
    /// Última versão boa de cada arquivo da pasta do usuário.
    files: Mutex<BTreeMap<PathBuf, Arc<JsPlugin>>>,
    errors: Mutex<BTreeMap<PathBuf, String>>,
    active: ArcSwap<Vec<Entry>>,
}

impl Registry {
    /// Com os plugins embutidos.
    pub fn new(env: Arc<Env>) -> Self {
        let mut reg = Self::with_builtins(env, crate::builtin::SOURCES);
        crate::templates::register(&mut reg);
        reg
    }

    /// `builtins`: `(nome do arquivo, código)`. Um embutido quebrado é bug
    /// do programa: aparece em [`Registry::errors`] e fica de fora.
    pub fn with_builtins(env: Arc<Env>, builtins: &[(&str, &str)]) -> Self {
        let mut builtin = Vec::new();
        let mut errors = BTreeMap::new();
        for (file, src) in builtins {
            match JsPlugin::load(file, src, env.clone()) {
                Ok(p) => builtin.push(Entry {
                    plugin: Arc::new(p.builtin()),
                    source: Source::Builtin,
                }),
                Err(e) => {
                    errors.insert(PathBuf::from(file), e.to_string());
                }
            }
        }
        let r = Self {
            env,
            builtin,
            signed: Default::default(),
            files: Mutex::default(),
            errors: Mutex::new(errors),
            active: ArcSwap::from_pointee(Vec::new()),
        };
        r.publish();
        r
    }

    /// Acrescenta um plugin nativo (Rust) aos embutidos.
    pub fn add_native(&mut self, p: Arc<dyn HostPlugin>) {
        self.builtin.push(Entry {
            plugin: p,
            source: Source::Builtin,
        });
        self.publish();
    }

    /// Plugin que cuida da URL. Os da pasta do usuário têm preferência.
    pub fn find(&self, url: &str) -> Option<Arc<dyn HostPlugin>> {
        self.active
            .load()
            .iter()
            .find(|e| e.plugin.accepts(url))
            .map(|e| e.plugin.clone())
    }

    /// Plugin responsável pelo host (para limites por site).
    pub fn for_host(&self, host: &str) -> Option<Arc<dyn HostPlugin>> {
        self.active
            .load()
            .iter()
            .find(|e| e.plugin.manifest().covers_host(host))
            .map(|e| e.plugin.clone())
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        self.active
            .load()
            .iter()
            .map(|e| PluginInfo::of(&*e.plugin, e.source.clone()))
            .collect()
    }

    /// Arquivos com erro agora (a versão anterior pode estar ativa).
    pub fn errors(&self) -> Vec<(PathBuf, String)> {
        self.errors
            .lock()
            .unwrap()
            .iter()
            .map(|(p, e)| (p.clone(), e.clone()))
            .collect()
    }

    /// Lê todos os `.js` da pasta (cria a pasta se não existir).
    pub fn load_dir(&self, dir: &Path) -> ReloadReport {
        let _ = std::fs::create_dir_all(dir);
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| is_plugin_file(p))
                    .collect()
            })
            .unwrap_or_default();
        // Arquivos que sumiram desde a última leitura.
        paths.extend(
            self.files
                .lock()
                .unwrap()
                .keys()
                .filter(|p| p.parent() == Some(dir) && !p.exists())
                .cloned(),
        );
        self.reload_paths(&paths)
    }

    /// Recarrega só estes arquivos (criados, alterados ou apagados).
    pub fn reload_paths(&self, paths: &[PathBuf]) -> ReloadReport {
        let mut report = ReloadReport::default();
        let mut paths: Vec<&PathBuf> = paths.iter().filter(|p| is_plugin_file(p)).collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let mut files = self.files.lock().unwrap();
            let mut errors = self.errors.lock().unwrap();
            if !path.exists() {
                errors.remove(path);
                if let Some(old) = files.remove(path) {
                    report.removed.push(old.manifest().id.clone());
                }
                continue;
            }
            let loaded = read_settled(path)
                .map_err(|e| format!("não foi possível ler: {e}"))
                .and_then(|src| {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    JsPlugin::load(&name, &src, self.env.clone()).map_err(|e| e.to_string())
                })
                .and_then(|p| {
                    let id = &p.manifest().id;
                    match files
                        .iter()
                        .find(|(other, q)| *other != path && q.manifest().id == *id)
                    {
                        Some((other, _)) => Err(format!(
                            "o id \"{id}\" já é usado por {}",
                            other.file_name().unwrap_or_default().to_string_lossy()
                        )),
                        None => Ok(p),
                    }
                });
            match loaded {
                Ok(p) => {
                    errors.remove(path);
                    report
                        .loaded
                        .push(PluginInfo::of(&p, Source::File(path.clone())));
                    files.insert(path.clone(), Arc::new(p));
                }
                Err(e) => {
                    errors.insert(path.clone(), e.clone());
                    report.errors.push((path.clone(), e));
                }
            }
        }
        self.publish();
        report
    }

    /// Monta a lista ativa: usuário primeiro, depois os embutidos que não
    /// foram substituídos.
    fn publish(&self) {
        let files = self.files.lock().unwrap();
        let mut list: Vec<Entry> = files
            .iter()
            .map(|(path, p)| Entry {
                plugin: p.clone() as Arc<dyn HostPlugin>,
                source: Source::File(path.clone()),
            })
            .collect();
        let signed = self.signed.lock().unwrap();
        for b in signed.1.iter().chain(&self.builtin) {
            if !list
                .iter()
                .any(|e| e.plugin.manifest().id == b.plugin.manifest().id)
            {
                list.push(b.clone());
            }
        }
        self.active.store(Arc::new(list));
    }

    /// Vigia a pasta e recarrega o que mudar. `on_report` recebe cada
    /// recarga que mudou algo. A vigilância dura enquanto o
    /// [`PluginWatcher`] existir.
    pub fn watch(
        self: &Arc<Self>,
        dir: &Path,
        on_report: impl Fn(ReloadReport) + Send + 'static,
    ) -> Result<PluginWatcher, String> {
        use notify::{RecursiveMode, Watcher};
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let mut w = notify::recommended_watcher(tx).map_err(|e| e.to_string())?;
        w.watch(dir, RecursiveMode::NonRecursive)
            .map_err(|e| e.to_string())?;
        let reg = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("riverhaul-plugins".into())
            .spawn(move || {
                // Editores salvam em várias etapas (temporário, renomeia):
                // junta os eventos de um instante antes de recarregar.
                while let Ok(first) = rx.recv() {
                    let mut paths: Vec<PathBuf> = Vec::new();
                    let mut push = |r: notify::Result<notify::Event>| {
                        if let Ok(ev) = r {
                            paths.extend(ev.paths);
                        }
                    };
                    push(first);
                    while let Ok(more) = rx.recv_timeout(Duration::from_millis(250)) {
                        push(more);
                    }
                    let Some(reg) = reg.upgrade() else { return };
                    let report = reg.reload_paths(&paths);
                    if !report.is_empty() {
                        on_report(report);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(PluginWatcher { _w: Box::new(w) })
    }
}

/// Mantém a pasta vigiada; parar = descartar.
pub struct PluginWatcher {
    _w: Box<dyn notify::Watcher + Send>,
}

fn is_plugin_file(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("js"))
        && !p
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

/// Lê o arquivo; se outro programa ainda está escrevendo, tenta de novo.
fn read_settled(p: &Path) -> std::io::Result<String> {
    let mut last = None;
    for _ in 0..5 {
        match std::fs::read_to_string(p) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    Err(last.unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{Http, Session};
    use crate::storage::Storage;

    struct NoNet;
    impl Http for NoNet {
        fn session(&self) -> Box<dyn Session> {
            struct S;
            impl Session for S {
                fn send(
                    &mut self,
                    _: crate::http::Request,
                ) -> Result<crate::http::Response, String> {
                    Err("sem rede nos testes".into())
                }
            }
            Box::new(S)
        }
    }

    fn env() -> Arc<Env> {
        Arc::new(Env::new(Arc::new(NoNet), Arc::new(Storage::in_memory())))
    }

    fn plugin(id: &str, version: &str, domain: &str) -> String {
        format!(
            r#"export const manifest = {{ id: "{id}", version: "{version}", domains: ["{domain}"],
                 patterns: ["https?://{domain}/.+"] }};
               export async function resolve(link) {{ return link.url + "?v={version}"; }}"#
        )
    }

    #[test]
    fn user_files_override_builtins_and_errors_keep_old_version() {
        let builtin = plugin("a", "1", "a.com");
        let reg = Registry::with_builtins(env(), &[("a.js", &builtin)]);
        assert_eq!(reg.list()[0].source, Source::Builtin);

        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.js");
        std::fs::write(&f, plugin("a", "2", "a.com")).unwrap();
        let r = reg.load_dir(d.path());
        assert_eq!(r.loaded.len(), 1);
        let list = reg.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].version, "2");
        assert_eq!(list[0].source, Source::File(f.clone()));

        // Erro de sintaxe: a versão 2 continua e o erro tem a linha.
        std::fs::write(&f, "export const manifest = {\n id: 'a',\n version: \n").unwrap();
        let r = reg.reload_paths(std::slice::from_ref(&f));
        assert_eq!(r.errors.len(), 1, "{r:?}");
        assert!(r.errors[0].1.contains("linha"), "{}", r.errors[0].1);
        assert_eq!(reg.list()[0].version, "2");
        assert_eq!(reg.errors().len(), 1);

        // Corrigido: erro some.
        std::fs::write(&f, plugin("a", "3", "a.com")).unwrap();
        reg.reload_paths(std::slice::from_ref(&f));
        assert_eq!(reg.list()[0].version, "3");
        assert!(reg.errors().is_empty());

        // Apagado: volta o embutido.
        std::fs::remove_file(&f).unwrap();
        let r = reg.load_dir(d.path());
        assert_eq!(r.removed, vec!["a"]);
        assert_eq!(reg.list()[0].source, Source::Builtin);
    }

    #[test]
    fn find_by_url_and_host() {
        let reg = Registry::with_builtins(env(), &[]);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("x.js"), plugin("x", "1", "x.com")).unwrap();
        std::fs::write(d.path().join("y.js"), plugin("x", "1", "y.com")).unwrap();
        std::fs::write(d.path().join("leia.txt"), "não é plugin").unwrap();
        let r = reg.load_dir(d.path());
        // Mesmo id em dois arquivos: o segundo é recusado.
        assert_eq!(r.loaded.len(), 1);
        assert!(r.errors[0].1.contains("já é usado"), "{:?}", r.errors);
        assert!(reg.find("https://x.com/f/1").is_some());
        assert!(reg.find("https://z.com/f/1").is_none());
        assert!(reg.for_host("cdn.x.com").is_some());
    }

    #[test]
    fn watcher_reloads_edited_file() {
        let reg = Arc::new(Registry::with_builtins(env(), &[]));
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("w.js");
        std::fs::write(&f, plugin("w", "1", "w.com")).unwrap();
        reg.load_dir(d.path());
        let (tx, rx) = std::sync::mpsc::channel();
        let _w = reg
            .watch(d.path(), move |r| {
                let _ = tx.send(r);
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(&f, plugin("w", "2", "w.com")).unwrap();
        let t = std::time::Instant::now();
        loop {
            let r = rx.recv_timeout(Duration::from_secs(10)).expect("recarga");
            if r.loaded.iter().any(|p| p.version == "2") {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(10));
        }
        assert_eq!(reg.list()[0].version, "2");
    }
}
