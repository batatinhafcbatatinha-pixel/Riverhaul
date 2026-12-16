//! Fachada do Vazão.
//!
//! [`Engine`] é a única porta de entrada para UI, API e CLI: recebe comandos
//! (adicionar, iniciar, pausar, reordenar…), agenda os downloads respeitando
//! vagas e limites por host, e publica tudo no barramento de eventos.

pub mod resolve;

use resolve::{name_from_url, Direct, Resolver};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Notify};
use vz_core::config::{Config, Connections};
use vz_core::db::{Db, Finished, NewLink};
use vz_core::events::{Bus, Event, NoticeLevel};
use vz_core::fmt::{file_dest, sanitize};
use vz_core::model::{Link, LinkId, LinkState, Package, PackageId, Priority};
use vz_core::order::{self, SortKey};
use vz_core::speed::{simulate_queue, SpeedMeter};
use vz_net::{Conns, Control, Downloader, Outcome, Progress, RateLimiter, Task};

pub use vz_core;
pub use vz_net;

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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Forecast {
    pub speed: f64,
    /// Até a fila inteira terminar.
    pub finish_in: Option<Duration>,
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
    running: Mutex<HashMap<LinkId, Running>>,
    wake: Notify,
    shutdown: AtomicBool,
    queued: AtomicUsize,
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
        Ok(Self::build(cfg, Some(cfg_path), db))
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
        let inner = Arc::new(Inner {
            db: Mutex::new(db),
            cfg: RwLock::new(cfg),
            cfg_path,
            bus: Bus::default(),
            dl: Downloader::new(limiter),
            resolver: RwLock::new(Arc::new(Direct)),
            running: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            shutdown: AtomicBool::new(false),
            queued: AtomicUsize::new(0),
        });
        tokio::spawn(scheduler(inner.clone()));
        tokio::spawn(ticker(inner.clone()));
        let e = Self { inner };
        e.inner.wake.notify_one();
        e
    }

    pub fn set_resolver(&self, r: Arc<dyn Resolver>) {
        *self.inner.resolver.write().unwrap() = r;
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

    pub fn set_max_parallel(&self, n: u8) -> Result<()> {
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
                fresh.push((u.to_string(), name_from_url(u)));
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
                .map(|l| l.id)
                .collect();
            self.inner.bus.emit(Event::LinksAdded {
                package: pkg.id,
                links: ids.clone(),
            });
            res.packages.push((pkg.id, ids));
        }
        drop(db);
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
                self.set_state(id, LinkState::Queued)?;
            }
        }
        self.inner.wake.notify_one();
        Ok(())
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
        if pending.iter().any(|v| v.link.size.is_none()) {
            return Ok(f); // sem todos os tamanhos, não dá para prever com honestidade
        }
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
        if let Some(times) = simulate_queue(&rem, cfg.max_parallel as usize, bps, None) {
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

    fn dest_of(&self, id: LinkId) -> Result<PathBuf> {
        let db = self.inner.db.lock().unwrap();
        let l = db.link(id)?;
        let p = db.package(l.package)?;
        Ok(file_dest(&p.dest, &l.name))
    }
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
            (cfg.max_parallel as usize).saturating_sub(run.len()),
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

async fn run(inner: Arc<Inner>, link: Link, ctl: Control, progress: Arc<Progress>) {
    let resolver = inner.resolver.read().unwrap().clone();
    let outcome: std::result::Result<Outcome, String> = async {
        let res = resolver.resolve(&link).await?;
        let pkg = inner
            .db
            .lock()
            .unwrap()
            .package(link.package)
            .map_err(|e| e.to_string())?;
        let name = res.name.clone().unwrap_or_else(|| link.name.clone());
        let cfg = inner.cfg.read().unwrap().clone();
        let host_max = res.max_connections.unwrap_or(u8::MAX).max(1);
        let conns = match cfg.connections {
            Connections::Auto => Conns::Auto {
                max: host_max.min(16),
            },
            Connections::Fixed(n) => Conns::Fixed(n.min(host_max)),
        };
        let task = Task {
            url: res.url,
            headers: res.headers,
            dest: file_dest(&pkg.dest, &name),
            conns,
            limit: None,
        };
        inner
            .dl
            .download(&task, &progress, &ctl)
            .await
            .map_err(|e| e.to_string())
    }
    .await;

    let r = inner.running.lock().unwrap().remove(&link.id);
    let remove_after = r.as_ref().and_then(|r| r.remove_after);
    let res = finish(&inner, &link, &progress, r, outcome, remove_after);
    if let Err(e) = res {
        inner.bus.emit(Event::Notice {
            level: NoticeLevel::Error,
            text: e.to_string(),
        });
    }
    inner.wake.notify_one();
}

fn finish(
    inner: &Arc<Inner>,
    link: &Link,
    progress: &Progress,
    r: Option<Running>,
    outcome: std::result::Result<Outcome, String>,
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
    match outcome {
        Ok(Outcome::Completed { size, .. }) => {
            let db = inner.db.lock().unwrap();
            let pkg = db.package(link.package)?;
            let r = r.as_ref();
            let elapsed = r.map(|r| r.started.elapsed()).unwrap_or_default();
            let fresh = size.saturating_sub(r.map(|r| r.start_done).unwrap_or(0));
            db.record_finished(&Finished {
                url: link.url.clone(),
                host: link.host.clone(),
                name: link.name.clone(),
                path: file_dest(&pkg.dest, &link.name),
                size,
                hash: None,
                duration_ms: elapsed.as_millis() as u64,
            })?;
            if elapsed >= Duration::from_secs(1) && fresh >= 1024 * 1024 {
                db.record_host_speed(&link.host, false, fresh as f64 / elapsed.as_secs_f64())?;
            }
            drop(db);
            set_state(inner, id, LinkState::Finished)?;
            let all_done = inner
                .db
                .lock()
                .unwrap()
                .links()?
                .iter()
                .filter(|l| l.package == link.package)
                .all(|l| l.state == LinkState::Finished);
            if all_done {
                inner.bus.emit(Event::PackageFinished {
                    package: link.package,
                });
            }
        }
        // Pausado porque o programa está fechando: continua na próxima abertura.
        Ok(Outcome::Paused) if inner.shutdown.load(Ordering::SeqCst) => {
            set_state(inner, id, LinkState::Queued)?
        }
        Ok(Outcome::Paused) => set_state(inner, id, LinkState::Paused)?,
        Ok(Outcome::Cancelled) => set_state(inner, id, LinkState::Paused)?,
        Err(reason) => set_state(inner, id, LinkState::Failed { reason })?,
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
