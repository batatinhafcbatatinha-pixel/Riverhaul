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

impl Scanner for Defender {
    fn scan(&self, path: &Path) -> AvResult {
        let Some(exe) = Self::exe() else {
            return AvResult::Unavailable;
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"])
            .arg(path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        match cmd.output() {
            Ok(o) => match o.status.code() {
                Some(0) => AvResult::Clean,
                Some(2) => AvResult::Threat(threat_name(&String::from_utf8_lossy(&o.stdout))),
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
