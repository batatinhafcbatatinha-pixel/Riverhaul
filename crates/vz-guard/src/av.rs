//! Antivírus: Windows Defender pela linha de comando (`MpCmdRun.exe`), que
//! já vem no Windows. Em outros sistemas fica "indisponível".

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvResult {
    Clean,
    /// Nome da ameaça, quando o Defender informa.
    Threat(String),
    Unavailable,
    Skipped,
}

pub trait Scanner: Send + Sync {
    fn scan(&self, path: &Path) -> AvResult;
}

#[derive(Default)]
pub struct Defender;

impl Defender {
    /// `MpCmdRun.exe` mais recente (as atualizações ficam em ProgramData).
    pub fn exe() -> Option<PathBuf> {
        let pd = std::env::var_os("ProgramData").map(PathBuf::from);
        if let Some(pd) = pd {
            let platform = pd
                .join("Microsoft")
                .join("Windows Defender")
                .join("Platform");
            if let Ok(rd) = std::fs::read_dir(platform) {
                let mut vers: Vec<PathBuf> = rd
                    .filter_map(|e| e.ok().map(|e| e.path().join("MpCmdRun.exe")))
                    .filter(|p| p.exists())
                    .collect();
                vers.sort();
                if let Some(p) = vers.pop() {
                    return Some(p);
                }
            }
        }
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from)?;
        Some(pf.join("Windows Defender").join("MpCmdRun.exe")).filter(|p| p.exists())
    }
}

/// Nome da ameaça na saída do MpCmdRun (`Threat                  : EICAR...`).
pub fn threat_name(output: &str) -> String {
    output
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.trim().eq_ignore_ascii_case("threat")).then(|| v.trim().to_string())
        })
        .unwrap_or_default()
}

/// A saída confirma ameaça? ("found N threats" com N > 0, ou a lista).
pub fn found_threats(output: &str) -> bool {
    output.contains("LIST OF DETECTED THREATS")
        || output.lines().any(|l| {
            l.split_once(" found ")
                .and_then(|(_, rest)| rest.split_whitespace().next()?.parse::<u64>().ok())
                .is_some_and(|n| n > 0)
        })
}

fn windows_path(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().replace('/', "\\"))
    } else {
        path.to_path_buf()
    }
}

impl Scanner for Defender {
    fn scan(&self, path: &Path) -> AvResult {
        let Some(exe) = Self::exe() else {
            return AvResult::Unavailable;
        };
        // O MpCmdRun não aceita "/" no caminho (falha com hr=0x80508023 e
        // sai com 2, o mesmo código de ameaça).
        let path = windows_path(path);
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"])
            .arg(&path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        match cmd.output() {
            Ok(o) => match o.status.code() {
                Some(0) => AvResult::Clean,
                Some(2) => {
                    let out = String::from_utf8_lossy(&o.stdout);
                    if found_threats(&out) {
                        AvResult::Threat(threat_name(&out))
                    } else {
                        // Código 2 também é erro do próprio MpCmdRun.
                        AvResult::Unavailable
                    }
                }
                _ => AvResult::Unavailable,
            },
            Err(_) => AvResult::Unavailable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_threat_name() {
        let out = "Scan starting...\nScan finished.\nScanning C:\\x found 1 threats.\n\n<===========================LIST OF DETECTED THREATS==========================>\n----------------------------- Threat information ------------------------------\nThreat                  : Virus:DOS/EICAR_Test_File\nResources               : 1 total\n";
        assert_eq!(threat_name(out), "Virus:DOS/EICAR_Test_File");
        assert_eq!(threat_name("nada"), "");
        assert!(found_threats(out));
        assert!(!found_threats(
            "Scan starting...\nCmdTool: Failed with hr = 0x80508023."
        ));
        assert!(!found_threats("Scanning C:\\x found no threats."));
    }

    #[test]
    #[cfg(windows)]
    fn defender_scans_clean_file_if_present() {
        if Defender::exe().is_none() {
            return; // máquina sem Defender
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("limpo.txt");
        std::fs::write(&p, b"arquivo comum").unwrap();
        let r = Defender.scan(&p);
        assert!(
            matches!(r, AvResult::Clean | AvResult::Unavailable),
            "{r:?}"
        );
    }
}
