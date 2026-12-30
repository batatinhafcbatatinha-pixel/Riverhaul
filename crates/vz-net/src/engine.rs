//! Orquestração de um download: sondagem, conexões, retomada e conclusão.

use crate::error::NetError;
use crate::io::{meta_path, part_path, write_all_at};
use crate::limiter::RateLimiter;
use crate::segments::{Seg, Table};
use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE,
    LAST_MODIFIED, RANGE,
};
use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinSet;

/// Tamanho do buffer de cada conexão antes de gravar no disco.
const BUF: usize = 512 * 1024;

// ---------------------------------------------------------------------------
// Controle e progresso
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Run,
    Pause,
    Cancel,
}

/// Pausar / retomar / cancelar um download de fora (UI, API).
#[derive(Clone, Debug)]
pub struct Control {
    tx: Arc<watch::Sender<Signal>>,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            tx: Arc::new(watch::channel(Signal::Run).0),
        }
    }
}

impl Control {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn pause(&self) {
        self.tx.send_replace(Signal::Pause);
    }
    pub fn resume(&self) {
        self.tx.send_replace(Signal::Run);
    }
    pub fn cancel(&self) {
        self.tx.send_replace(Signal::Cancel);
    }
    pub fn signal(&self) -> Signal {
        *self.tx.borrow()
    }
    fn subscribe(&self) -> watch::Receiver<Signal> {
        self.tx.subscribe()
    }
}

/// Espera até o sinal sair de `Run`.
async fn stop_requested(rx: &mut watch::Receiver<Signal>) {
    if rx.wait_for(|s| *s != Signal::Run).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Progresso lido pela UI sem travar o download (só atômicos).
#[derive(Debug)]
pub struct Progress {
    done: AtomicU64,
    size: AtomicU64,
    connections: AtomicUsize,
    peak_connections: AtomicUsize,
    resumable: AtomicBool,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            done: AtomicU64::new(0),
            size: AtomicU64::new(u64::MAX),
            connections: AtomicUsize::new(0),
            peak_connections: AtomicUsize::new(0),
            resumable: AtomicBool::new(false),
        }
    }
}

impl Progress {
    pub fn peak_connections(&self) -> usize {
        self.peak_connections.load(Ordering::Relaxed)
    }
    pub fn external_progress(&self, bytes: u64, total: Option<u64>) {
        self.done.store(bytes, Ordering::Relaxed);
        self.size
            .store(total.unwrap_or(u64::MAX), Ordering::Relaxed);
    }
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }
    pub fn size(&self) -> Option<u64> {
        let s = self.size.load(Ordering::Relaxed);
        (s != u64::MAX).then_some(s)
    }
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }
    /// O servidor aceita retomar (HTTP Range).
    pub fn resumable(&self) -> bool {
        self.resumable.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// Configuração
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conns {
    /// Começa com poucas e cresce enquanto a vazão melhora, até `max`.
    Auto {
        max: u8,
    },
    Fixed(u8),
}

impl Default for Conns {
    fn default() -> Self {
        Conns::Auto { max: 16 }
    }
}

#[derive(Clone, Debug)]
pub struct Task {
    pub url: String,
    /// Cabeçalhos extras (cookies, referer) vindos do plugin.
    pub headers: Vec<(String, String)>,
    pub dest: PathBuf,
    pub conns: Conns,
    /// Limite só deste download (além do global).
    pub limit: Option<Arc<RateLimiter>>,
    /// Ao terminar, deixa o arquivo como `.vzpart` (o engine verifica e só
    /// então dá o nome final). O estado de retomada também fica.
    pub keep_part: bool,
    /// Conferir espaço livre antes de alocar o arquivo.
    pub space: Option<SpaceCheck>,
}

/// Espaço exigido: o que ainda falta alocar + `extra × tamanho` (ex.: 1.0
/// quando o arquivo será extraído no mesmo disco) + `margin` bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceCheck {
    pub extra: f64,
    pub margin: u64,
}

