use super::*;
use std::{
    fs,
    io::{self, Read, Seek, Write},
    process::{Command, Stdio},
};
use vz_core::config::ExtractWorkers;

fn first(name: &str) -> bool {
    vz_guard::archive::is_first_volume(name)
        || [".tar", ".gz", ".tgz", ".xz", ".bz2", ".zst"]
            .iter()
            .any(|ext| name.to_ascii_lowercase().ends_with(ext))
}

// Só inclui nomes contíguos presentes entre os downloads deste pacote.
fn volumes(first: &Path, known: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let mut result = vec![first.to_owned()];
    let Some(file) = first.file_name().and_then(|n| n.to_str()) else {
        return result;
    };
    let lower = file.to_ascii_lowercase();
    for i in 2..=known.len() {
        let next = if lower.ends_with(".001") {
            format!("{}{:03}", &file[..file.len() - 3], i)
        } else if let Some(stem) = lower.strip_suffix(".rar") {
            if let Some(pos) = stem
                .rfind(".part")
                .filter(|p| stem[p + 5..].trim_start_matches('0') == "1")
            {
                format!(
                    "{}{:0width$}{}",
                    &file[..pos + 5],
                    i,
                    &file[stem.len()..],
                    width = stem.len() - pos - 5
                )
            } else {
                format!("{}.r{:02}", &file[..stem.len()], i - 2)
            }
        } else {
            break;
        };
        let p = first.with_file_name(next);
        if !known.contains(&p) {
            break;
        }
        result.push(p);
    }
    result
}
pub(super) fn schedule(inner: &Arc<Inner>, id: PackageId) {
    let inner = inner.clone();
    let cfg = inner.cfg.read().unwrap().clone();
    let (pkg, files, known) = {
        let db = inner.db.lock().unwrap();
        let Ok(pkg) = db.package(id) else { return };
        if !pkg.extract.unwrap_or(cfg.extract) {
            return;
        }
        let Ok(links) = db.links() else { return };
        let mut files = vec![];
        let mut known = HashSet::new();
        for l in links.into_iter().filter(|l| l.package == id) {
            if l.state != LinkState::Finished {
                return;
            }
            known.insert(file_dest(&pkg.dest, &l.name));
            if first(&l.name) {
                files.push(file_dest(&pkg.dest, &l.name))
            }
        }
        (pkg, files, known)
    };
    if files.is_empty() {
        return;
    }
    // A senha também pode ser salva pela thread da interface.
    inner.rt.clone().spawn(async move {
        let limit = match cfg.extract_workers {
            ExtractWorkers::Fixed(n) => usize::from(n.max(1)),
            ExtractWorkers::Auto { .. } => {
                std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).max(1))
            }
        };
        let mut system = sysinfo::System::new();
        let mut disks = crate::diskload::DiskLoad::new();
        loop {
            if inner.shutdown.load(Ordering::Relaxed) {
                return;
            }
            if let ExtractWorkers::Auto {
                max_cpu_percent,
                min_free_ram_mb,
                max_disk_percent,
            } = cfg.extract_workers
            {
                system.refresh_cpu_usage();
                let _ = disks.busy_percent();
                tokio::time::sleep(Duration::from_millis(500)).await;
                system.refresh_cpu_usage();
                system.refresh_memory();
                // Disco: a mesma janela de 500 ms da CPU. Sem leitura, não barra.
                let disk_busy = max_disk_percent < 100
                    && disks
                        .busy_percent()
                        .is_some_and(|b| b > f64::from(max_disk_percent));
                if system.global_cpu_usage() > max_cpu_percent.max(1) as f32
                    || system.available_memory() < u64::from(min_free_ram_mb) * 1048576
                    || disk_busy
                {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            }
            {
                let mut active = inner.extracting.lock().unwrap();
                if active.contains(&id) {
                    return;
                }
                if active.len() < limit {
                    active.insert(id);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        let scanner = inner.scanner.read().unwrap().clone();
        for path in files {
            let sources = volumes(&path, &known);
            let space = sources
                .iter()
                .filter_map(|p| p.metadata().ok())
                .fold(cfg.disk_margin_mb.saturating_mul(MB), |total, m| {
                    total.saturating_add(m.len())
                });
            if let Err(reason) = vz_guard::space::check(&pkg.dest, space) {
                inner.bus.emit(Event::Notice {
                    level: NoticeLevel::Warning,
                    text: format!("Extração pendente de {}: {reason}", pkg.name),
                });
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let pass = pkg.password.clone();
            let candidates = inner
                .vault
                .lock()
                .unwrap()
                .as_ref()
                .map(|v| v.data.passwords.clone())
                .unwrap_or_default();
            if pass.is_none()
                && candidates.is_empty()
                && matches!(
                    vz_guard::archive::protection(&path),
                    vz_guard::archive::Protection::Encrypted(_)
                )
            {
                continue;
            }
            let av = scanner.clone();
            let shared = inner.clone();
            let result = tokio::task::spawn_blocking(move || {
                let mut passwords = pass
                    .as_deref()
                    .into_iter()
                    .chain(candidates.iter().map(|p| p.as_str()))
                    .peekable();
                let out = loop {
                    let candidate = passwords.next();
                    match unpack(
                        &path,
                        candidate,
                        cfg.defender_scan.then_some(av.as_ref()),
                        cfg.disk_margin_mb.saturating_mul(MB),
                    ) {
                        Err(e)
                            if e.kind() == io::ErrorKind::PermissionDenied
                                && passwords.peek().is_some() =>
                        {
                            continue
                        }
                        r => {
                            let out = r?;
                            if candidate.is_some()
                                && candidate != pass.as_deref()
                                && matches!(
                                    vz_guard::archive::protection(&path),
                                    vz_guard::archive::Protection::Encrypted(_)
                                )
                            {
                                let _ = shared
                                    .db
                                    .lock()
                                    .unwrap()
                                    .set_package_password(id, candidate);
                            }
                            break out;
                        }
                    }
                };
                if cfg.delete_archives_after_extract || cfg.trash_archives_after_extract {
                    for src in sources.iter().rev() {
                        let removed = if cfg.trash_archives_after_extract {
                            trash::delete(src).map_err(io::Error::other)
                        } else {
                            fs::remove_file(src)
                        };
                        if let Err(e) = removed {
                            shared.bus.emit(Event::Notice {
                                level: NoticeLevel::Warning,
                                text: format!(
                                    "Extraído, mas não foi possível remover {}: {e}",
                                    src.display()
                                ),
                            });
                            break;
                        }
                    }
                }
                Ok::<_, io::Error>(out)
            })
            .await;
            let (level, text) = match result {
                Ok(Ok(out)) => (NoticeLevel::Info, format!("Extraído em {}", out.display())),
                Ok(Err(e))
                    if e.kind() == io::ErrorKind::PermissionDenied
                        && e.to_string() == "senha inválida" =>
                {
                    inner.bus.emit(Event::PasswordNeeded {
                        package: id,
                        file: name,
                        archive: true,
                        message: "Confira a senha do compactado".into(),
                    });
                    continue;
                }
                Ok(Err(e)) => (NoticeLevel::Error, format!("Falha ao extrair {name}: {e}")),
                Err(e) => (NoticeLevel::Error, e.to_string()),
            };
            inner.bus.emit(Event::Notice { level, text });
        }
        inner.extracting.lock().unwrap().remove(&id);
    });
}

fn unpack(
    path: &Path,
    password: Option<&str>,
    scanner: Option<&dyn vz_guard::Scanner>,
    margin: u64,
) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("arquivo sem diretório"))?;
    let dest = dir.join(format!(
        "{} - {}",
        path.file_stem().unwrap_or_default().to_string_lossy(),
        vz_core::lang::tr("extraído")
    ));
    if dest.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "destino já existe",
        ));
    }
    let stage = tempfile::Builder::new()
        .prefix(".vz-extract-")
        .tempdir_in(dir)?;
    let mut cmd = Command::new("7z");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    // Um pipe cheio bloquearia o 7z enquanto monitoramos o espaço livre.
    let mut errors = tempfile::tempfile_in(dir)?;
    let mut child = cmd
        .args(["x", "-y", "-aos", "-sccUTF-8"])
        .arg("--")
        .arg(&path)
        .current_dir(stage.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(errors.try_clone()?)
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        let _ = writeln!(input, "{}", password.unwrap_or_default());
    }
    let status = loop {
        if let Err(shortage) = vz_guard::space::check(dir, margin) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(shortage.to_string()));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    if !status.success() {
        errors.rewind()?;
        let mut message = Vec::new();
        errors.take(65536).read_to_end(&mut message)?;
        let reason = String::from_utf8_lossy(&message).to_lowercase();
        if reason.contains("password") {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "senha inválida",
            ));
        }
        return Err(io::Error::other(format!("7-Zip retornou {}", status)));
    }
    for entry in walkdir::WalkDir::new(stage.path()) {
        let entry = entry?;
        if !entry.file_type().is_file() && !entry.file_type().is_dir() {
            return Err(io::Error::other("tipo de arquivo não permitido"));
        }
    }
    // Uma verificação da pasta inteira (o Defender varre recursivamente);
    // como no download, só uma ameaça reprova: antivírus indisponível não
    // impede a extração.
    if let Some(av) = scanner {
        if let vz_guard::AvResult::Threat(name) = av.scan(stage.path()) {
            return Err(io::Error::other(format!(
                "o antivírus encontrou uma ameaça no conteúdo: {name}"
            )));
        }
    }
    fs::rename(stage.path(), &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_contiguous_volumes() {
        for names in [
            ["a.part01.rar", "a.part02.rar", "a.part04.rar"],
            ["a.7z.001", "a.7z.002", "a.7z.004"],
            ["a.rar", "a.r00", "a.r02"],
        ] {
            let known = names.map(PathBuf::from).into_iter().collect();
            assert_eq!(
                volumes(Path::new(names[0]), &known),
                names[..2].iter().map(PathBuf::from).collect::<Vec<_>>()
            );
        }
    }
    #[test]
    fn encrypted_multipart() {
        if Command::new("7z").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("test.txt"), vec![42u8; 4096]).unwrap();
        let result = Command::new("7z")
            .args(["a", "-mx0", "-v1k", "-ptest", "example.7z", "test.txt"])
            .current_dir(d.path())
            .output()
            .unwrap();
        assert!(result.status.success());
        let path = d.path().join("example.7z.001");
        assert!(unpack(&path, Some("test"), None, u64::MAX)
            .unwrap_err()
            .to_string()
            .contains("espaço insuficiente"));
        assert!(unpack(&path, Some("wrong"), None, 0).is_err());
        let out = unpack(&path, Some("test"), None, 0).unwrap();
        assert_eq!(fs::read(out.join("test.txt")).unwrap(), vec![42u8; 4096]);
        assert!(unpack(&path, Some("test"), None, 0).is_err());
    }
}
