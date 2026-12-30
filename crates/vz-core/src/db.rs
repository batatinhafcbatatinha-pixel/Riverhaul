//! Banco local (SQLite): fila, histórico e estatísticas por host.
//!
//! Migrações são numeradas por `PRAGMA user_version`; cada uma roda uma única
//! vez, dentro de uma transação.

use crate::model::{Checksum, Link, LinkId, LinkState, Package, PackageId, Priority};
use crate::speed::median;
use crate::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MIGRATIONS: &[&str] = &[
    // v1
    r#"
    CREATE TABLE packages (
        id        INTEGER PRIMARY KEY,
        name      TEXT    NOT NULL,
        dest      TEXT    NOT NULL,
        priority  INTEGER NOT NULL DEFAULT 0,
        position  INTEGER NOT NULL DEFAULT 0,
        added_at  INTEGER NOT NULL,
        extract   INTEGER
    );
    CREATE TABLE links (
        id         INTEGER PRIMARY KEY,
        package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
        url        TEXT    NOT NULL,
        host       TEXT    NOT NULL,
        name       TEXT    NOT NULL,
        size       INTEGER,
        done       INTEGER NOT NULL DEFAULT 0,
        state      TEXT    NOT NULL,
        reason     TEXT,
        priority   INTEGER NOT NULL DEFAULT 0,
        position   INTEGER NOT NULL DEFAULT 0,
        added_at   INTEGER NOT NULL,
        hash_algo  TEXT,
        hash_hex   TEXT
    );
    CREATE INDEX links_package ON links(package_id);
    CREATE INDEX links_url     ON links(url);
    CREATE TABLE history (
        id          INTEGER PRIMARY KEY,
        url         TEXT    NOT NULL,
        host        TEXT    NOT NULL,
        name        TEXT    NOT NULL,
        path        TEXT    NOT NULL,
        size        INTEGER NOT NULL,
        hash_algo   TEXT,
        hash_hex    TEXT,
        finished_at INTEGER NOT NULL,
        duration_ms INTEGER NOT NULL
    );
    CREATE INDEX history_hash ON history(hash_algo, hash_hex);
    CREATE TABLE host_stats (
        id      INTEGER PRIMARY KEY,
        host    TEXT    NOT NULL,
        premium INTEGER NOT NULL,
        bps     REAL    NOT NULL,
        at      INTEGER NOT NULL
    );
    CREATE INDEX host_stats_host ON host_stats(host, premium, at);
    "#,
    // v2: senha do pacote
    "ALTER TABLE packages ADD COLUMN password TEXT;",
    include_str!("search.sql"),
    "ALTER TABLE packages ADD COLUMN password_ref TEXT;",
    "CREATE TABLE failed_attempts(host TEXT PRIMARY KEY,total INTEGER NOT NULL);
     CREATE TRIGGER count_failed AFTER UPDATE OF state ON links WHEN new.state='failed' AND old.state!='failed' BEGIN
       INSERT INTO failed_attempts VALUES(new.host,1) ON CONFLICT(host) DO UPDATE SET total=total+1;
     END;
     CREATE TABLE savings(bytes INTEGER NOT NULL);
     INSERT INTO savings VALUES(0);",
    "CREATE TABLE segment_stats(host TEXT PRIMARY KEY, single_bytes INTEGER NOT NULL DEFAULT 0,
        single_seconds REAL NOT NULL DEFAULT 0, saved_seconds REAL NOT NULL DEFAULT 0);",
    "ALTER TABLE packages ADD COLUMN video_preset TEXT;",
    // v8: limite de velocidade por link
    "ALTER TABLE links ADD COLUMN speed_limit INTEGER;",
];

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Dados para criar um link (o resto é preenchido pelo banco).
#[derive(Clone, Debug, Default)]
pub struct NewLink {
    pub url: String,
    pub name: String,
    pub size: Option<u64>,
    pub expected_hash: Option<Checksum>,
}

/// Registro de um arquivo concluído.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub url: String,
    pub host: String,
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub hash: Option<Checksum>,
    pub duration_ms: u64,
}