impl SpaceCheck {
    fn check(&self, dest: &Path, to_alloc: u64, size: u64) -> Result<(), NetError> {
        let need = to_alloc + (size as f64 * self.extra.max(0.0)) as u64 + self.margin;
        let dir = dest.parent().unwrap_or(dest);
        vz_guard::space::check(dir, need).map_err(NetError::NoSpace)
    }
}

impl Task {
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
            dest: dest.into(),
            conns: Conns::default(),
            limit: None,
            keep_part: false,
            space: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Cada metade de uma divisão fica com pelo menos isso.
    pub min_split: u64,
    /// Falhas seguidas sem progresso antes de desistir.
    pub max_retries: u32,
    pub save_every: Duration,
    pub tune_every: Duration,
    pub retry_base: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            min_split: 1024 * 1024,
            max_retries: 6,
            save_every: Duration::from_secs(1),
            tune_every: Duration::from_secs(2),
            retry_base: Duration::from_millis(500),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed {
        size: u64,
        /// Havia um download parcial, mas o arquivo mudou e recomeçou do zero.
        restarted: bool,
        /// Bytes reaproveitados de uma sessão anterior.
        resumed_from: u64,
    },
    Paused,
    Cancelled,
}

/// Estado salvo para retomada.
#[derive(Debug, Serialize, Deserialize)]
struct Meta {
    size: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    segments: Vec<Seg>,
}

// ---------------------------------------------------------------------------
// Downloader
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Downloader {
    client: reqwest::Client,
    global: Arc<RateLimiter>,
    opts: Options,
}

struct Shared {
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    if_range: Option<HeaderValue>,
    table: Mutex<Table>,
    file: Arc<File>,
    progress: Arc<Progress>,
    limiters: Vec<Arc<RateLimiter>>,
}

enum WorkerEnd {
    /// O segmento acabou (ou foi encurtado até onde já estava).
    Finished,
    /// Pausa/cancelamento.
    Stopped,
}

impl Downloader {
    pub fn new(global: Arc<RateLimiter>) -> Self {
        Self::with_options(global, Options::default())
    }

