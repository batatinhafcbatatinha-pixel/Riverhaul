//! Formatação para humanos e nomes de arquivo seguros no Windows.

use std::path::{Path, PathBuf};
use std::time::Duration;

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Torna um nome válido como arquivo/pasta no Windows.
///
/// Nomes longos são cortados no meio para preservar começo e fim
/// (extensão, `.partN.rar`), assim partes diferentes não colidem.
pub fn sanitize(s: &str) -> String {
    let o: String = s
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut t: String = o.trim().trim_end_matches(['.', ' ']).to_string();
    let chars: Vec<char> = t.chars().collect();
    if chars.len() > 120 {
        let head: String = chars[..78].iter().collect();
        let tail: String = chars[chars.len() - 40..].iter().collect();
        t = format!("{}~{}", head.trim_end(), tail);
    }
    if t.is_empty() {
        return "_".into();
    }
    let stem = t.split('.').next().unwrap_or("").to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        t.insert(0, '_');
    }
    t
}

/// Caminho final de um arquivo dentro de `dir` (aceita `a/b.zip`, ignora `..`).
pub fn file_dest(dir: &Path, name: &str) -> PathBuf {
    let mut p = dir.to_path_buf();
    for seg in name.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        p.push(sanitize(seg));
    }
    p
}

/// Subpasta do pacote a partir do modelo das configurações. Variáveis:
/// `{pacote}`, `{host}` e `{data}` (AAAA-MM-DD), ou `{package}` e `{date}`. `/` ou `\\` criam níveis;
/// cada nível é limpo com [`sanitize`] e `.`/`..`/vazios são ignorados.
/// Modelo vazio ou sem nenhum nível válido equivale a `{pacote}`.
pub fn package_dir(template: &str, package: &str, host: &str, date: &str) -> PathBuf {
    let mut p = PathBuf::new();
    for seg in template.split(['/', '\\']) {
        let seg = seg
            .replace("{pacote}", package)
            .replace("{package}", package)
            .replace("{host}", host)
            .replace("{data}", date)
            .replace("{date}", date);
        let seg = seg.trim();
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        p.push(sanitize(seg));
    }
    if p.as_os_str().is_empty() {
        p.push(sanitize(package));
    }
    p
}

/// `1536` → `"1,5 KB"`. Usa base 1024 e a vírgula ou o ponto da língua.
pub fn human_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut f = b as f64;
    let mut i = 0;
    while f >= 1024.0 && i < 4 {
        f /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        crate::lang::decimal(format!("{f:.1} {}", U[i]))
    }
}

/// Velocidade em bytes/s → `"12,3 MB/s"`.
pub fn human_speed(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".into();
    }
    format!("{}/s", human_size(bytes_per_sec as u64))
}

/// Duração curta: `"45s"`, `"3 min"`, `"2h 05min"`, `"1d 3h"`.
pub fn human_duration(d: Duration) -> String {
    let s = d.as_secs() + u64::from(d.subsec_nanos() > 0);
    match s {
        0..=59 => format!("{}s", s.max(1)),
        60..=3599 => format!("{} min", s.div_ceil(60)),
        3600..=86_399 => format!("{}h {:02}min", s / 3600, (s % 3600) / 60),
        _ => format!("{}d {}h", s / 86_400, (s % 86_400) / 3600),
    }
}

/// Tempo para baixar `bytes` a `bytes_per_sec`; `None` se a velocidade for zero.
pub fn eta(bytes: u64, bytes_per_sec: f64) -> Option<Duration> {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return None;
    }
    Some(Duration::from_secs_f64(bytes as f64 / bytes_per_sec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_dir_templates() {
        let d = |t| package_dir(t, "Série: T1", "mega.nz", "2026-12-17");
        assert_eq!(d("{pacote}"), PathBuf::from("Série_ T1"));
        assert_eq!(d(""), PathBuf::from("Série_ T1"));
        assert_eq!(d("{package} {date}"), PathBuf::from("Série_ T1 2026-12-17"));
        assert_eq!(
            d("{host}/{pacote}"),
            PathBuf::from("mega.nz").join("Série_ T1")
        );
        assert_eq!(
            d("{data}\\{host}"),
            PathBuf::from("2026-12-17").join("mega.nz")
        );
        // Sem escapar da pasta de downloads.
        assert_eq!(d("../{pacote}"), PathBuf::from("Série_ T1"));
        assert_eq!(d("../.."), PathBuf::from("Série_ T1"));
        assert_eq!(d("Filmes {data}"), PathBuf::from("Filmes 2026-12-17"));
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(Duration::from_millis(10)), "1s");
        assert_eq!(human_duration(Duration::from_secs(90)), "2 min");
        assert_eq!(
            human_duration(Duration::from_secs(3 * 3600 + 300)),
            "3h 05min"
        );
        assert_eq!(human_duration(Duration::from_secs(27 * 3600)), "1d 3h");
    }

    #[test]
    fn eta_values() {
        assert_eq!(eta(100, 0.0), None);
        assert_eq!(eta(1000, 100.0), Some(Duration::from_secs(10)));
    }

    #[test]
    fn sanitize_windows_names() {
        assert_eq!(sanitize("A: B?"), "A_ B_");
        assert_eq!(sanitize("x/y\\z*\"<>|"), "x_y_z_____");
        assert_eq!(sanitize("  arquivo.  "), "arquivo");
        assert_eq!(sanitize(""), "_");
        assert_eq!(sanitize("con"), "_con");
        assert_eq!(sanitize("NUL.txt"), "_NUL.txt");
    }

    #[test]
    fn long_names_keep_part_suffix() {
        let base = "x".repeat(200);
        let a = sanitize(&format!("{base}.part1.rar"));
        let b = sanitize(&format!("{base}.part2.rar"));
        assert_ne!(a, b);
        assert!(a.ends_with(".part1.rar"));
        assert!(a.chars().count() <= 120);
    }

    #[test]
    fn file_dest_blocks_traversal() {
        let d = Path::new("base");
        assert_eq!(file_dest(d, "../../x.zip"), Path::new("base").join("x.zip"));
        assert_eq!(
            file_dest(d, "a/b:c.zip"),
            Path::new("base").join("a").join("b_c.zip")
        );
    }

    #[test]
    fn sizes_and_speeds() {
        assert_eq!(human_size(500), "500 B");
        assert_eq!(human_size(1536), "1,5 KB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3,0 GB");
        assert_eq!(human_speed(0.0), "0 B/s");
        assert_eq!(human_speed(2.5 * 1024.0 * 1024.0), "2,5 MB/s");
    }
}