pub struct Db {
    conn: Connection,
    pub vault: std::sync::Arc<std::sync::Mutex<Option<vz_vault::Vault>>>,
    persistent: bool,
}

#[derive(serde::Serialize)]
pub struct HostStats {
    pub host: String,
    pub completed: u64,
    pub failed: u64,
    pub bytes: u64,
    pub bps: f64,
    pub success_percent: f64,
}

const LINK_COLS: &str = "id, package_id, url, host, name, size, done, state, reason, priority, \
                         position, added_at, hash_algo, hash_hex, \
                         (SELECT coalesce(vault_password(password_ref),password) FROM packages WHERE packages.id = links.package_id), speed_limit";

const PACKAGE_COLS: &str = "id, name, dest, priority, position, added_at, extract, coalesce(vault_password(password_ref),password)";

fn link_from_row(r: &Row) -> rusqlite::Result<Link> {
    let algo: Option<String> = r.get(12)?;
    let hex: Option<String> = r.get(13)?;
    let kind: String = r.get(7)?;
    Ok(Link {
        id: LinkId(r.get(0)?),
        package: PackageId(r.get(1)?),
        url: r.get(2)?,
        host: r.get(3)?,
        name: r.get(4)?,
        size: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
        done: r.get::<_, i64>(6)? as u64,
        state: LinkState::from_parts(&kind, r.get(8)?),
        priority: Priority::from_i64(r.get(9)?),
        position: r.get(10)?,
        added_at: r.get(11)?,
        expected_hash: algo.zip(hex).map(|(algo, hex)| Checksum { algo, hex }),
        password: r.get(14)?,
        speed_limit: r.get::<_, Option<i64>>(15)?.map(|v| v as u64),
    })
}

