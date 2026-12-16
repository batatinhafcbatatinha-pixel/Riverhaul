//! Fachada do Vazão.
//!
//! [`Engine`] é a única porta de entrada para UI, API e CLI: recebe comandos
//! (adicionar, iniciar, pausar, reordenar…), agenda os downloads respeitando
//! vagas e limites por host, e publica tudo no barramento de eventos.

pub mod plugins;
pub mod resolve;

use resolve::{name_from_url, Direct, Expanded, PluginError, Resolver};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Notify};
use vz_core::config::{Config, Connections, DuplicateAction};
use vz_core::db::{Db, Finished, NewLink};
use vz_core::events::{Bus, Event, NoticeLevel};
use vz_core::fmt::{file_dest, sanitize};
use vz_core::model::{host_of, Checksum, Link, LinkId, LinkState, Package, PackageId, Priority};
use vz_core::order::{self, SortKey};
use vz_core::speed::{simulate_queue, SpeedMeter};
use vz_guard::policy;
use vz_guard::space::Shortage;
use vz_net::{
    Conns, Control, Downloader, NetError, Outcome, Progress, RateLimiter, SpaceCheck, Task,
};

pub use vz_core;
pub use vz_guard;
pub use vz_net;
pub use vz_plugins;

/// Motivo mostrado enquanto um link de lista é expandido.
pub const EXPANDING: &str = "lendo a lista…";
/// Começo do motivo de falha quando o link pede senha (definir a senha do
/// pacote tenta esses links de novo).
pub const PASSWORD_REASON: &str = "precisa de senha";