    pub fn with_options(global: Arc<RateLimiter>, opts: Options) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Riverhaul/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(32)
            // Outro crate liga gzip/brotli no reqwest. Aqui o corpo precisa ser o
            // arquivo como está: descompactado, ele não bate com o Content-Range.
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .dns_resolver(crate::dns::Resolver::new().shared())
            .build()
            .expect("cliente HTTP");
        Self {
            client,
            global,
            opts,
        }
    }

    pub fn limiter(&self) -> &Arc<RateLimiter> {
        &self.global
    }

    fn limiters(&self, task: &Task) -> Vec<Arc<RateLimiter>> {
        let mut v = vec![self.global.clone()];
        v.extend(task.limit.clone());
        v
    }

    pub async fn download(
        &self,
        task: &Task,
        progress: &Arc<Progress>,
        ctl: &Control,
    ) -> Result<Outcome, NetError> {
        match ctl.signal() {
            Signal::Pause => return Ok(Outcome::Paused),
            Signal::Cancel => {
                remove_partial(&task.dest);
                return Ok(Outcome::Cancelled);
            }
            Signal::Run => {}
        }
        if let Some(dir) = task.dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let headers = header_map(&task.headers)?;
        let mut rx = ctl.subscribe();

        // Sondagem: um GET com `Range: bytes=0-` diz se dá para dividir e o tamanho.
        let probe = tokio::select! {
            r = self.client.get(&task.url).headers(headers.clone()).header(RANGE, "bytes=0-").send() => r?,
            _ = stop_requested(&mut rx) => return Ok(self.stopped(ctl, &task.dest)),
        };
        let etag = header_str(&probe, ETAG);
        let last_modified = header_str(&probe, LAST_MODIFIED);
        match probe.status() {
            StatusCode::PARTIAL_CONTENT => {
                let size = total_from_content_range(&probe).ok_or_else(|| {
                    NetError::Protocol("resposta 206 sem Content-Range válido".into())
                })?;
                drop(probe);
                self.multi(task, headers, size, etag, last_modified, progress, ctl)
                    .await
            }
            StatusCode::OK => self.single(task, probe, progress, ctl).await,
            s => Err(NetError::Http(s.as_u16())),
        }
    }

    fn stopped(&self, ctl: &Control, dest: &Path) -> Outcome {
        if ctl.signal() == Signal::Cancel {
            remove_partial(dest);
            Outcome::Cancelled
        } else {
            Outcome::Paused
        }
    }

    /// Servidor sem suporte a Range: uma conexão, sem retomada.
    async fn single(
        &self,
        task: &Task,
        resp: Response,
        progress: &Arc<Progress>,
        ctl: &Control,
    ) -> Result<Outcome, NetError> {
        remove_partial(&task.dest);
        let part = part_path(&task.dest);
        let size = resp.content_length();
        if let (Some(sc), Some(s)) = (&task.space, size) {
            sc.check(&task.dest, s, s)?;
        }
        progress
            .size
            .store(size.unwrap_or(u64::MAX), Ordering::Relaxed);
        progress.done.store(0, Ordering::Relaxed);
        progress.resumable.store(false, Ordering::Relaxed);
        progress.connections.store(1, Ordering::Relaxed);
        progress.peak_connections.fetch_max(1, Ordering::Relaxed);
        let limiters = self.limiters(task);
        let mut rx = ctl.subscribe();
        let mut file = tokio::fs::File::create(&part).await?;
        let mut stream = resp.bytes_stream();
        let mut written = 0u64;
        let result = loop {
            let chunk = tokio::select! {
                biased;
                _ = stop_requested(&mut rx) => break Ok(None),
                c = stream.next() => c,
            };
            match chunk {
                None => break Ok(Some(written)),
                Some(Err(e)) => break Err(NetError::from(e)),
                Some(Ok(b)) => {
                    for l in &limiters {
                        l.acquire(b.len()).await;
                    }
                    if let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut file, &b).await {
                        break Err(e.into());
                    }
                    written += b.len() as u64;
                    progress.done.store(written, Ordering::Relaxed);
                }
            }
        };
        progress.connections.store(0, Ordering::Relaxed);
        match result {
            Ok(Some(n)) => {
                if size.is_some_and(|s| s != n) {
                    drop(file);
                    remove_partial(&task.dest);
                    return Err(NetError::Protocol(format!(
                        "conexão encerrada antes do fim ({n} de {} bytes)",
                        size.unwrap_or(0)
                    )));
                }
                tokio::io::AsyncWriteExt::flush(&mut file).await?;
                file.sync_data().await?;
                drop(file);
                if !task.keep_part {
                    finish(&task.dest)?;
                }
                progress.size.store(n, Ordering::Relaxed);
                Ok(Outcome::Completed {
                    size: n,
                    restarted: false,
                    resumed_from: 0,
                })
            }
            // Sem Range não há como retomar: pausar descarta o parcial.
            Ok(None) => {
                drop(file);
                remove_partial(&task.dest);
                Ok(self.stopped(ctl, &task.dest))
            }
            Err(e) => {
                drop(file);
                remove_partial(&task.dest);
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn multi(
        &self,
        task: &Task,
        headers: HeaderMap,
        size: u64,
        etag: Option<String>,
        last_modified: Option<String>,
        progress: &Arc<Progress>,
        ctl: &Control,
    ) -> Result<Outcome, NetError> {
        let part = part_path(&task.dest);
        let meta_p = meta_path(&task.dest);

        // Retomada: só se tamanho e validadores baterem e o .vzpart existir.
        let saved: Option<Meta> = std::fs::read(&meta_p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let had_partial = saved.is_some() || part.exists();
        let table = saved.filter(|m| {
            m.size == size
                && same_validator(&m.etag, &etag)
                && same_validator(&m.last_modified, &last_modified)
                && std::fs::metadata(&part)
                    .map(|md| md.len() == size)
                    .unwrap_or(false)
        });
        let table = table.and_then(|m| Table::from_saved(size, m.segments));
        let resumed = table.is_some();
        let table = table.unwrap_or_else(|| Table::new(size));
        let resumed_from = table.done_bytes();
        let restarted = had_partial && !resumed;

        if let Some(sc) = &task.space {
            // Retomando, o arquivo já está alocado: só falta a parte extra.
            sc.check(&task.dest, if resumed { 0 } else { size }, size)?;
        }
        let file = if resumed {
            OpenOptions::new().write(true).open(&part)?
        } else {
            let _ = std::fs::remove_file(&meta_p);
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part)?;
            f.set_len(size)?; // pré-aloca: evita fragmentação e acusa falta de espaço cedo
            f
        };

        progress.size.store(size, Ordering::Relaxed);
        progress.done.store(resumed_from, Ordering::Relaxed);
        progress.resumable.store(true, Ordering::Relaxed);

        let if_range = etag
            .as_deref()
            .filter(|e| !e.starts_with("W/")) // If-Range exige validador forte
            .or(last_modified.as_deref())
            .and_then(|v| HeaderValue::from_str(v).ok());

        let sh = Arc::new(Shared {
            client: self.client.clone(),
            url: task.url.clone(),
            headers,
            if_range,
            table: Mutex::new(table),
            file: Arc::new(file),
            progress: progress.clone(),
            limiters: self.limiters(task),
        });
        let save = |sh: &Shared| -> std::io::Result<()> {
            let m = Meta {
                size,
                etag: etag.clone(),
                last_modified: last_modified.clone(),
                segments: sh.table.lock().unwrap().segments().to_vec(),
            };
            let tmp = meta_p.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(&m).map_err(std::io::Error::other)?)?;
            std::fs::rename(&tmp, &meta_p)
        };
        save(&sh)?;

        let (max, mut target) = match task.conns {
            Conns::Fixed(n) => (n.max(1) as usize, n.max(1) as usize),
            Conns::Auto { max } => (max.max(1) as usize, (max.max(1) as usize).min(4)),
        };
        let mut growing = matches!(task.conns, Conns::Auto { .. });
        let mut set: JoinSet<(usize, Result<WorkerEnd, NetError>)> = JoinSet::new();
        let spawn = |set: &mut JoinSet<_>, i: usize, delay: Duration| {
            let sh = sh.clone();
            let rx = ctl.subscribe();
            set.spawn(async move { (i, worker(sh, i, rx, delay).await) });
        };
        let fill = |set: &mut JoinSet<_>, target: usize| {
            let mut t = sh.table.lock().unwrap();
            while t.busy_count() < target {
                let Some(i) = t.claim_idle().or_else(|| t.split(self.opts.min_split)) else {
                    break;
                };
                spawn(set, i, Duration::ZERO);
            }
            sh.progress
                .connections
                .store(t.busy_count(), Ordering::Relaxed);
            sh.progress
                .peak_connections
                .fetch_max(t.busy_count(), Ordering::Relaxed);
        };
        fill(&mut set, target);

        let mut rx = ctl.subscribe();
        let mut stopping = false;
        let mut failures = 0u32;
        let mut done_at_failure = resumed_from;
        let mut last_err: Option<NetError> = None;
        let mut fatal: Option<NetError> = None;
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        let mut last_save = Instant::now();
        let mut tune_t = Instant::now();
        let mut tune_bytes = resumed_from;
        let mut tune_rate = 0.0_f64;

        while !set.is_empty() {
            tokio::select! {
                joined = set.join_next() => {
                    let Some(joined) = joined else { break };
                    let (i, r) = joined.unwrap_or_else(|e| {
                        // Um worker que entrou em pânico não tem índice: pare tudo.
                        (usize::MAX, Err(NetError::Protocol(format!("falha interna: {e}"))))
                    });
                    if i != usize::MAX {
                        sh.table.lock().unwrap().release(i);
                    }
                    if let Err(e) = r {
                        let busy = sh.table.lock().unwrap().busy_count();
                        if i == usize::MAX || e.is_permanent() {
                            fatal.get_or_insert(e);
                            ctl_stop_all(&mut set);
                            continue;
                        }
                        if busy > 0 {
                            // Outras conexões seguem funcionando: o servidor provavelmente
                            // não quer tantas. Reduz em vez de contar como falha.
                            target = target.saturating_sub(1).max(busy).max(1);
                            growing = false;
                        } else {
                            let now_done = sh.progress.done();
                            if now_done > done_at_failure {
                                failures = 0;
                            }
                            done_at_failure = now_done;
                            failures += 1;
                            if failures > self.opts.max_retries {
                                fatal = Some(e);
                                continue;
                            }
                            last_err = Some(e);
                            let delay = backoff(self.opts.retry_base, failures);
                            if let Some(j) = sh.table.lock().unwrap().claim_idle() {
                                spawn(&mut set, j, delay);
                            }
                        }
                    }
                    if !stopping && fatal.is_none() {
                        fill(&mut set, target);
                    }
                }
                _ = ticker.tick() => {
                    if last_save.elapsed() >= self.opts.save_every {
                        save(&sh)?;
                        last_save = Instant::now();
                    }
                    if growing && !stopping && tune_t.elapsed() >= self.opts.tune_every {
                        let now = sh.progress.done();
                        let rate = (now - tune_bytes) as f64 / tune_t.elapsed().as_secs_f64();
                        if target < max && (tune_rate == 0.0 || rate > tune_rate * 1.05) {
                            target += 1;
                            fill(&mut set, target);
                        } else {
                            growing = false;
                        }
                        tune_rate = rate;
                        tune_bytes = now;
                        tune_t = Instant::now();
                    }
                }
                _ = stop_requested(&mut rx), if !stopping => {
                    // Cada worker grava o que tem no buffer e sai sozinho.
                    stopping = true;
                }
            }
        }
        progress.connections.store(0, Ordering::Relaxed);

        let complete = sh.table.lock().unwrap().is_complete();
        if let Some(e) = fatal {
            save(&sh)?;
            if matches!(e, NetError::RemoteChanged) {
                remove_partial(&task.dest);
            }
            return Err(e);
        }
        if complete {
            let sh =
                Arc::try_unwrap(sh).map_err(|_| NetError::Protocol("worker ainda ativo".into()))?;
            let file = Arc::try_unwrap(sh.file)
                .map_err(|_| NetError::Protocol("arquivo em uso".into()))?;
            tokio::task::spawn_blocking(move || file.sync_data())
                .await
                .map_err(|e| NetError::Protocol(e.to_string()))??;
            if task.keep_part {
                save_complete(&meta_p, size, &etag, &last_modified)?;
            } else {
                finish(&task.dest)?;
            }
            return Ok(Outcome::Completed {
                size,
                restarted,
                resumed_from,
            });
        }
        save(&sh)?;
        if ctl.signal() != Signal::Run {
            drop(sh);
            return Ok(self.stopped(ctl, &task.dest));
        }
        Err(last_err.unwrap_or_else(|| NetError::Protocol("download parou sem motivo".into())))
    }
}