fn package_from_row(r: &Row) -> rusqlite::Result<Package> {
    Ok(Package {
        id: PackageId(r.get(0)?),
        name: r.get(1)?,
        dest: PathBuf::from(r.get::<_, String>(2)?),
        priority: Priority::from_i64(r.get(3)?),
        position: r.get(4)?,
        added_at: r.get(5)?,
        extract: r.get::<_, Option<bool>>(6)?,
        password: r.get(7)?,
    })
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let mut db = Self::init(conn)?;
        db.persistent = true;
        if let Some(dir) = path.parent() {
            if let Ok(v) = vz_vault::Vault::open(dir, None) {
                db.attach_vault(v)?;
            }
        }
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let vault = std::sync::Arc::new(std::sync::Mutex::new(None::<vz_vault::Vault>));
        let secrets = vault.clone();
        conn.create_scalar_function(
            "vault_password",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_DIRECTONLY,
            move |ctx| {
                let key: Option<String> = ctx.get(0)?;
                Ok(key.and_then(|k| {
                    secrets
                        .lock()
                        .unwrap()
                        .as_ref()?
                        .data
                        .packages
                        .get(&k)
                        .map(|s| s.to_string())
                }))
            },
        )?;
        let mut db = Self {
            conn,
            vault,
            persistent: false,
        };
        db.migrate()?;
        Ok(db)
    }
    pub fn attach_vault(&self, v: vz_vault::Vault) -> Result<()> {
        *self.vault.lock().unwrap() = Some(v);
        let mut stmt = self
            .conn
            .prepare("SELECT id,password FROM packages WHERE password IS NOT NULL")?;
        let legacy = stmt
            .query_map([], |r| Ok((PackageId(r.get(0)?), r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (id, pw) in legacy {
            self.set_package_password(id, Some(&pw))?
        }
        Ok(())
    }

    fn migrate(&mut self) -> Result<()> {
        let current: usize = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i + 1)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn search(&self, query: &str) -> Result<Vec<(i64, String, String, String)>> {
        let filter=match query.trim().to_lowercase().as_str(){
            "falhou"|"failed"=>Some("s.state='failed'"),
            "hoje"|"today"=>Some("date(coalesce(l.added_at,h.finished_at),'unixepoch','localtime')=date('now','localtime')"),
            "> 1 gb"=>Some("coalesce(l.size,h.size)>1073741824"),
            _=>None
        };
        if let Some(condition) = filter {
            let mut stmt=self.conn.prepare(&format!("SELECT s.rowid,s.name,s.host,s.state FROM search_index s LEFT JOIN links l ON l.id=s.rowid LEFT JOIN history h ON h.id=-s.rowid WHERE {condition} ORDER BY coalesce(l.added_at,h.finished_at) DESC LIMIT 500"))?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            return Ok(rows.collect::<rusqlite::Result<_>>()?);
        }
        let terms = query
            .split_whitespace()
            .take(32)
            .map(|s| format!("\"{}\"*", s.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        if terms.is_empty() {
            return Ok(vec![]);
        }
        let mut stmt=self.conn.prepare("SELECT rowid,name,host,state FROM search_index WHERE search_index MATCH ? ORDER BY rank LIMIT 500")?;
        let rows = stmt.query_map([terms], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn record_savings(&self, n: u64) -> Result<()> {
        self.conn.execute("UPDATE savings SET bytes=bytes+?", [n])?;
        Ok(())
    }
    pub fn sample_segments(&self, host: &str, bytes: u64, seconds: f64, peak: usize) -> Result<()> {
        if peak == 1 {
            self.conn.execute("INSERT INTO segment_stats(host,single_bytes,single_seconds) VALUES(?1,?2,?3)
              ON CONFLICT(host) DO UPDATE SET single_bytes=single_bytes+?2,single_seconds=single_seconds+?3",params![host,bytes,seconds])?;
        } else if peak > 1 {
            self.conn.execute("UPDATE segment_stats SET saved_seconds=saved_seconds+max(0,?2*single_seconds/single_bytes-?3)
              WHERE host=?1 AND single_bytes>0",params![host,bytes,seconds])?;
        }
        Ok(())
    }
    pub fn seconds_saved(&self) -> Result<f64> {
        Ok(self.conn.query_row(
            "SELECT coalesce(sum(saved_seconds),0) FROM segment_stats",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn savings(&self) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT bytes FROM savings", [], |r| r.get(0))?)
    }
    pub fn statistics(&self) -> Result<Vec<HostStats>> {
        let mut stmt = self.conn.prepare(
            "WITH hosts AS (SELECT host FROM history UNION SELECT host FROM failed_attempts)
            SELECT hosts.host,count(h.id),coalesce(f.total,0),coalesce(sum(h.size),0),
            coalesce(1000.0*sum(h.size)/nullif(sum(h.duration_ms),0),0) FROM hosts
            LEFT JOIN history h USING(host) LEFT JOIN failed_attempts f USING(host)
            GROUP BY hosts.host ORDER BY sum(h.size) DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let completed: u64 = r.get(1)?;
            let failed: u64 = r.get(2)?;
            Ok(HostStats {
                host: r.get(0)?,
                completed,
                failed,
                bytes: r.get(3)?,
                bps: r.get(4)?,
                success_percent: 100. * completed as f64 / (completed + failed).max(1) as f64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn totals(&self) -> Result<[u64; 3]> {
        Ok(self.conn.query_row("WITH files AS (SELECT size,date(finished_at,'unixepoch','localtime') d FROM history)
            SELECT coalesce(sum(size) FILTER(WHERE d=date('now','localtime')),0),
            coalesce(sum(size) FILTER(WHERE d>=date('now','localtime','-6 days')),0),
            coalesce(sum(size) FILTER(WHERE d>=date('now','localtime','start of month')),0) FROM files",
            [],|r|Ok([r.get(0)?,r.get(1)?,r.get(2)?]))?)
    }

    pub fn schema_version(&self) -> Result<usize> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    /// Data local de hoje (AAAA-MM-DD), para a variável `{data}`.
    pub fn today(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT date('now','localtime')", [], |r| r.get(0))?)
    }

    /// Hora local (0–23), para a faixa de limite de velocidade.
    pub fn local_hour(&self) -> Result<u8> {
        Ok(self.conn.query_row(
            "SELECT CAST(strftime('%H','now','localtime') AS INTEGER)",
            [],
            |r| r.get(0),
        )?)
    }

    // ---------- pacotes ----------

    pub fn add_package(&self, name: &str, dest: &Path) -> Result<Package> {
        let at = now();
        let pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM packages",
            [],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO packages (name, dest, position, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![name, dest.to_string_lossy(), pos, at],
        )?;
        self.package(PackageId(self.conn.last_insert_rowid()))
    }

    pub fn package(&self, id: PackageId) -> Result<Package> {
        self.conn
            .query_row(
                &format!("SELECT {PACKAGE_COLS} FROM packages WHERE id = ?1"),
                [id.0],
                package_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("pacote {id}")))
    }

    pub fn packages(&self) -> Result<Vec<Package>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {PACKAGE_COLS} FROM packages ORDER BY position, id"
        ))?;
        let rows = st.query_map([], package_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_extract(&self, id: PackageId, enabled: Option<bool>) -> Result<()> {
        self.conn.execute(
            "UPDATE packages SET extract=? WHERE id=?",
            params![enabled, id.0],
        )?;
        Ok(())
    }
    pub fn set_video(&self, id: PackageId, preset: &crate::config::VideoPreset) -> Result<()> {
        self.conn.execute(
            "UPDATE packages SET video_preset=? WHERE id=?",
            params![serde_json::to_string(preset)?, id.0],
        )?;
        Ok(())
    }
    pub fn video(&self, id: PackageId) -> Result<Option<crate::config::VideoPreset>> {
        let value: Option<String> = self.conn.query_row(
            "SELECT video_preset FROM packages WHERE id=?",
            [id.0],
            |r| r.get(0),
        )?;
        Ok(value.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    /// Senha do pacote (vazia = sem senha).
    pub fn set_package_password(&self, id: PackageId, password: Option<&str>) -> Result<()> {
        let pw = password.map(str::trim).filter(|p| !p.is_empty());
        if self.persistent {
            let old: Option<String> = self.conn.query_row(
                "SELECT password_ref FROM packages WHERE id=?",
                [id.0],
                |r| r.get(0),
            )?;
            if pw.is_none() && old.is_none() {
                return Ok(());
            }
            let mut guard = self.vault.lock().unwrap();
            let v = guard.as_mut().ok_or_else(|| {
                std::io::Error::other("Desbloqueie o cofre para alterar a senha do pacote.")
            })?;
            let key: String = self
                .conn
                .query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
            if let Some(value) = pw {
                v.data.packages.insert(key.clone(), value.to_owned().into());
                if let Err(e) = v.save() {
                    v.data.packages.remove(&key);
                    return Err(e.into());
                }
            }
            self.conn.execute(
                "UPDATE packages SET password=NULL,password_ref=?2 WHERE id=?1",
                params![id.0, pw.map(|_| &key)],
            )?;
            if let Some(k) = old {
                v.data.packages.remove(&k);
                v.save()?;
            }
            return Ok(());
        }
        let n = self.conn.execute(
            "UPDATE packages SET password = ?2 WHERE id = ?1",
            params![id.0, pw],
        )?;
        if n == 0 {
            return Err(Error::NotFound(format!("pacote {id}")));
        }
        Ok(())
    }

    /// Muda a pasta de destino do pacote (os arquivos são movidos por quem chama).
    pub fn set_package_dest(&self, id: PackageId, dest: &Path) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE packages SET dest = ?1 WHERE id = ?2",
            params![dest.to_string_lossy(), id.0],
        )?;
        if n == 0 {
            return Err(Error::NotFound(format!("pacote {id}")));
        }
        Ok(())
    }

    /// Apaga o pacote e, em cascata, seus links.
    pub fn remove_package(&self, id: PackageId) -> Result<()> {
        self.conn
            .execute("DELETE FROM packages WHERE id = ?1", [id.0])?;
        Ok(())
    }

    /// Move links para outro pacote ("juntar pacotes"). Pacotes que ficarem
    /// vazios são apagados.
    pub fn move_links(&mut self, links: &[LinkId], to: PackageId) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare("UPDATE links SET package_id = ?1 WHERE id = ?2")?;
            for l in links {
                st.execute(params![to.0, l.0])?;
            }
        }
        tx.execute(
            "DELETE FROM packages WHERE id NOT IN (SELECT DISTINCT package_id FROM links)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ---------- links ----------

    pub fn add_links(
        &mut self,
        package: PackageId,
        new: &[NewLink],
        state: LinkState,
    ) -> Result<Vec<Link>> {
        let at = now();
        let tx = self.conn.transaction()?;
        let mut ids = Vec::with_capacity(new.len());
        {
            let first: i64 = tx.query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM links",
                [],
                |r| r.get(0),
            )?;
            let mut st = tx.prepare(
                "INSERT INTO links (package_id, url, host, name, size, state, reason, position, \
                 added_at, hash_algo, hash_hex) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            )?;
            for (pos, n) in (first..).zip(new) {
                let h = n.expected_hash.as_ref();
                st.execute(params![
                    package.0,
                    n.url,
                    crate::model::host_of(&n.url),
                    n.name,
                    n.size.map(|s| s as i64),
                    state.kind(),
                    state.reason(),
                    pos,
                    at,
                    h.map(|c| c.algo.as_str()),
                    h.map(|c| c.hex.to_ascii_lowercase()),
                ])?;
                ids.push(tx.last_insert_rowid());
            }
        }
        tx.commit()?;
        ids.into_iter().map(|id| self.link(LinkId(id))).collect()
    }

    pub fn link(&self, id: LinkId) -> Result<Link> {
        self.conn
            .query_row(
                &format!("SELECT {LINK_COLS} FROM links WHERE id = ?1"),
                [id.0],
                link_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("link {id}")))
    }

    pub fn links(&self) -> Result<Vec<Link>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {LINK_COLS} FROM links ORDER BY position, id"
        ))?;
        let rows = st.query_map([], link_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Links com a mesma URL já na fila (para avisar de duplicado).
    pub fn links_with_url(&self, url: &str) -> Result<Vec<LinkId>> {
        let mut st = self.conn.prepare("SELECT id FROM links WHERE url = ?1")?;
        let rows = st.query_map([url], |r| Ok(LinkId(r.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Chamar uma vez ao abrir: links que estavam em andamento quando o
    /// programa fechou (ou caiu) voltam para a fila. Devolve quantos.
    pub fn recover_interrupted(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE links SET state = 'queued', reason = NULL \
             WHERE state IN ('downloading', 'verifying', 'extracting')",
            [],
        )?)
    }

    pub fn set_state(&self, id: LinkId, state: &LinkState) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE links SET state = ?1, reason = ?2 WHERE id = ?3",
            params![state.kind(), state.reason(), id.0],
        )?;
        if n == 0 {
            return Err(Error::NotFound(format!("link {id}")));
        }
        Ok(())
    }

    /// Nome definitivo (ex.: o arquivo ganhou " (1)" para não sobrescrever).
    pub fn set_name(&self, id: LinkId, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE links SET name = ?1 WHERE id = ?2",
            params![name, id.0],
        )?;
        Ok(())
    }

    pub fn set_priority(&self, id: LinkId, p: Priority) -> Result<()> {
        self.conn.execute(
            "UPDATE links SET priority = ?1 WHERE id = ?2",
            params![p as i64, id.0],
        )?;
        Ok(())
    }

    pub fn set_link_limit(&self, id: LinkId, bps: Option<u64>) -> Result<()> {
        self.conn.execute(
            "UPDATE links SET speed_limit = ?1 WHERE id = ?2",
            params![bps.map(|b| b as i64), id.0],
        )?;
        Ok(())
    }

    /// Grava o progresso de vários links de uma vez (chamado em lote, ~2 s).
    pub fn save_progress(&mut self, items: &[(LinkId, u64, Option<u64>)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st =
                tx.prepare("UPDATE links SET done = ?1, size = COALESCE(?2, size) WHERE id = ?3")?;
            for (id, done, size) in items {
                st.execute(params![*done as i64, size.map(|s| s as i64), id.0])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Define a ordem manual: a lista dada vira posições 0, 1, 2…
    pub fn reorder(&mut self, order: &[LinkId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare("UPDATE links SET position = ?1 WHERE id = ?2")?;
            for (pos, id) in order.iter().enumerate() {
                st.execute(params![pos as i64, id.0])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_links(&mut self, ids: &[LinkId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare("DELETE FROM links WHERE id = ?1")?;
            for id in ids {
                st.execute([id.0])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---------- histórico e duplicados ----------

    pub fn record_finished(&self, f: &Finished) -> Result<()> {
        let h = f.hash.as_ref();
        self.conn.execute(
            "INSERT INTO history (url, host, name, path, size, hash_algo, hash_hex, finished_at, \
             duration_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                f.url,
                f.host,
                f.name,
                f.path.to_string_lossy(),
                f.size as i64,
                h.map(|c| c.algo.as_str()),
                h.map(|c| c.hex.to_ascii_lowercase()),
                now(),
                f.duration_ms as i64,
            ],
        )?;
        Ok(())
    }

    /// Arquivos já baixados com o mesmo hash (detecção de duplicado).
    pub fn find_by_hash(&self, hash: &Checksum) -> Result<Vec<PathBuf>> {
        let mut st = self.conn.prepare(
            "SELECT path FROM history WHERE hash_algo = ?1 AND hash_hex = ?2 ORDER BY id",
        )?;
        let rows = st.query_map(params![hash.algo, hash.hex.to_ascii_lowercase()], |r| {
            Ok(PathBuf::from(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---------- estatísticas por host ----------

    pub fn record_host_speed(&self, host: &str, premium: bool, bps: f64) -> Result<()> {
        if !(bps.is_finite() && bps > 0.0) {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO host_stats (host, premium, bps, at) VALUES (?1, ?2, ?3, ?4)",
            params![host, premium, bps, now()],
        )?;
        Ok(())
    }

    /// "Chute" de velocidade: mediana dos últimos `n` downloads do host.
    pub fn host_speed_guess(&self, host: &str, premium: bool, n: usize) -> Result<Option<f64>> {
        let mut st = self.conn.prepare(
            "SELECT bps FROM host_stats WHERE host = ?1 AND premium = ?2 \
             ORDER BY at DESC, id DESC LIMIT ?3",
        )?;
        let v: Vec<f64> = st
            .query_map(params![host, premium, n as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(median(&v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nl(url: &str, name: &str, size: Option<u64>) -> NewLink {
        NewLink {
            url: url.into(),
            name: name.into(),
            size,
            expected_hash: None,
        }
    }

    fn setup() -> (Db, Package) {
        let db = Db::open_in_memory().unwrap();
        let p = db.add_package("Pacote", Path::new("C:/dl")).unwrap();
        (db, p)
    }

    #[test]
    fn search_tracks_changes() {
        let (mut db, p) = setup();
        let l = db
            .add_links(
                p.id,
                &[nl("https://demo.test/file", "Ação.zip", Some(2 << 30))],
                LinkState::Queued,
            )
            .unwrap()
            .remove(0);
        for q in ["acao", "demo", "hoje", "> 1 GB", "queued"] {
            assert_eq!(db.search(q).unwrap().len(), 1)
        }
        db.set_state(
            l.id,
            &LinkState::Failed {
                reason: "erro".into(),
            },
        )
        .unwrap();
        assert_eq!(db.search("falhou").unwrap().len(), 1);
        assert_eq!(db.search("failed").unwrap().len(), 1);
        assert_eq!(db.statistics().unwrap()[0].failed, 1);
        db.record_savings(1024).unwrap();
        assert_eq!(db.savings().unwrap(), 1024);
        db.sample_segments("demo", 1000, 10., 1).unwrap();
        db.sample_segments("demo", 2000, 5., 4).unwrap();
        assert_eq!(db.seconds_saved().unwrap(), 15.);
        assert!(db.search("queued").unwrap().is_empty());
        db.remove_links(&[l.id]).unwrap();
        assert!(db.search("acao").unwrap().is_empty());
        assert_eq!(db.totals().unwrap(), [0; 3]);
    }

    #[test]
    fn vault_package_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let db = Db::open(&path).unwrap();
        db.attach_vault(vz_vault::Vault::open(dir.path(), Some("master")).unwrap())
            .unwrap();
        let pkg = db.add_package("p", dir.path()).unwrap();
        db.set_package_password(pkg.id, Some("segredo")).unwrap();
        let stored: Option<String> = db
            .conn
            .query_row("SELECT password FROM packages", [], |r| r.get(0))
            .unwrap();
        assert!(stored.is_none());
        drop(db);
        let db = Db::open(&path).unwrap();
        assert!(db.package(pkg.id).unwrap().password.is_none());
        assert!(db.set_package_password(pkg.id, Some("wrong")).is_err());
        db.attach_vault(vz_vault::Vault::open(dir.path(), Some("master")).unwrap())
            .unwrap();
        assert_eq!(
            db.package(pkg.id).unwrap().password.as_deref(),
            Some("segredo")
        );
    }

    #[test]
    fn migrates_once() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("v.db");
        assert_eq!(
            Db::open(&path).unwrap().schema_version().unwrap(),
            MIGRATIONS.len()
        );
        // Reabrir não roda de novo (falharia com "table already exists").
        assert_eq!(
            Db::open(&path).unwrap().schema_version().unwrap(),
            MIGRATIONS.len()
        );
    }

    #[test]
    fn add_and_list_links() {
        let (mut db, p) = setup();
        let mut a = nl("https://www.Host.com/a", "a.rar", Some(10));
        a.expected_hash = Some(Checksum {
            algo: "md5".into(),
            hex: "ABCD".into(),
        });
        let added = db
            .add_links(
                p.id,
                &[a, nl("https://x.org/b", "b.rar", None)],
                LinkState::Queued,
            )
            .unwrap();
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].host, "host.com");
        assert_eq!(added[0].expected_hash.as_ref().unwrap().hex, "abcd");
        assert_eq!(added[1].position, added[0].position + 1);
        assert_eq!(db.links().unwrap(), added);
    }

    #[test]
    fn state_progress_and_restart_recovery() {
        let (mut db, p) = setup();
        let l = db
            .add_links(p.id, &[nl("https://h/a", "a", None)], LinkState::Queued)
            .unwrap()[0]
            .clone();
        db.set_state(l.id, &LinkState::Downloading).unwrap();
        db.save_progress(&[(l.id, 40, Some(100))]).unwrap();
        let back = db.link(l.id).unwrap();
        assert_eq!((back.done, back.size), (40, Some(100)));
        assert_eq!(back.state, LinkState::Downloading);
        // Ao abrir de novo, o que ficou "em andamento" volta para a fila.
        assert_eq!(db.recover_interrupted().unwrap(), 1);
        assert_eq!(db.link(l.id).unwrap().state, LinkState::Queued);

        db.set_state(
            l.id,
            &LinkState::Failed {
                reason: "HTTP 404".into(),
            },
        )
        .unwrap();
        assert_eq!(
            db.link(l.id).unwrap().state,
            LinkState::Failed {
                reason: "HTTP 404".into()
            }
        );
        assert!(db.set_state(LinkId(999), &LinkState::Queued).is_err());
    }

    #[test]
    fn link_speed_limit_is_kept() {
        let mut db = Db::open_in_memory().unwrap();
        let p = db.add_package("p", Path::new("d")).unwrap();
        let new = NewLink {
            url: "https://a.com/1".into(),
            ..Default::default()
        };
        let id = db.add_links(p.id, &[new], LinkState::Queued).unwrap()[0].id;
        assert_eq!(db.link(id).unwrap().speed_limit, None);
        db.set_link_limit(id, Some(1024)).unwrap();
        assert_eq!(db.links().unwrap()[0].speed_limit, Some(1024));
        db.set_link_limit(id, None).unwrap();
        assert_eq!(db.link(id).unwrap().speed_limit, None);
    }

    #[test]
    fn reorder_and_remove() {
        let (mut db, p) = setup();
        let ls = db
            .add_links(
                p.id,
                &[
                    nl("https://h/1", "1", None),
                    nl("https://h/2", "2", None),
                    nl("https://h/3", "3", None),
                ],
                LinkState::Queued,
            )
            .unwrap();
        db.reorder(&[ls[2].id, ls[0].id, ls[1].id]).unwrap();
        let names: Vec<String> = db.links().unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["3", "1", "2"]);
        db.remove_links(&[ls[0].id]).unwrap();
        assert_eq!(db.links().unwrap().len(), 2);
        assert_eq!(db.links_with_url("https://h/2").unwrap(), vec![ls[1].id]);
    }

    #[test]
    fn merge_packages_and_cascade() {
        let (mut db, p1) = setup();
        let p2 = db.add_package("Outro", Path::new("C:/dl")).unwrap();
        let a = db
            .add_links(p1.id, &[nl("https://h/a", "a", None)], LinkState::Collected)
            .unwrap();
        let b = db
            .add_links(p2.id, &[nl("https://h/b", "b", None)], LinkState::Collected)
            .unwrap();
        db.move_links(&[b[0].id], p1.id).unwrap();
        assert_eq!(db.packages().unwrap().len(), 1, "pacote vazio removido");
        assert_eq!(db.link(b[0].id).unwrap().package, p1.id);
        db.remove_package(p1.id).unwrap();
        assert!(db.link(a[0].id).is_err());
        assert!(db.links().unwrap().is_empty());
    }

    #[test]
    fn package_dest_can_change() {
        let db = Db::open_in_memory().unwrap();
        let p = db.add_package("p", Path::new("C:/a/p")).unwrap();
        db.set_package_dest(p.id, Path::new("D:/b/p")).unwrap();
        assert_eq!(db.package(p.id).unwrap().dest, PathBuf::from("D:/b/p"));
        assert!(db.set_package_dest(PackageId(999), Path::new("x")).is_err());
    }

    #[test]
    fn duplicates_by_hash() {
        let (db, _) = setup();
        let h = Checksum {
            algo: "sha256".into(),
            hex: "AA11".into(),
        };
        db.record_finished(&Finished {
            url: "https://h/a".into(),
            host: "h".into(),
            name: "a".into(),
            path: PathBuf::from("C:/dl/a"),
            size: 1,
            hash: Some(h.clone()),
            duration_ms: 10,
        })
        .unwrap();
        assert_eq!(db.find_by_hash(&h).unwrap(), vec![PathBuf::from("C:/dl/a")]);
        let other = Checksum {
            algo: "md5".into(),
            hex: "aa11".into(),
        };
        assert!(db.find_by_hash(&other).unwrap().is_empty());
    }

    #[test]
    fn host_speed_guess_uses_recent_median() {
        let (db, _) = setup();
        assert_eq!(db.host_speed_guess("h", false, 5).unwrap(), None);
        for bps in [1.0, 100.0, 3.0, 2.0] {
            db.record_host_speed("h", false, bps).unwrap();
        }
        db.record_host_speed("h", true, 999.0).unwrap();
        db.record_host_speed("h", false, f64::NAN).unwrap(); // ignorado
        assert_eq!(db.host_speed_guess("h", false, 10).unwrap(), Some(2.5));
        assert_eq!(db.host_speed_guess("h", false, 3).unwrap(), Some(3.0)); // 2, 3, 100
        assert_eq!(db.host_speed_guess("h", true, 10).unwrap(), Some(999.0));
    }

    #[test]
    fn package_password_reaches_links() {
        let (mut db, p) = setup();
        let new = NewLink {
            url: "https://a/1".into(),
            name: "1".into(),
            ..Default::default()
        };
        let l = db.add_links(p.id, &[new], LinkState::Queued).unwrap()[0].clone();
        assert_eq!(l.password, None);
        db.set_package_password(p.id, Some("  segredo ")).unwrap();
        assert_eq!(
            db.package(p.id).unwrap().password.as_deref(),
            Some("segredo")
        );
        assert_eq!(db.link(l.id).unwrap().password.as_deref(), Some("segredo"));
        assert_eq!(db.links().unwrap()[0].password.as_deref(), Some("segredo"));
        db.set_package_password(p.id, Some("")).unwrap();
        assert_eq!(db.link(l.id).unwrap().password, None);
    }
}