/// Quantos níveis de lista dentro de lista são seguidos.
const MAX_EXPAND_DEPTH: u8 = 3;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Core(#[from] vz_core::Error),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Um link como a UI precisa: dados do banco + estado ao vivo.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkView {
    pub link: Link,
    /// bytes/s (0 se parado).
    pub speed: f64,
    /// Tempo restante (otimista, pessimista).
    pub eta: Option<(Duration, Duration)>,
    pub connections: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AddResult {
    pub packages: Vec<(PackageId, Vec<LinkId>)>,
    /// URLs ignoradas por já estarem na lista.
    pub duplicates: Vec<String>,
    /// URLs recusadas: (url, domínio da lista de bloqueio).
    pub blocked: Vec<(String, String)>,
    /// Nomes de executáveis adicionados (para avisar), se o aviso está ligado.
    pub executables: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Forecast {
    pub speed: f64,
    /// Até a fila inteira terminar.
    pub finish_in: Option<Duration>,
    /// Há itens com tamanho desconhecido: `finish_in` é um mínimo.
    pub partial: bool,
    pub per_link: HashMap<LinkId, Duration>,
}

struct Running {
    ctl: Control,
    progress: Arc<Progress>,
    meter: SpeedMeter,
    last_done: u64,
    host: String,
    started: Instant,
    start_done: u64,
    /// Remover do banco quando a tarefa terminar (Some(apagar arquivos)).
    remove_after: Option<bool>,
}

struct Inner {
    db: Mutex<Db>,
    cfg: RwLock<Config>,
    cfg_path: Option<PathBuf>,
    bus: Bus,
    dl: Downloader,
    resolver: RwLock<Arc<dyn Resolver>>,
    scanner: RwLock<Arc<dyn vz_guard::Scanner>>,
    running: Mutex<HashMap<LinkId, Running>>,
    wake: Notify,
    shutdown: AtomicBool,
    queued: AtomicUsize,
    /// Links liberados para baixar mesmo sem espaço ("baixar mesmo assim").
    ignore_space: Mutex<HashSet<LinkId>>,
    /// Runtime do engine: comandos chegam de outras threads (a interface).
    rt: tokio::runtime::Handle,
    plugins: RwLock<Option<Arc<vz_plugins::Registry>>>,
    plugin_watcher: Mutex<Option<vz_plugins::PluginWatcher>>,
}

/// O que fazer com os links que vierem de uma lista.
#[derive(Clone, Debug)]
struct ExpandIntent {
    start: bool,
    /// Pacote escolhido pelo usuário: os itens ficam nele.
    keep_package: bool,
    depth: u8,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Abre (ou cria) config e banco em `dir` e inicia o agendador.
    pub fn open(dir: &Path) -> Result<Self> {
        let cfg_path = dir.join("config.toml");
        let cfg = Config::load(&cfg_path)?;
        let db = Db::open(&dir.join("vazao.db"))?;
        let e = Self::build(cfg, Some(cfg_path), db);
        if let Err(err) = e.enable_plugins(&dir.join("plugins"), Some(dir.join("plugin-data"))) {
            eprintln!("plugins desativados: {err}");
        }
        Ok(e)
    }

    /// Liga os plugins: os embutidos e os da pasta `dir`, com recarga ao
    /// vivo. Cada recarga vira um [`Event::PluginsChanged`].
    pub fn enable_plugins(
        &self,
        dir: &Path,
        storage: Option<PathBuf>,
    ) -> Result<Arc<vz_plugins::Registry>> {
        use vz_plugins::{http::Web, js::Env, storage::Storage};
        let storage = Arc::new(match storage {
            Some(d) => Storage::in_dir(d),
            None => Storage::in_memory(),
        });
        let env = Arc::new(Env::new(Arc::new(Web::new(self.inner.rt.clone())), storage));
        self.enable_plugins_with(dir, env)
    }

    /// Como [`Engine::enable_plugins`], com o ambiente dos plugins pronto
    /// (testes trocam o HTTP).
    pub fn enable_plugins_with(
        &self,
        dir: &Path,
        env: Arc<vz_plugins::js::Env>,
    ) -> Result<Arc<vz_plugins::Registry>> {
        let reg = Arc::new(vz_plugins::Registry::new(env));
        let mut first = reg.load_dir(dir);
        // Embutido quebrado é bug do programa, mas precisa aparecer.
        for (file, err) in reg.errors() {
            if !first.errors.iter().any(|(f, _)| *f == file) {
                first.errors.push((file, err));
            }
        }
        if !first.errors.is_empty() || !first.removed.is_empty() {
            self.inner.bus.emit(plugins_event(&first));
        }
        let bus = self.inner.bus.clone();
        let watcher = reg
            .watch(dir, move |r| bus.emit(plugins_event(&r)))
            .map_err(|e| {
                Error::Invalid(format!("não foi possível vigiar {}: {e}", dir.display()))
            })?;
        *self.inner.plugin_watcher.lock().unwrap() = Some(watcher);
        *self.inner.plugins.write().unwrap() = Some(reg.clone());
        self.set_resolver(Arc::new(plugins::PluginResolver::new(reg.clone())));
        Ok(reg)
    }

    /// Plugins ativos e arquivos com erro (vazio se os plugins estão desligados).
    pub fn plugins(&self) -> (Vec<vz_plugins::PluginInfo>, Vec<(PathBuf, String)>) {
        match self.inner.plugins.read().unwrap().as_ref() {
            Some(r) => (r.list(), r.errors()),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// Para testes e uso embutido: config em memória.
    pub fn with(cfg: Config, db: Db) -> Self {
        Self::build(cfg, None, db)
    }

    fn build(cfg: Config, cfg_path: Option<PathBuf>, db: Db) -> Self {
        if let Err(e) = db.recover_interrupted() {
            eprintln!("não foi possível recuperar downloads interrompidos: {e}");
        }
        let limiter = Arc::new(RateLimiter::new(cfg.speed_limit));
        vz_net::dns::set_fallback(cfg.dns_fallback);
        let inner = Arc::new(Inner {
            db: Mutex::new(db),
            cfg: RwLock::new(cfg),
            cfg_path,
            bus: Bus::default(),
            dl: Downloader::new(limiter),
            resolver: RwLock::new(Arc::new(Direct)),
            scanner: RwLock::new(Arc::new(vz_guard::Defender)),
            running: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            shutdown: AtomicBool::new(false),
            queued: AtomicUsize::new(0),
            ignore_space: Mutex::new(HashSet::new()),
            rt: tokio::runtime::Handle::current(),
            plugins: RwLock::new(None),
            plugin_watcher: Mutex::new(None),
        });
        tokio::spawn(scheduler(inner.clone()));
        tokio::spawn(ticker(inner.clone()));
        let e = Self { inner };
        e.inner.wake.notify_one();
        e
    }

    pub fn set_resolver(&self, r: Arc<dyn Resolver>) {
        *self.inner.resolver.write().unwrap() = r;
        // Listas que estavam sendo lidas quando o programa fechou.
        let start = self.config().autostart;
        let links = self.inner.db.lock().unwrap().links();
        if let Ok(links) = links {
            for l in links {
                if matches!(&l.state, LinkState::Waiting { reason } if reason == EXPANDING) {
                    spawn_expand(
                        &self.inner,
                        l.id,
                        ExpandIntent {
                            start,
                            keep_package: false,
                            depth: 0,
                        },
                    );
                }
            }
        }
    }

    /// Captura automática (área de transferência, como no JDownloader): só
    /// links que um plugin reconhece ou que apontam para um arquivo.
    pub fn wants_url(&self, url: &str) -> bool {
        self.inner.resolver.read().unwrap().accepts(url) || resolve::looks_like_file(url)
    }

    /// Troca o antivírus (testes, ou outro scanner no futuro).
    pub fn set_scanner(&self, s: Arc<dyn vz_guard::Scanner>) {
        *self.inner.scanner.write().unwrap() = s;
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.bus.subscribe()
    }

    pub fn bus(&self) -> &Bus {
        &self.inner.bus
    }

    // ------------------------------------------------------------------
    // Configuração
    // ------------------------------------------------------------------

    pub fn config(&self) -> Config {
        self.inner.cfg.read().unwrap().clone()
    }

    /// Altera a configuração, aplica ao vivo e salva.
    pub fn update_config(&self, f: impl FnOnce(&mut Config)) -> Result<()> {
        let cfg = {
            let mut c = self.inner.cfg.write().unwrap();
            f(&mut c);
            *c = c.clone().normalized();
            c.clone()
        };
        self.inner.dl.limiter().set_rate(cfg.speed_limit);
        vz_net::dns::set_fallback(cfg.dns_fallback);
        if let Some(p) = &self.inner.cfg_path {
            cfg.save(p)?;
        }
        self.inner.wake.notify_one();
        Ok(())
    }

    pub fn set_speed_limit(&self, bps: Option<u64>) -> Result<()> {
        self.update_config(|c| c.speed_limit = bps)
    }

    pub fn set_sort(&self, key: SortKey) -> Result<()> {
        self.update_config(|c| c.sort = key)
    }

    /// `0` = sem limite.
    pub fn set_max_parallel(&self, n: u16) -> Result<()> {
        self.update_config(|c| c.max_parallel = n)
    }

    // ------------------------------------------------------------------
    // Comandos
    // ------------------------------------------------------------------

    /// Adiciona links. Sem `package`, agrupa automaticamente (partes de um
    /// mesmo arquivo ficam juntas). URLs repetidas são ignoradas.
    pub fn add_links(
        &self,
        urls: &[String],
        package: Option<&str>,
        start: bool,
    ) -> Result<AddResult> {
        let cfg = self.config();
        let mut res = AddResult::default();
        let mut seen = HashSet::new();
        let mut fresh: Vec<(String, String)> = Vec::new();
        {
            let db = self.inner.db.lock().unwrap();
            for u in urls {
                let u = u.trim();
                if u.is_empty() {
                    continue;
                }
                if !seen.insert(u.to_string()) || !db.links_with_url(u)?.is_empty() {
                    res.duplicates.push(u.to_string());
                    continue;
                }
                if let Some(d) = policy::blocked_by(&host_of(u), &cfg.blocked_domains) {
                    res.blocked.push((u.to_string(), d.to_string()));
                    continue;
                }
                let name = name_from_url(u);
                if cfg.warn_executables && policy::is_executable(&name) {
                    res.executables.push(name.clone());
                }
                fresh.push((u.to_string(), name));
            }
        }
        if fresh.is_empty() {
            return Ok(res);
        }
        let groups: Vec<(String, Vec<usize>)> = match package {
            Some(name) => vec![(name.to_string(), (0..fresh.len()).collect())],
            None => {
                let named: Vec<(&str, u64)> = fresh.iter().map(|(_, n)| (n.as_str(), 0)).collect();
                vz_core::parts::group(&named)
                    .into_iter()
                    .map(|g| (g.label, g.members))
                    .collect()
            }
        };
        let state = if start || cfg.autostart {
            LinkState::Queued
        } else {
            LinkState::Collected
        };
        let resolver = self.inner.resolver.read().unwrap().clone();
        let mut lists = Vec::new();
        let mut db = self.inner.db.lock().unwrap();
        for (label, members) in groups {
            let dest = cfg.download_dir.join(sanitize(&label));
            let pkg = db.add_package(&label, &dest)?;
            let new: Vec<NewLink> = members
                .iter()
                .map(|&i| NewLink {
                    url: fresh[i].0.clone(),
                    name: fresh[i].1.clone(),
                    ..NewLink::default()
                })
                .collect();
            let ids: Vec<LinkId> = db
                .add_links(pkg.id, &new, state.clone())?
                .into_iter()
                .map(|l| {
                    if resolver.expands(&l.url) {
                        lists.push(l.id);
                    }
                    l.id
                })
                .collect();
            self.inner.bus.emit(Event::LinksAdded {
                package: pkg.id,
                links: ids.clone(),
            });
            res.packages.push((pkg.id, ids));
        }
        drop(db);
        for id in lists {
            let intent = ExpandIntent {
                start: state == LinkState::Queued,
                keep_package: package.is_some(),
                depth: 0,
            };
            spawn_expand(&self.inner, id, intent);
        }
        self.inner.wake.notify_one();
        Ok(res)
    }

    fn set_state(&self, id: LinkId, s: LinkState) -> Result<()> {
        set_state(&self.inner, id, s)
    }

    /// Coloca na fila (coletados, pausados, com falha).
    pub fn start(&self, ids: &[LinkId]) -> Result<()> {
        let running: HashSet<LinkId> = self.inner.running.lock().unwrap().keys().copied().collect();
        for &id in ids {
            if running.contains(&id) {
                continue;
            }
            let l = self.inner.db.lock().unwrap().link(id)?;
            if matches!(
                l.state,
                LinkState::Collected
                    | LinkState::Paused
                    | LinkState::Failed { .. }
                    | LinkState::Waiting { .. }
            ) {
                if self.inner.resolver.read().unwrap().expands(&l.url) {
                    // Lista: ler de novo e já colocar os itens na fila.
                    spawn_expand(
                        &self.inner,
                        id,
                        ExpandIntent {
                            start: true,
                            keep_package: false,
                            depth: 0,
                        },
                    );
                } else {
                    self.set_state(id, LinkState::Queued)?;
                }
            }
        }
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Senha do pacote (vazia apaga). Links que falharam por falta de senha
    /// voltam para a fila.
    pub fn set_package_password(&self, package: PackageId, password: Option<&str>) -> Result<()> {
        let retry: Vec<LinkId> = {
            let db = self.inner.db.lock().unwrap();
            db.set_package_password(package, password)?;
            db.links()?
                .into_iter()
                .filter(|l| l.package == package)
                .filter(|l| {
                    matches!(&l.state, LinkState::Failed { reason } if reason.starts_with(PASSWORD_REASON))
                })
                .map(|l| l.id)
                .collect()
        };
        if retry.is_empty() || password.is_none_or(|p| p.trim().is_empty()) {
            return Ok(());
        }
        self.start(&retry)
    }

    /// "Baixar mesmo assim": recoloca na fila sem conferir o espaço livre.
    pub fn start_ignoring_space(&self, ids: &[LinkId]) -> Result<()> {
        self.inner
            .ignore_space
            .lock()
            .unwrap()
            .extend(ids.iter().copied());
        self.start(ids)
    }

    /// Troca a pasta do pacote: o destino passa a ser `parent/<subpasta do
    /// pacote>`. Downloads parciais vão junto; os concluídos ficam onde estão.
    /// Recusa se algum link do pacote está baixando.
    pub fn move_package(&self, package: PackageId, parent: &Path) -> Result<PathBuf> {
        let running: HashSet<LinkId> = self.inner.running.lock().unwrap().keys().copied().collect();
        let db = self.inner.db.lock().unwrap();
        let pkg = db.package(package)?;
        let links: Vec<Link> = db
            .links()?
            .into_iter()
            .filter(|l| l.package == package)
            .collect();
        if links.iter().any(|l| running.contains(&l.id)) {
            return Err(Error::Invalid(format!(
                "pause os downloads de «{}» antes de trocar a pasta",
                pkg.name
            )));
        }
        let sub = pkg
            .dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| sanitize(&pkg.name));
        let dest = parent.join(sub);
        if dest == pkg.dest {
            return Ok(dest);
        }
        std::fs::create_dir_all(&dest).map_err(|e| {
            Error::Invalid(format!("não foi possível criar {}: {e}", dest.display()))
        })?;
        for l in links.iter().filter(|l| l.state != LinkState::Finished) {
            let (from, to) = (file_dest(&pkg.dest, &l.name), file_dest(&dest, &l.name));
            for (a, b) in [
                (vz_net::part_path(&from), vz_net::part_path(&to)),
                (vz_net::meta_path(&from), vz_net::meta_path(&to)),
            ] {
                if a.exists() {
                    move_file(&a, &b);
                }
            }
        }
        db.set_package_dest(package, &dest)?;
        Ok(dest)
    }

    /// Manda tudo o que está no coletor para a fila.
    pub fn start_collected(&self) -> Result<()> {
        let ids = self.all_ids(|s| *s == LinkState::Collected)?;
        self.start(&ids)
    }

    /// Retoma os pausados.
    pub fn resume_all(&self) -> Result<()> {
        let ids = self.all_ids(|s| *s == LinkState::Paused)?;
        self.start(&ids)
    }

    pub fn start_all(&self) -> Result<()> {
        let ids: Vec<LinkId> =
            self.all_ids(|s| matches!(s, LinkState::Collected | LinkState::Paused))?;
        self.start(&ids)
    }

    pub fn pause(&self, ids: &[LinkId]) -> Result<()> {
        for &id in ids {
            let ctl = self
                .inner
                .running
                .lock()
                .unwrap()
                .get(&id)
                .map(|r| r.ctl.clone());
            match ctl {
                Some(c) => c.pause(), // o estado muda quando a tarefa parar
                None => {
                    let l = self.inner.db.lock().unwrap().link(id)?;
                    if matches!(l.state, LinkState::Queued | LinkState::Waiting { .. }) {
                        self.set_state(id, LinkState::Paused)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn pause_all(&self) -> Result<()> {
        let ids = self.all_ids(|s| !s.is_terminal())?;
        self.pause(&ids)
    }

    /// Remove da lista. Com `delete_files`, apaga também o que foi baixado.
    pub fn remove(&self, ids: &[LinkId], delete_files: bool) -> Result<()> {
        let mut gone = Vec::new();
        for &id in ids {
            {
                let mut run = self.inner.running.lock().unwrap();
                if let Some(r) = run.get_mut(&id) {
                    r.remove_after = Some(delete_files);
                    r.ctl.cancel();
                    continue;
                }
            }
            let dest = self.dest_of(id)?;
            remove_files(&dest, delete_files);
            gone.push(id);
        }
        if !gone.is_empty() {
            self.inner.db.lock().unwrap().remove_links(&gone)?;
            self.inner.bus.emit(Event::LinksRemoved { links: gone });
        }
        Ok(())
    }

    /// Limpa os concluídos da lista (os arquivos ficam).
    pub fn clear_finished(&self) -> Result<()> {
        let ids = self.all_ids(|s| *s == LinkState::Finished)?;
        self.remove(&ids, false)
    }

    pub fn set_priority(&self, ids: &[LinkId], p: Priority) -> Result<()> {
        let db = self.inner.db.lock().unwrap();
        for &id in ids {
            db.set_priority(id, p)?;
        }
        drop(db);
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Ordem manual completa (ids na nova ordem).
    pub fn reorder(&self, order: &[LinkId]) -> Result<()> {
        self.inner.db.lock().unwrap().reorder(order)?;
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Junta links num pacote existente.
    pub fn merge_into(&self, links: &[LinkId], package: PackageId) -> Result<()> {
        self.inner.db.lock().unwrap().move_links(links, package)?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Leitura
    // ------------------------------------------------------------------

    pub fn link(&self, id: LinkId) -> Result<Link> {
        Ok(self.inner.db.lock().unwrap().link(id)?)
    }

    pub fn packages(&self) -> Result<Vec<Package>> {
        Ok(self.inner.db.lock().unwrap().packages()?)
    }

    /// Lista na ordem em que serão baixados, com dados ao vivo.
    pub fn snapshot(&self) -> Result<Vec<LinkView>> {
        let mut links = self.inner.db.lock().unwrap().links()?;
        order::sort(&mut links, self.config().sort);
        let run = self.inner.running.lock().unwrap();
        Ok(links
            .into_iter()
            .map(|mut link| match run.get(&link.id) {
                Some(r) => {
                    link.done = r.progress.done();
                    link.size = r.progress.size().or(link.size);
                    LinkView {
                        eta: link.remaining().and_then(|rem| r.meter.eta_range(rem)),
                        speed: r.meter.speed(),
                        connections: r.progress.connections(),
                        link,
                    }
                }
                None => LinkView {
                    link,
                    speed: 0.0,
                    eta: None,
                    connections: 0,
                },
            })
            .collect())
    }

    /// Previsão de término da fila (simula vagas e banda atuais).
    pub fn forecast(&self) -> Result<Forecast> {
        let views = self.snapshot()?;
        let speed: f64 = views.iter().map(|v| v.speed).sum();
        let pending: Vec<&LinkView> = views
            .iter()
            .filter(|v| v.link.state.is_active() || v.link.state.is_runnable())
            .collect();
        let mut f = Forecast {
            speed,
            ..Forecast::default()
        };
        // Itens sem tamanho conhecido entram como zero: a previsão vira um
        // mínimo ("pelo menos até…") e a UI avisa isso.
        f.partial = pending.iter().any(|v| v.link.size.is_none());
        let rem: Vec<u64> = pending
            .iter()
            .map(|v| v.link.remaining().unwrap_or(0))
            .collect();
        let cfg = self.config();
        let bps = match (speed > 0.0, cfg.speed_limit) {
            (true, _) => speed,
            (false, Some(l)) => l as f64,
            (false, None) => return Ok(f),
        };
        if let Some(times) = simulate_queue(
            &rem,
            cfg.parallel_slots().unwrap_or(rem.len()).max(1),
            bps,
            None,
        ) {
            f.finish_in = times.iter().max().copied();
            f.per_link = pending.iter().map(|v| v.link.id).zip(times).collect();
        }
        Ok(f)
    }

    /// Para tudo de forma limpa (estado de retomada salvo).
    pub async fn shutdown(&self) {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        for r in self.inner.running.lock().unwrap().values() {
            r.ctl.pause();
        }
        let t = Instant::now();
        while !self.inner.running.lock().unwrap().is_empty()
            && t.elapsed() < Duration::from_secs(10)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.inner.wake.notify_one();
    }

    fn all_ids(&self, f: impl Fn(&LinkState) -> bool) -> Result<Vec<LinkId>> {
        Ok(self
            .inner
            .db
            .lock()
            .unwrap()
            .links()?
            .into_iter()
            .filter(|l| f(&l.state))
            .map(|l| l.id)
            .collect())
    }

    /// Onde o arquivo do link fica (ou ficará) no disco.
    pub fn file_path(&self, id: LinkId) -> Result<Option<PathBuf>> {
        match self.dest_of(id) {
            Ok(p) => Ok(Some(p)),
            Err(Error::Core(vz_core::Error::NotFound(_))) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn dest_of(&self, id: LinkId) -> Result<PathBuf> {
        let db = self.inner.db.lock().unwrap();
        let l = db.link(id)?;
        let p = db.package(l.package)?;
        Ok(file_dest(&p.dest, &l.name))
    }
}

/// Move entre pastas (e discos). Se não der, apaga a origem: o download
/// recomeça do zero no destino novo em vez de ficar com dois parciais.
fn move_file(from: &Path, to: &Path) {
    if std::fs::rename(from, to).is_ok() {
        return;
    }
    if std::fs::copy(from, to).is_err() {
        let _ = std::fs::remove_file(to);
    }
    let _ = std::fs::remove_file(from);
}

fn remove_files(dest: &Path, delete_final: bool) {
    let _ = std::fs::remove_file(vz_net::part_path(dest));
    let _ = std::fs::remove_file(vz_net::meta_path(dest));
    if delete_final {
        let _ = std::fs::remove_file(dest);
    }
}

fn set_state(inner: &Inner, id: LinkId, s: LinkState) -> Result<()> {
    inner.db.lock().unwrap().set_state(id, &s)?;
    inner.bus.emit(Event::StateChanged { link: id, state: s });
    Ok(())
}

// ----------------------------------------------------------------------
// Agendador e tarefas
// ----------------------------------------------------------------------

async fn scheduler(inner: Arc<Inner>) {
    loop {
        tokio::select! {
            _ = inner.wake.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        if inner.shutdown.load(Ordering::SeqCst) {
            return;
        }
        if let Err(e) = schedule(&inner) {
            inner.bus.emit(Event::Notice {
                level: NoticeLevel::Error,
                text: format!("agendador: {e}"),
            });
        }
    }
}

fn schedule(inner: &Arc<Inner>) -> Result<()> {
    let cfg = inner.cfg.read().unwrap().clone();
    let mut links = inner.db.lock().unwrap().links()?;
    inner.queued.store(
        links.iter().filter(|l| l.state.is_runnable()).count(),
        Ordering::Relaxed,
    );
    let (slots, mut per_host) = {
        let run = inner.running.lock().unwrap();
        let mut per_host: HashMap<String, usize> = HashMap::new();
        for r in run.values() {
            *per_host.entry(r.host.clone()).or_default() += 1;
        }
        (
            cfg.parallel_slots()
                .unwrap_or(usize::MAX)
                .saturating_sub(run.len()),
            per_host,
        )
    };
    if slots == 0 {
        return Ok(());
    }
    order::sort(&mut links, cfg.sort);
    let resolver = inner.resolver.read().unwrap().clone();
    let picks: Vec<Link> = order::pick_next(&links, slots, |h| {
        let cap = resolver.host_slots(h).unwrap_or(usize::MAX);
        cap.saturating_sub(*per_host.get(h).unwrap_or(&0))
    })
    .into_iter()
    .cloned()
    .collect();
    for l in picks {
        *per_host.entry(l.host.clone()).or_default() += 1;
        launch(inner, l)?;
    }
    Ok(())
}

fn launch(inner: &Arc<Inner>, link: Link) -> Result<()> {
    let r = Running {
        ctl: Control::new(),
        progress: Arc::new(Progress::default()),
        meter: SpeedMeter::default(),
        last_done: link.done,
        host: link.host.clone(),
        started: Instant::now(),
        start_done: link.done,
        remove_after: None,
    };
    let (ctl, progress) = (r.ctl.clone(), r.progress.clone());
    inner.running.lock().unwrap().insert(link.id, r);
    // O link pode ter sido removido entre a leitura da fila e agora.
    if let Err(e) = set_state(inner, link.id, LinkState::Downloading) {
        inner.running.lock().unwrap().remove(&link.id);
        return Err(e);
    }
    tokio::spawn(run(inner.clone(), link, ctl, progress));
    Ok(())
}

/// Resultado de uma tarefa, já depois da verificação.
enum Done {
    Finished {
        size: u64,
        path: PathBuf,
        sha256: String,
        /// Aviso sobre cópia idêntica (mantida ou virou hardlink).
        duplicate_note: Option<String>,
    },
    Skipped(String),
    NoSpace(Shortage),
    Paused,
    Cancelled,
    Failed(String),
    /// O link pede senha (o pacote não tem, ou ela está errada).
    NeedsPassword(String),
}

const MB: u64 = 1024 * 1024;

/// Será extraído depois? (conta o dobro de espaço na checagem de disco)
fn is_archive(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let ext = n.rsplit('.').next().unwrap_or("");
    matches!(
        ext,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst"
    ) || (ext.len() == 3 && ext.chars().all(|c| c.is_ascii_digit()))
        || (ext.len() == 3 && ext.starts_with('r') && ext[1..].chars().all(|c| c.is_ascii_digit()))
}

/// Arquivo já baixado (no histórico e ainda no disco) com este hash.
fn existing_with_hash(inner: &Inner, hash: &Checksum, except: Option<&Path>) -> Option<PathBuf> {
    let paths = inner.db.lock().unwrap().find_by_hash(hash).ok()?;
    paths
        .into_iter()
        .find(|p| Some(p.as_path()) != except && p.is_file())
}

async fn run(inner: Arc<Inner>, link: Link, ctl: Control, progress: Arc<Progress>) {
    let done = process(&inner, &link, &ctl, &progress).await;
    let r = inner.running.lock().unwrap().remove(&link.id);
    let remove_after = r.as_ref().and_then(|r| r.remove_after);
    if let Err(e) = finish(&inner, &link, &progress, r, done, remove_after) {
        inner.bus.emit(Event::Notice {
            level: NoticeLevel::Error,
            text: e.to_string(),
        });
    }
    inner.wake.notify_one();
}

/// Baixa e verifica. O link continua ocupando a vaga durante a verificação.
async fn process(inner: &Arc<Inner>, link: &Link, ctl: &Control, progress: &Arc<Progress>) -> Done {
    let cfg = inner.cfg.read().unwrap().clone();

    // Duplicado antes de baixar: o site informou o hash e já temos o arquivo.
    if cfg.skip_duplicates {
        if let Some(p) = link
            .expected_hash
            .as_ref()
            .and_then(|h| existing_with_hash(inner, h, None))
        {
            return Done::Skipped(format!("já baixado em {}", p.display()));
        }
    }

    // A lista pode ter mudado depois de adicionar; e o site pode redirecionar.
    if let Some(d) = policy::blocked_by(&link.host, &cfg.blocked_domains) {
        return Done::Failed(format!("domínio bloqueado ({d})"));
    }
    let resolver = inner.resolver.read().unwrap().clone();
    let res = match resolver.resolve(link).await {
        Ok(r) => r,
        Err(PluginError::NeedsPassword(m)) => return Done::NeedsPassword(m),
        Err(e) => return Done::Failed(e.to_string()),
    };
    if let Some(d) = policy::blocked_by(&host_of(&res.url), &cfg.blocked_domains) {
        return Done::Failed(format!("o link leva a um domínio bloqueado ({d})"));
    }
    let pkg = match inner.db.lock().unwrap().package(link.package) {
        Ok(p) => p,
        Err(e) => return Done::Failed(e.to_string()),
    };
    // O site mostrou a senha (ex.: do compactado): guarda no pacote.
    if let (Some(pw), None) = (&res.password, &pkg.password) {
        let _ = inner
            .db
            .lock()
            .unwrap()
            .set_package_password(pkg.id, Some(pw));
    }
    let name = res.name.clone().unwrap_or_else(|| link.name.clone());
    let site_hash = res.hash.clone();
    let host_max = res.max_connections.unwrap_or(u8::MAX).max(1);
    let conns = match cfg.connections {
        Connections::Auto => Conns::Auto {
            max: host_max.min(16),
        },
        Connections::Fixed(n) => Conns::Fixed(n.min(host_max)),
    };
    let dest = file_dest(&pkg.dest, &name);
    let task = Task {
        url: res.url,
        headers: res.headers,
        dest: dest.clone(),
        conns,
        limit: None,
        keep_part: true,
        space: (!inner.ignore_space.lock().unwrap().contains(&link.id)).then_some(SpaceCheck {
            extra: if cfg.extract && is_archive(&name) {
                1.0
            } else {
                0.0
            },
            margin: cfg.disk_margin_mb * MB,
        }),
    };
    let size = match inner.dl.download(&task, progress, ctl).await {
        Ok(Outcome::Completed { size, .. }) => size,
        Ok(Outcome::Paused) => return Done::Paused,
        Ok(Outcome::Cancelled) => return Done::Cancelled,
        Err(NetError::NoSpace(s)) => return Done::NoSpace(s),
        Err(e) => return Done::Failed(e.to_string()),
    };

    // Verificação: o arquivo ainda está como .vzpart, fora do nome final.
    if let Err(e) = set_state(inner, link.id, LinkState::Verifying) {
        return Done::Failed(e.to_string());
    }
    let part = vz_net::part_path(&dest);
    let expected = link
        .expected_hash
        .clone()
        .or(site_hash)
        .or_else(|| vz_guard::sidecar::find_expected(&pkg.dest, &name));
    let opts = vz_guard::Options {
        verify_hash: cfg.verify_hash,
        antivirus: cfg.defender_scan,
    };
    let scanner = inner.scanner.read().unwrap().clone();
    let verdict = {
        let part = part.clone();
        tokio::task::spawn_blocking(move || {
            vz_guard::verify(&part, expected.as_ref(), opts, &*scanner)
        })
        .await
    };
    let verdict = match verdict {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            return Done::Failed(format!(
                "não foi possível ler o arquivo baixado ({e}); o antivírus pode tê-lo removido"
            ))
        }
        Err(e) => return Done::Failed(format!("falha interna na verificação: {e}")),
    };
    let _ = std::fs::remove_file(vz_net::meta_path(&dest));
    if let Some(problem) = verdict.problem() {
        let qdir = cfg.download_dir.join("_quarentena");
        return match vz_guard::quarantine::quarantine(&part, &qdir, &name, &problem) {
            Ok(q) => Done::Failed(format!(
                "{problem}; movido para a quarentena ({})",
                q.display()
            )),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                Done::Failed(format!(
                    "{problem}; arquivo apagado (quarentena indisponível: {e})"
                ))
            }
        };
    }

    // Aprovado: ganha o nome final, sem sobrescrever outro arquivo.
    let final_path = vz_guard::quarantine::unique_path(&pkg.dest, &vz_core::fmt::sanitize(&name));
    if let Err(e) = std::fs::rename(&part, &final_path) {
        return Done::Failed(format!("não foi possível dar o nome final ao arquivo: {e}"));
    }
    let sha = Checksum {
        algo: "sha256".into(),
        hex: verdict.sha256.clone(),
    };
    let final_name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Compactado com senha e o pacote ainda sem senha: pede ao usuário agora,
    // não só na hora de extrair.
    if vz_guard::archive::is_first_volume(&final_name) {
        let path = final_path.clone();
        let prot = tokio::task::spawn_blocking(move || vz_guard::archive::protection(&path))
            .await
            .unwrap_or(vz_guard::archive::Protection::Unknown);
        if let vz_guard::archive::Protection::Encrypted(kind) = prot {
            let has_password = inner
                .db
                .lock()
                .unwrap()
                .package(link.package)
                .map(|p| p.password.is_some())
                .unwrap_or(false);
            if !has_password {
                inner.bus.emit(Event::PasswordNeeded {
                    package: link.package,
                    file: final_name.clone(),
                    archive: true,
                    message: format!("{final_name} ({}) está protegido por senha", kind.label()),
                });
            }
        }
    }
    let duplicate_note = match existing_with_hash(inner, &sha, Some(&final_path)) {
        None => None,
        Some(dup) => match cfg.duplicates {
            DuplicateAction::Delete => {
                let _ = std::fs::remove_file(&final_path);
                return Done::Skipped(format!(
                    "idêntico a {}; a cópia nova foi apagada",
                    dup.display()
                ));
            }
            DuplicateAction::Hardlink => Some(
                match vz_guard::dupes::replace_with_hardlink(&dup, &final_path) {
                    Ok(()) => format!(
                        "{final_name} é idêntico a {}: virou um hardlink e não ocupa espaço extra",
                        dup.display()
                    ),
                    Err(e) => format!(
                        "{final_name} é idêntico a {}; não deu para criar o hardlink ({e}), \
                         as duas cópias foram mantidas",
                        dup.display()
                    ),
                },
            ),
            DuplicateAction::Keep => Some(format!(
                "{final_name} é idêntico a {} (já baixado antes)",
                dup.display()
            )),
        },
    };
    Done::Finished {
        size,
        path: final_path,
        sha256: verdict.sha256,
        duplicate_note,
    }
}

fn finish(
    inner: &Arc<Inner>,
    link: &Link,
    progress: &Progress,
    r: Option<Running>,
    done: Done,
    remove_after: Option<bool>,
) -> Result<()> {
    let id = link.id;
    if let Some(delete_files) = remove_after {
        // Removido pelo usuário durante o download. O download pode ter
        // terminado no mesmo instante: apaga o que existir, se pedido.
        let mut db = inner.db.lock().unwrap();
        if let Ok(pkg) = db.package(link.package) {
            remove_files(&file_dest(&pkg.dest, &link.name), delete_files);
        }
        db.remove_links(&[id])?;
        drop(db);
        inner.bus.emit(Event::LinksRemoved { links: vec![id] });
        return Ok(());
    }
    {
        let mut db = inner.db.lock().unwrap();
        db.save_progress(&[(id, progress.done(), progress.size())])?;
    }
    match done {
        Done::Finished {
            size,
            path,
            sha256,
            duplicate_note,
        } => {
            inner.ignore_space.lock().unwrap().remove(&id);
            let db = inner.db.lock().unwrap();
            let r = r.as_ref();
            let elapsed = r.map(|r| r.started.elapsed()).unwrap_or_default();
            let fresh = size.saturating_sub(r.map(|r| r.start_done).unwrap_or(0));
            let final_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| link.name.clone());
            if final_name != link.name {
                db.set_name(id, &final_name)?;
            }
            db.record_finished(&Finished {
                url: link.url.clone(),
                host: link.host.clone(),
                name: final_name.clone(),
                path: path.clone(),
                size,
                hash: Some(Checksum {
                    algo: "sha256".into(),
                    hex: sha256,
                }),
                duration_ms: elapsed.as_millis() as u64,
            })?;
            if elapsed >= Duration::from_secs(1) && fresh >= MB {
                db.record_host_speed(&link.host, false, fresh as f64 / elapsed.as_secs_f64())?;
            }
            // Marcar e conferir o pacote sob a mesma trava: se duas partes
            // terminam juntas, só a última anuncia o pacote concluído.
            db.set_state(id, &LinkState::Finished)?;
            let all_done = db
                .links()?
                .iter()
                .filter(|l| l.package == link.package)
                .all(|l| l.state == LinkState::Finished);
            drop(db);
            inner.bus.emit(Event::StateChanged {
                link: id,
                state: LinkState::Finished,
            });
            if let Some(text) = duplicate_note {
                inner.bus.emit(Event::Notice {
                    level: NoticeLevel::Info,
                    text,
                });
            }
            // O site deu outro nome na hora de baixar e virou executável:
            // o aviso de quando o link foi adicionado não aconteceu.
            let warn = inner.cfg.read().unwrap().warn_executables;
            if warn && policy::is_executable(&final_name) && !policy::is_executable(&link.name) {
                inner.bus.emit(Event::Notice {
                    level: NoticeLevel::Warning,
                    text: format!("{final_name} é um executável: só abra se confiar na origem"),
                });
            }
            if all_done {
                inner.bus.emit(Event::PackageFinished {
                    package: link.package,
                });
            }
        }
        Done::Skipped(reason) => set_state(inner, id, LinkState::Skipped { reason })?,
        Done::NoSpace(s) => {
            inner.bus.emit(Event::NoSpace {
                link: id,
                need: s.need,
                free: s.free,
            });
            set_state(
                inner,
                id,
                LinkState::Failed {
                    reason: s.to_string(),
                },
            )?
        }
        // Pausado porque o programa está fechando: continua na próxima abertura.
        Done::Paused if inner.shutdown.load(Ordering::SeqCst) => {
            set_state(inner, id, LinkState::Queued)?
        }
        Done::Paused | Done::Cancelled => set_state(inner, id, LinkState::Paused)?,
        Done::Failed(reason) => set_state(inner, id, LinkState::Failed { reason })?,
        Done::NeedsPassword(message) => {
            set_state(
                inner,
                id,
                LinkState::Failed {
                    reason: format!("{PASSWORD_REASON}: {message}"),
                },
            )?;
            inner.bus.emit(Event::PasswordNeeded {
                package: link.package,
                file: link.name.clone(),
                archive: false,
                message,
            });
        }
    }
    Ok(())
}
/// Atualiza velocidades, emite progresso e grava no banco em lote.
async fn ticker(inner: Arc<Inner>) {
    let tick = Duration::from_millis(500);
    let mut last = Instant::now();
    let mut last_save = Instant::now();
    loop {
        tokio::time::sleep(tick).await;
        if inner.shutdown.load(Ordering::SeqCst) && inner.running.lock().unwrap().is_empty() {
            return;
        }
        let dt = last.elapsed();
        last = Instant::now();
        let mut events = Vec::new();
        let mut batch = Vec::new();
        let mut total = 0.0;
        let active;
        {
            let mut run = inner.running.lock().unwrap();
            active = run.len();
            for (id, r) in run.iter_mut() {
                let done = r.progress.done();
                r.meter.update(done.saturating_sub(r.last_done), dt);
                r.last_done = done;
                total += r.meter.speed();
                events.push(Event::Progress {
                    link: *id,
                    done,
                    size: r.progress.size(),
                    speed: r.meter.speed(),
                });
                batch.push((*id, done, r.progress.size()));
            }
        }
        for e in events {
            inner.bus.emit(e);
        }
        inner.bus.emit(Event::Totals {
            speed: total,
            active,
            queued: inner.queued.load(Ordering::Relaxed),
        });
        if last_save.elapsed() >= Duration::from_secs(2) && !batch.is_empty() {
            last_save = Instant::now();
            if let Err(e) = inner.db.lock().unwrap().save_progress(&batch) {
                inner.bus.emit(Event::Notice {
                    level: NoticeLevel::Warning,
                    text: e.to_string(),
                });
            }
        }
    }
}

fn plugins_event(r: &vz_plugins::ReloadReport) -> Event {
    Event::PluginsChanged {
        loaded: r
            .loaded
            .iter()
            .map(|p| format!("{} {}", p.name, p.version))
            .collect(),
        removed: r.removed.clone(),
        errors: r
            .errors
            .iter()
            .map(|(f, e)| {
                let file = f.file_name().unwrap_or(f.as_os_str()).to_string_lossy();
                format!("{file}: {e}")
            })
            .collect(),
    }
}

// ----------------------------------------------------------------------
// Listas (pastas, galerias): um link vira vários
// ----------------------------------------------------------------------

fn spawn_expand(inner: &Arc<Inner>, id: LinkId, intent: ExpandIntent) {
    if set_state(
        inner,
        id,
        LinkState::Waiting {
            reason: EXPANDING.into(),
        },
    )
    .is_err()
    {
        return;
    }
    let inner2 = inner.clone();
    inner.rt.spawn(async move {
        let Ok(link) = inner2.db.lock().unwrap().link(id) else {
            return;
        };
        let resolver = inner2.resolver.read().unwrap().clone();
        let res = resolver.expand(&link).await;
        if let Err(e) = apply_expansion(&inner2, &link, &intent, res) {
            inner2.bus.emit(Event::Notice {
                level: NoticeLevel::Error,
                text: format!("lista {}: {e}", link.url),
            });
        }
        inner2.wake.notify_one();
    });
}

/// Troca o link da lista pelos itens dela.
fn apply_expansion(
    inner: &Arc<Inner>,
    list: &Link,
    intent: &ExpandIntent,
    res: std::result::Result<Vec<Expanded>, PluginError>,
) -> Result<()> {
    // O usuário pode ter removido a lista enquanto ela era lida.
    if inner.db.lock().unwrap().link(list.id).is_err() {
        return Ok(());
    }
    let items = match res {
        Ok(v) if !v.is_empty() => v,
        Ok(_) => {
            return set_state(
                inner,
                list.id,
                LinkState::Failed {
                    reason: "a lista está vazia".into(),
                },
            )
        }
        Err(PluginError::NeedsPassword(message)) => {
            set_state(
                inner,
                list.id,
                LinkState::Failed {
                    reason: format!("{PASSWORD_REASON}: {message}"),
                },
            )?;
            inner.bus.emit(Event::PasswordNeeded {
                package: list.package,
                file: list.name.clone(),
                archive: false,
                message,
            });
            return Ok(());
        }
        Err(e) => {
            return set_state(
                inner,
                list.id,
                LinkState::Failed {
                    reason: e.to_string(),
                },
            )
        }
    };
    let cfg = inner.cfg.read().unwrap().clone();
    let state = if intent.start || cfg.autostart {
        LinkState::Queued
    } else {
        LinkState::Collected
    };
    let resolver = inner.resolver.read().unwrap().clone();
    let mut db = inner.db.lock().unwrap();
    let parent = db.package(list.package)?;

    // Agrupa por pacote, sem repetir URLs já na lista.
    let mut seen = HashSet::new();
    // (pacote, senha, links)
    let mut groups: Vec<(String, Option<String>, Vec<NewLink>)> = Vec::new();
    for it in items {
        let url = it.url.trim().to_string();
        if !seen.insert(url.clone()) || !db.links_with_url(&url)?.is_empty() {
            continue;
        }
        if policy::blocked_by(&host_of(&url), &cfg.blocked_domains).is_some() {
            continue;
        }
        let pkg = if intent.keep_package {
            parent.name.clone()
        } else {
            it.package.clone().unwrap_or_else(|| parent.name.clone())
        };
        let new = NewLink {
            name: it.name.clone().unwrap_or_else(|| name_from_url(&url)),
            url,
            size: it.size,
            expected_hash: None,
        };
        match groups.iter_mut().find(|(n, _, _)| *n == pkg) {
            Some((_, pw, v)) => {
                if pw.is_none() {
                    pw.clone_from(&it.password);
                }
                v.push(new)
            }
            None => groups.push((pkg, it.password.clone(), vec![new])),
        }
    }

    let mut nested = Vec::new();
    let mut events = Vec::new();
    for (name, password, new) in groups {
        let pkg_id = if name == parent.name {
            parent.id
        } else {
            db.add_package(&name, &cfg.download_dir.join(sanitize(&name)))?
                .id
        };
        if let Some(pw) = password {
            if db.package(pkg_id)?.password.is_none() {
                db.set_package_password(pkg_id, Some(&pw))?;
            }
        }
        let added = db.add_links(pkg_id, &new, state.clone())?;
        for l in &added {
            if intent.depth + 1 < MAX_EXPAND_DEPTH && resolver.expands(&l.url) {
                nested.push(l.id);
            }
        }
        events.push(Event::LinksAdded {
            package: pkg_id,
            links: added.iter().map(|l| l.id).collect(),
        });
    }
    db.remove_links(&[list.id])?;
    let parent_empty = !db.links()?.iter().any(|l| l.package == parent.id);
    if parent_empty {
        db.remove_package(parent.id)?;
    }
    drop(db);
    for e in events {
        inner.bus.emit(e);
    }
    inner.bus.emit(Event::LinksRemoved {
        links: vec![list.id],
    });
    for id in nested {
        spawn_expand(
            inner,
            id,
            ExpandIntent {
                depth: intent.depth + 1,
                ..intent.clone()
            },
        );
    }
    Ok(())
}