/// Aborta os workers restantes (erro fatal; o estado já gravado é preservado).
fn ctl_stop_all<T: 'static>(set: &mut JoinSet<T>) {
    set.abort_all();
}

fn backoff(base: Duration, attempt: u32) -> Duration {
    let exp = base
        .saturating_mul(1 << attempt.min(5))
        .min(Duration::from_secs(15));
    // Jitter barato (sem dependência de rand): 0–25% a mais.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    exp + exp.mul_f64(f64::from(nanos % 250) / 1000.0)
}

/// Uma conexão baixando um segmento.
async fn worker(
    sh: Arc<Shared>,
    i: usize,
    mut rx: watch::Receiver<Signal>,
    delay: Duration,
) -> Result<WorkerEnd, NetError> {
    if !delay.is_zero() {
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = stop_requested(&mut rx) => return Ok(WorkerEnd::Stopped),
        }
    }
    let (from, to) = sh.table.lock().unwrap().range(i);
    if from >= to {
        return Ok(WorkerEnd::Finished);
    }
    let mut req = sh
        .client
        .get(&sh.url)
        .headers(sh.headers.clone())
        .header(RANGE, format!("bytes={from}-{}", to - 1));
    if let Some(v) = &sh.if_range {
        req = req.header(IF_RANGE, v.clone());
    }
    let resp = tokio::select! {
        r = req.send() => r?,
        _ = stop_requested(&mut rx) => return Ok(WorkerEnd::Stopped),
    };
    match resp.status() {
        StatusCode::PARTIAL_CONTENT => {}
        // If-Range falhou: o servidor mandou o arquivo inteiro de novo.
        StatusCode::OK => return Err(NetError::RemoteChanged),
        s => return Err(NetError::Http(s.as_u16())),
    }
    if let Some(start) = start_from_content_range(&resp) {
        if start != from {
            return Err(NetError::Protocol(format!(
                "servidor devolveu o trecho errado ({start} em vez de {from})"
            )));
        }
    }

    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::with_capacity(BUF);
    let mut at = from;
    loop {
        let chunk = tokio::select! {
            biased;
            _ = stop_requested(&mut rx) => {
                flush(&sh, i, &mut buf, &mut at).await?;
                return Ok(WorkerEnd::Stopped);
            }
            c = stream.next() => c,
        };
        let b = match chunk {
            None => {
                flush(&sh, i, &mut buf, &mut at).await?;
                let (next, end) = sh.table.lock().unwrap().range(i);
                return if next >= end {
                    Ok(WorkerEnd::Finished)
                } else {
                    Err(NetError::Protocol(
                        "conexão encerrada antes do fim do trecho".into(),
                    ))
                };
            }
            Some(Err(e)) => {
                flush(&sh, i, &mut buf, &mut at).await?;
                return Err(e.into());
            }
            Some(Ok(b)) => b,
        };
        for l in &sh.limiters {
            l.acquire(b.len()).await;
        }
        let reserved = sh.table.lock().unwrap().reserve(i, b.len() as u64);
        let Some((_, take)) = reserved else {
            flush(&sh, i, &mut buf, &mut at).await?;
            return Ok(WorkerEnd::Finished);
        };
        buf.extend_from_slice(&b[..take as usize]);
        if (take as usize) < b.len() {
            // O segmento foi encurtado por uma divisão: o resto é de outra conexão.
            flush(&sh, i, &mut buf, &mut at).await?;
            return Ok(WorkerEnd::Finished);
        }
        if buf.len() >= BUF {
            flush(&sh, i, &mut buf, &mut at).await?;
        }
    }
}

