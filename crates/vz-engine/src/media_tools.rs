use std::{
    io,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;
use vz_guard::{hash::hash_file, Algo, Scanner};

pub(super) fn home() -> PathBuf {
    vz_core::data_dir().join("media-tools")
}

async fn fetch(
    client: &reqwest::Client,
    repo: &str,
    name: &str,
    dir: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    let api = format!("https://api.github.com/repos/{repo}/releases/latest");
    let release = client
        .get(api)
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
    let asset = release["assets"]
        .as_array()
        .and_then(|items| items.iter().find(|a| a["name"] == name))
        .ok_or("arquivo ausente na publicação")?;
    let url = asset["browser_download_url"]
        .as_str()
        .ok_or("URL ausente")?;
    let digest = asset["digest"]
        .as_str()
        .and_then(|v| v.strip_prefix("sha256:"))
        .ok_or("SHA-256 ausente")?;
    let expected = asset["size"].as_u64().ok_or("tamanho ausente")?;
    if !url.starts_with(&format!("https://github.com/{repo}/releases/download/"))
        || expected > 512 * 1024 * 1024
        || digest.len() != 64
    {
        return Err("publicação inválida".into());
    }
    let mut response = client.get(url).send().await?.error_for_status()?;
    let path = dir.join(name);
    let mut output = tokio::fs::File::create(&path).await?;
    let mut count = 0;
    while let Some(chunk) = response.chunk().await? {
        count += chunk.len() as u64;
        if count > expected {
            return Err("tamanho acima do esperado".into());
        }
        output.write_all(&chunk).await?;
    }
    output.flush().await?;
    drop(output);
    let file = path.clone();
    let hashes = tokio::task::spawn_blocking(move || hash_file(&file, &[Algo::Sha256])).await??;
    if count != expected || hashes[0].1 != digest {
        return Err("o SHA-256 ou tamanho não confere".into());
    }
    Ok(path)
}

/// Tira `bin/ffmpeg.exe` e `bin/ffprobe.exe` do zip do FFmpeg (sem 7-Zip).
fn extract_ffmpeg(zip: &Path, stage: &Path) -> io::Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip)?)
        .map_err(|e| io::Error::other(format!("zip do FFmpeg inválido: {e}")))?;
    let mut found = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| io::Error::other(format!("zip do FFmpeg inválido: {e}")))?;
        let name = entry.name().replace('\\', "/");
        let file = name.rsplit('/').next().unwrap_or("");
        if entry.is_file() && name.contains("/bin/") && matches!(file, "ffmpeg.exe" | "ffprobe.exe")
        {
            let mut out = std::fs::File::create(stage.join(file))?;
            io::copy(&mut entry, &mut out)?;
            found += 1;
        }
    }
    if found < 2 {
        return Err(io::Error::other(
            "o zip do FFmpeg não tem ffmpeg.exe e ffprobe.exe",
        ));
    }
    Ok(())
}

fn install(zip: &Path, stage: &Path, dest: &Path) -> io::Result<()> {
    extract_ffmpeg(zip, stage)?;
    let names = ["yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe"];
    for file in names {
        let src = stage.join(file);
        if !src.is_file() {
            return Err(io::Error::other(format!(
                "{file} sumiu depois de baixado (o antivírus pode tê-lo removido)"
            )));
        }
        if let vz_guard::AvResult::Threat(t) = vz_guard::Defender.scan(&src) {
            return Err(io::Error::other(format!("o antivírus acusou {file}: {t}")));
        }
    }
    for file in names {
        std::fs::rename(stage.join(file), dest.join(file))?
    }
    Ok(())
}

/// Um programa responde a `--version`? (no PATH ou caminho completo)
async fn runs(program: &std::ffi::OsStr) -> bool {
    let mut cmd = tokio::process::Command::new(program);
    cmd.arg(if program.to_string_lossy().contains("ff") {
        "-version"
    } else {
        "--version"
    })
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(30), cmd.status()).await,
        Ok(Ok(s)) if s.success()
    )
}

/// yt-dlp e FFmpeg prontos? (os do Riverhaul ou os do sistema)
async fn available() -> bool {
    let home = home();
    let ytdlp = home.join("yt-dlp.exe");
    let ffmpeg = home.join("ffmpeg.exe");
    let has_ytdlp = (cfg!(windows) && ytdlp.is_file()) || runs("yt-dlp".as_ref()).await;
    let has_ffmpeg = (cfg!(windows) && ffmpeg.is_file()) || runs("ffmpeg".as_ref()).await;
    has_ytdlp && has_ffmpeg
}

/// Garante yt-dlp e FFmpeg antes do primeiro vídeo: se faltar algum, baixa
/// os dois (uma instalação por vez, mesmo com vários vídeos na fila).
pub async fn ensure() -> Result<(), String> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    if available().await {
        return Ok(());
    }
    let _guard = LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    if available().await {
        return Ok(());
    }
    update().await.map_err(|e| e.to_string())?;
    if available().await {
        Ok(())
    } else {
        Err("yt-dlp ou FFmpeg não respondem depois da instalação".into())
    }
}

pub async fn update() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err("atualização disponível para Windows x64".into());
    }
    let home = home();
    std::fs::create_dir_all(&home)?;
    let temp = tempfile::tempdir_in(&home)?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .user_agent("Riverhaul/0.1")
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    fetch(&client, "yt-dlp/yt-dlp", "yt-dlp.exe", temp.path()).await?;
    let zip = fetch(
        &client,
        "FFmpeg-Builds/FFmpeg-Builds",
        "ffmpeg-master-latest-win64-gpl.zip",
        temp.path(),
    )
    .await?;
    tokio::task::spawn_blocking(move || install(&zip, temp.path(), &home)).await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Instala de verdade numa pasta de dados separada (rede, ~150 MB):
    /// `RIVERHAUL_DATA_DIR=<pasta vazia> cargo test -p vz-engine install_live -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn install_live() {
        assert!(
            std::env::var_os("RIVERHAUL_DATA_DIR").is_some(),
            "defina RIVERHAUL_DATA_DIR"
        );
        super::update().await.unwrap();
        for exe in ["yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe"] {
            let p = super::home().join(exe);
            assert!(super::runs(p.as_os_str()).await, "{exe} não roda");
        }
    }
}
