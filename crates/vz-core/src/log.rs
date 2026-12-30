//! Registro em arquivo (`logs/riverhaul.log`), com rotação por tamanho.
//!
//! Serve para descobrir depois por que um download falhou. Links entram sem
//! usuário, `?consulta` nem `#fragmento`: é ali que ficam tokens e as chaves
//! do MEGA. O arquivo é aberto a cada linha, então pode ser lido, movido ou
//! apagado com o programa rodando.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 1024 * 1024;
/// Arquivos antigos guardados: `riverhaul.1.log` (mais novo) a `riverhaul.4.log`.
const KEEP: usize = 4;

pub struct Logger {
    dir: PathBuf,
    max_bytes: u64,
}

impl Logger {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            max_bytes: MAX_BYTES,
        }
    }

    fn file(&self, n: usize) -> PathBuf {
        self.dir.join(match n {
            0 => "riverhaul.log".to_string(),
            n => format!("riverhaul.{n}.log"),
        })
    }

    fn rotate(&self) -> std::io::Result<()> {
        let _ = std::fs::remove_file(self.file(KEEP));
        for n in (0..KEEP).rev() {
            let from = self.file(n);
            if from.exists() {
                std::fs::rename(from, self.file(n + 1))?;
            }
        }
        Ok(())
    }

    pub fn write(&self, level: &str, text: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.file(0);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() >= self.max_bytes) {
            // Sem conseguir girar (arquivo aberto em outro programa), segue
            // no mesmo arquivo em vez de perder a linha.
            let _ = self.rotate();
        }
        let line = format!(
            "{} {level:<5} {}\n",
            utc(crate::db::now()),
            redact(text).replace(['\r', '\n'], " ")
        );
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())
    }
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

/// Liga o registro em `dir`. Sem isto (testes, CLI), nada vai para o disco.
pub fn init(dir: &Path) {
    let _ = LOGGER.set(Mutex::new(Logger::new(dir)));
}

fn put(level: &str, text: &str) {
    if let Some(l) = LOGGER.get() {
        let l = l.lock().unwrap_or_else(|e| e.into_inner());
        let _ = l.write(level, text);
    }
}

pub fn info(text: impl AsRef<str>) {
    put("INFO", text.as_ref());
}

/// Avisos e erros também saem no terminal, quando há um.
pub fn warn(text: impl AsRef<str>) {
    eprintln!("{}", text.as_ref());
    put("AVISO", text.as_ref());
}

pub fn error(text: impl AsRef<str>) {
    eprintln!("{}", text.as_ref());
    put("ERRO", text.as_ref());
}

/// Tira dos links o que pode ser segredo.
pub fn redact(text: &str) -> String {
    static URL: OnceLock<regex::Regex> = OnceLock::new();
    let re = URL.get_or_init(|| {
        regex::Regex::new(r#"(?i)(https?://)(?:[^\s/?#"'<>@]*@)?([^\s?#"'<>]*)([?#][^\s"'<>]*)?"#)
            .expect("expressão fixa")
    });
    re.replace_all(text, |c: &regex::Captures| {
        let cut = if c.get(3).is_some() { "…" } else { "" };
        format!("{}{}{cut}", &c[1], &c[2])
    })
    .into_owned()
}

/// `2026-12-28T14:05:09Z`, sem depender de biblioteca de datas.
fn utc(unix: i64) -> String {
    let (days, secs) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Dias → data civil (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(1_798_466_709), "2026-12-28T14:05:09Z");
    }

    #[test]
    fn secrets_leave_links() {
        assert_eq!(
            redact("falhou https://mega.nz/file/abc#CHAVE (404)"),
            "falhou https://mega.nz/file/abc… (404)"
        );
        assert_eq!(redact("https://eu:senha@x.com/a?t=1"), "https://x.com/a…");
        assert_eq!(redact("https://x.com/a.zip"), "https://x.com/a.zip");
        assert_eq!(redact("sem link"), "sem link");
    }

    #[test]
    fn rotates_and_keeps_a_few() {
        let dir = tempfile::tempdir().unwrap();
        let l = Logger {
            dir: dir.path().join("logs"),
            max_bytes: 1,
        };
        for i in 0..8 {
            l.write("INFO", &format!("linha\n{i}")).unwrap();
        }
        let read = |n| std::fs::read_to_string(l.file(n)).unwrap();
        assert!(read(0).ends_with("INFO  linha 7\n"));
        assert!(read(KEEP).ends_with("linha 3\n"));
        assert!(!l.file(KEEP + 1).exists());
    }
}