async fn flush(
    sh: &Arc<Shared>,
    i: usize,
    buf: &mut Vec<u8>,
    at: &mut u64,
) -> Result<(), NetError> {
    if buf.is_empty() {
        return Ok(());
    }
    let data = std::mem::take(buf);
    let file = sh.file.clone();
    let off = *at;
    let data = tokio::task::spawn_blocking(move || write_all_at(&file, &data, off).map(|_| data))
        .await
        .map_err(|e| NetError::Protocol(e.to_string()))??;
    let n = data.len() as u64;
    sh.table.lock().unwrap().commit(i, n);
    sh.progress.done.fetch_add(n, Ordering::Relaxed);
    *at += n;
    *buf = data;
    buf.clear();
    Ok(())
}

// ---------------------------------------------------------------------------
// Utilidades
// ---------------------------------------------------------------------------

fn header_map(h: &[(String, String)]) -> Result<HeaderMap, NetError> {
    let mut m = HeaderMap::new();
    for (k, v) in h {
        let k = HeaderName::from_bytes(k.as_bytes())
            .map_err(|_| NetError::Protocol(format!("cabeçalho inválido: {k}")))?;
        let v = HeaderValue::from_str(v)
            .map_err(|_| NetError::Protocol(format!("valor inválido no cabeçalho {k}")))?;
        m.append(k, v);
    }
    // Vale também sobre o que veio do navegador ou do plugin: compactado, o
    // servidor informa o tamanho comprimido e o arquivo sairia cortado.
    m.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    Ok(m)
}

fn header_str(r: &Response, h: HeaderName) -> Option<String> {
    r.headers().get(h)?.to_str().ok().map(str::to_owned)
}

/// `bytes 0-99/1234` → 1234.
fn total_from_content_range(r: &Response) -> Option<u64> {
    let v = r.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    v.rsplit_once('/')?.1.trim().parse().ok()
}

/// `bytes 100-199/1234` → 100.
fn start_from_content_range(r: &Response) -> Option<u64> {
    let v = r.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    v.trim()
        .strip_prefix("bytes")?
        .trim()
        .split('-')
        .next()?
        .parse()
        .ok()
}

/// Validadores só conflitam se ambos existem e diferem.
fn same_validator(saved: &Option<String>, now: &Option<String>) -> bool {
    match (saved, now) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

fn remove_partial(dest: &Path) {
    let _ = std::fs::remove_file(part_path(dest));
    let _ = std::fs::remove_file(meta_path(dest));
}

/// Estado de retomada de um download completo (mantido com `keep_part`
/// para que, se o programa fechar antes da verificação, nada seja baixado
/// de novo).
fn save_complete(
    meta_p: &Path,
    size: u64,
    etag: &Option<String>,
    last_modified: &Option<String>,
) -> std::io::Result<()> {
    let m = Meta {
        size,
        etag: etag.clone(),
        last_modified: last_modified.clone(),
        segments: vec![Seg {
            start: 0,
            done: size,
            end: size,
            next: size,
            busy: false,
        }],
    };
    std::fs::write(
        meta_p,
        serde_json::to_vec(&m).map_err(std::io::Error::other)?,
    )
}

/// `.vzpart` → nome final; apaga o estado de retomada.
fn finish(dest: &Path) -> std::io::Result<()> {
    if dest.exists() {
        std::fs::remove_file(dest)?;
    }
    std::fs::rename(part_path(dest), dest)?;
    let _ = std::fs::remove_file(meta_path(dest));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validators() {
        assert!(same_validator(&None, &Some("a".into())));
        assert!(same_validator(&Some("a".into()), &Some("a".into())));
        assert!(!same_validator(&Some("a".into()), &Some("b".into())));
    }

    #[test]
    fn backoff_grows_and_caps() {
        let b = Duration::from_millis(100);
        assert!(backoff(b, 1) >= Duration::from_millis(200));
        assert!(backoff(b, 3) >= Duration::from_millis(800));
        assert!(backoff(b, 30) <= Duration::from_millis(18_750));
    }

    #[test]
    fn bad_headers_rejected() {
        assert!(header_map(&[("Cookie".into(), "a=1".into())]).is_ok());
        assert!(header_map(&[("bad header".into(), "x".into())]).is_err());
        assert!(header_map(&[("X".into(), "a\nb".into())]).is_err());
    }
}
