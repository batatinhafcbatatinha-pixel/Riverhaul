use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
};

const HOSTS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "youtube-nocookie.com",
    "vimeo.com",
    "dailymotion.com",
    "dai.ly",
    "twitch.tv",
    "tiktok.com",
    "pinterest.com",
    "soundcloud.com",
    "bilibili.com",
    "rumble.com",
    "ted.com",
    "odysee.com",
    "facebook.com",
    "instagram.com",
    "x.com",
    "twitter.com",
    "reddit.com",
    "bandcamp.com",
    "mixcloud.com",
    "niconico.jp",
    "nicovideo.jp",
    "vk.com",
    "streamable.com",
    "peertube.tv",
    "b23.tv",
    "bitchute.com",
    "kaltura.com",
    "lbry.tv",
    "kick.com",
];

fn covers(domain: &str, host: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|p| p.is_empty() || p.ends_with('.'))
}

pub fn supported(host: &str) -> bool {
    HOSTS.iter().any(|h| covers(h, host))
}

/// Domínio em que a conta de um site de vídeo é guardada. Endereços curtos
/// e antigos usam a sessão do principal.
pub fn account_domain(host: &str) -> Option<&'static str> {
    let host = host.strip_prefix("www.").unwrap_or(host);
    HOSTS.iter().find(|h| covers(h, host)).map(|h| match *h {
        "youtu.be" | "youtube-nocookie.com" => "youtube.com",
        "dai.ly" => "dailymotion.com",
        "b23.tv" => "bilibili.com",
        "twitter.com" => "x.com",
        "niconico.jp" => "nicovideo.jp",
        other => other,
    })
}

/// Sessão do cofre para o yt-dlp.
pub struct Session {
    pub domain: String,
    pub cookie: String,
}

/// O yt-dlp só lê cookies de um arquivo. Na linha de comando eles ficariam
/// à vista dos outros programas. A pasta é temporária e some no fim.
fn cookie_file(session: &Session) -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new().prefix("vz-sessao-").tempdir()?;
    std::fs::write(
        dir.path().join("cookies.txt"),
        cookies::to_netscape(&session.cookie, &session.domain),
    )?;
    Ok(dir)
}

fn with_session(
    cmd: &mut Command,
    session: Option<&Session>,
) -> std::io::Result<Option<tempfile::TempDir>> {
    let Some(session) = session else {
        return Ok(None);
    };
    let dir = cookie_file(session)?;
    cmd.arg("--cookies").arg(dir.path().join("cookies.txt"));
    Ok(Some(dir))
}

/// Página de playlist do YouTube. O link de um vídeo aberto dentro de uma
/// playlist (`watch?v=…&list=…`) continua sendo só o vídeo.
pub fn is_playlist(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.host_str().is_some_and(|h| covers("youtube.com", h))
            && u.path().trim_end_matches('/') == "/playlist"
            && u.query_pairs().any(|(k, v)| k == "list" && !v.is_empty())
    })
}

fn parse_playlist(data: &[u8]) -> std::result::Result<Vec<Expanded>, PluginError> {
    let list: serde_json::Value = serde_json::from_slice(data)
        .map_err(|_| PluginError::Failed("resposta inválida do yt-dlp".into()))?;
    let package = list["title"].as_str().map(str::to_owned);
    Ok(list["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let id = v["id"].as_str().filter(|id| track_id(id))?;
            let title = v["title"].as_str().unwrap_or(id);
            // Fora do ar: o YouTube mantém a vaga na lista.
            if matches!(title, "[Private video]" | "[Deleted video]") {
                return None;
            }
            Some(Expanded {
                url: format!("https://www.youtube.com/watch?v={id}"),
                name: Some(title.to_owned()),
                package: package.clone(),
                ..Expanded::default()
            })
        })
        .collect())
}

/// Lista os vídeos de uma playlist sem abrir um por um.
pub async fn playlist(
    url: &str,
    session: Option<Session>,
) -> std::result::Result<Vec<Expanded>, PluginError> {
    let fail = |m: String| PluginError::Failed(m);
    if !cfg!(test) {
        media_tools::ensure()
            .await
            .map_err(|e| fail(format!("não foi possível preparar o yt-dlp: {e}")))?;
    }
    let mut cmd = media_command();
    let _cookies =
        with_session(&mut cmd, session.as_ref()).map_err(|e| fail(format!("yt-dlp: {e}")))?;
    let result = tokio::time::timeout(
        Duration::from_secs(180),
        cmd.args([
            "--ignore-config",
            "--flat-playlist",
            "--dump-single-json",
            "--",
            url,
        ])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output(),
    )
    .await
    .map_err(|_| fail("tempo esgotado ao ler a playlist".into()))?
    .map_err(|e| fail(format!("yt-dlp: {e}")))?;
    if !result.status.success() {
        return Err(fail(
            "não foi possível ler a playlist; se ela for privada, salve a conta do YouTube em Contas"
                .into(),
        ));
    }
    parse_playlist(&result.stdout)
}

pub fn container(cfg: &Config) -> &'static str {
    match cfg.video_container {
        1 => "mkv",
        2 => "webm",
        _ => "mp4",
    }
}
/// O motivo de o yt-dlp ter falhado, quando dá para fazer algo a respeito.
fn failure(stderr: &str, has_account: bool) -> &'static str {
    let error = stderr
        .lines()
        .rfind(|l| l.starts_with("ERROR:"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let login = ["--cookies", "log in", "login", "sign in", "authentication"]
        .iter()
        .any(|w| error.contains(w));
    match (login, has_account) {
        (true, false) => "o site pede login para este vídeo; salve a sua conta em Contas",
        (true, true) => "o site recusou a conta salva; entre de novo em Contas",
        _ => "yt-dlp não conseguiu baixar o formato escolhido. Confira o link, a predefinição e o FFmpeg.",
    }
}

fn media_command() -> Command {
    let home = media_tools::home();
    let local = home.join("yt-dlp.exe");
    let mut cmd = if cfg!(windows) && local.is_file() {
        Command::new(local)
    } else {
        Command::new("yt-dlp")
    };
    // No Windows ele escreveria na codificação do sistema, e um título com
    // acento ou emoji não seria lido.
    cmd.args(["--encoding", "utf-8"]);
    if cfg!(windows) && home.join("ffmpeg.exe").is_file() {
        cmd.arg("--ffmpeg-location").arg(home);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd
}
fn track_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn parse_tracks(data: &[u8]) -> std::result::Result<Vec<String>, String> {
    let meta: serde_json::Value =
        serde_json::from_slice(data).map_err(|_| "Resposta inválida do yt-dlp")?;
    let mut tracks = Vec::new();
    for f in meta["formats"].as_array().into_iter().flatten() {
        let field = |k: &str| f[k].as_str().unwrap_or("");
        let id = field("format_id");
        if field("vcodec") != "none" || matches!(field("acodec"), "" | "none") || !track_id(id) {
            continue;
        }
        let rate = f["abr"]
            .as_f64()
            .map(|v| format!(" · {v:.0} kb/s"))
            .unwrap_or_default();
        tracks.push(format!(
            "@{id} · {} {}{rate}",
            field("language"),
            field("acodec")
        ));
    }
    if tracks.is_empty() {
        return Err("Sem faixas separadas. Use o idioma ou a seleção automática.".into());
    }
    Ok(tracks)
}

pub async fn audio_tracks(
    url: &str,
    session: Option<Session>,
) -> std::result::Result<Vec<String>, String> {
    if !supported(&host_of(url)) || !url.starts_with("https://") {
        return Err("Use um link HTTPS de um site de vídeo compatível.".into());
    }
    let mut cmd = media_command();
    let _cookies = with_session(&mut cmd, session.as_ref()).map_err(|e| format!("yt-dlp: {e}"))?;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        cmd.args([
            "--ignore-config",
            "--no-playlist",
            "--skip-download",
            "--dump-single-json",
            "--",
            url,
        ])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output(),
    )
    .await
    .map_err(|_| "Tempo esgotado ao consultar as faixas.")?
    .map_err(|e| format!("yt-dlp: {e}"))?;
    if !result.status.success() {
        return Err("O yt-dlp não conseguiu listar as faixas.".into());
    }
    parse_tracks(&result.stdout)
}

fn format_selector(cfg: &Config) -> String {
    let codec = match cfg.video_codec {
        1 => "[vcodec^=avc]",
        2 => "[vcodec~='^(hev|hvc|h265)']",
        3 => "[vcodec^=vp9]",
        4 => "[vcodec^=av01]",
        _ => "",
    };
    let audio = if cfg.video_audio.is_empty() {
        String::new()
    } else {
        format!("[language^={}]", cfg.video_audio)
    };
    let v = format!("[height<=?{}]{codec}", cfg.video_height.clamp(144, 4320));
    if let Some(id) = cfg.video_audio.strip_prefix('@') {
        return format!("bv{v}+ba[format_id={id}]");
    }
    format!("bv{v}+ba{audio}/b{v}{audio}")
}
fn fail(e: std::io::Error) -> Done {
    Done::Failed(format!("yt-dlp: {e}"))
}
pub async fn download(
    cfg: &Config,
    url: &str,
    session: Option<&Session>,
    dest: &Path,
    ctl: &Control,
    progress: &Progress,
) -> std::result::Result<(u64, Option<tempfile::TempPath>, Option<String>), Done> {
    for lang in std::iter::once(&cfg.video_subtitles)
        .chain((!cfg.video_audio.starts_with('@')).then_some(&cfg.video_audio))
    {
        if lang.len() > 24 || !lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(Done::Failed("Idioma de vídeo inválido".into()));
        }
    }
    if cfg
        .video_audio
        .strip_prefix('@')
        .is_some_and(|id| !track_id(id))
    {
        return Err(Done::Failed("Faixa de áudio inválida".into()));
    }
    if supported(&host_of(url)) && url.contains("tiktok.com/") && url.contains("/photo/") {
        return Err(Done::Failed(
            "posts de fotos do TikTok ainda não têm suporte".into(),
        ));
    }
    // Primeiro vídeo: baixa yt-dlp e FFmpeg se ainda não estiverem aqui.
    if !cfg!(test) {
        media_tools::ensure()
            .await
            .map_err(|e| Done::Failed(format!("não foi possível preparar o yt-dlp: {e}")))?;
    }
    let parent = dest
        .parent()
        .ok_or_else(|| Done::Failed("Destino inválido".into()))?;
    std::fs::create_dir_all(parent).map_err(fail)?;
    let dir = tempfile::Builder::new()
        .prefix(".vz-video-")
        .tempdir_in(parent)
        .map_err(fail)?;
    let ext = container(cfg);
    let mut cmd = media_command();
    let _cookies = with_session(&mut cmd, session).map_err(fail)?;
    cmd.current_dir(dir.path())
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "--newline",
            "--no-simulate",
            "--print",
            "before_dl:vztitle:%(title)s",
            "--progress",
            "--progress-template",
            "download:%(progress.downloaded_bytes)s %(progress.total_bytes)s",
            "-o",
            "media.%(ext)s",
            "--merge-output-format",
            ext,
            "--remux-video",
            ext,
            "-f",
            &format_selector(cfg),
        ]);
    if !cfg.video_subtitles.is_empty() {
        cmd.args([
            "--write-subs",
            "--write-auto-subs",
            "--sub-langs",
            &format!("{}.*", cfg.video_subtitles),
        ]);
        if cfg.video_srt {
            cmd.args(["--convert-subs", "srt"]);
        } else {
            cmd.arg("--embed-subs");
        }
    }
    if let Some(rate) = cfg.speed_limit.filter(|n| *n > 0) {
        cmd.arg("--limit-rate").arg(rate.to_string());
    }
    let mut child = cmd.arg("--").arg(url).spawn().map_err(fail)?;
    let mut errors = child.stderr.take().unwrap();
    let errors = tokio::spawn(async move {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text).await;
        String::from_utf8_lossy(&text).into_owned()
    });
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut eof = false;
    let mut title = None;
    loop {
        tokio::select! {
        line=lines.next_line(),if !eof=>{
        if let Some(line)=line.map_err(fail)?{
        if let Some(t)=line.strip_prefix("vztitle:"){title=Some(t.trim().to_string()).filter(|t|!t.is_empty());continue}
        let mut fields=line.split_whitespace();
        if let Some(n)=fields.next().and_then(|n|n.parse().ok()){progress.external_progress(n,fields.next().and_then(|s|s.parse().ok()));}
        }else{eof=true}
        },
        status=child.wait()=>{
        if !status.map_err(fail)?.success(){
            let text=tokio::time::timeout(Duration::from_secs(3),errors).await.ok().and_then(|r|r.ok()).unwrap_or_default();
            return Err(Done::Failed(failure(&text,session.is_some()).into()));
        }
        break
        },
        _=tokio::time::sleep(Duration::from_millis(200))=>match ctl.signal(){
        vz_net::Signal::Run=>{},
        vz_net::Signal::Pause=>return Err(Done::Paused),
        vz_net::Signal::Cancel=>return Err(Done::Cancelled)
        }
        }
    }
    let file = dir.path().join(format!("media.{ext}"));
    let mut subtitle = None;
    if cfg.video_srt && !cfg.video_subtitles.is_empty() {
        for entry in std::fs::read_dir(dir.path()).map_err(fail)? {
            let entry = entry.map_err(fail)?;
            if entry.path().extension().is_some_and(|s| s == "srt")
                && entry.file_type().map_err(fail)?.is_file()
            {
                let tmp = tempfile::Builder::new()
                    .suffix(".srt")
                    .tempfile_in(parent)
                    .map_err(fail)?
                    .into_temp_path();
                std::fs::rename(entry.path(), &tmp).map_err(fail)?;
                subtitle = Some(tmp);
                break;
            }
        }
    }
    let size = file.metadata().map_err(fail)?.len();
    std::fs::rename(file, vz_net::part_path(dest)).map_err(fail)?;
    progress.external_progress(size, Some(size));
    Ok((size, subtitle, title))
}
#[test]
fn presets() {
    assert!(!supported("notyoutube.com"));
    assert!(supported("m.youtube.com"));
    let cfg = Config {
        video_codec: 1,
        video_audio: "pt".into(),
        ..Default::default()
    };
    assert_eq!(
        format_selector(&cfg),
        "bv[height<=?1080][vcodec^=avc]+ba[language^=pt]/b[height<=?1080][vcodec^=avc][language^=pt]"
    );
}

#[test]
fn accounts_use_the_main_domain() {
    assert_eq!(account_domain("youtu.be"), Some("youtube.com"));
    assert_eq!(account_domain("www.instagram.com"), Some("instagram.com"));
    assert_eq!(account_domain("mobile.twitter.com"), Some("x.com"));
    assert_eq!(account_domain("notyoutube.com"), None);
}

#[test]
fn session_goes_in_a_temporary_file_and_not_in_the_command() {
    let session = Session {
        domain: "youtube.com".into(),
        cookie: "SID=segredo".into(),
    };
    let mut cmd = Command::new("yt-dlp");
    let dir = with_session(&mut cmd, Some(&session)).unwrap().unwrap();
    let args = format!("{:?}", cmd.as_std().get_args().collect::<Vec<_>>());
    assert!(
        args.contains("--cookies") && !args.contains("segredo"),
        "{args}"
    );
    let file = dir.path().join("cookies.txt");
    assert!(std::fs::read_to_string(&file).unwrap().contains("segredo"));
    drop(dir);
    assert!(!file.exists());
}

#[test]
fn says_when_the_site_wants_a_login() {
    let error =
        "WARNING: x\nERROR: [Reddit] 1: Account authentication is required. Use --cookies\n";
    assert!(failure(error, false).contains("salve a sua conta"));
    assert!(failure(error, true).contains("recusou a conta"));
    assert!(failure("ERROR: Requested format is not available", false).contains("formato"));
    assert!(failure("", false).contains("formato"));
}

#[test]
fn titles_with_accents_are_read_as_utf8() {
    let cmd = media_command();
    let args: Vec<_> = cmd.as_std().get_args().collect();
    assert!(args.windows(2).any(|a| a == ["--encoding", "utf-8"]));
}

#[test]
fn youtube_playlists() {
    assert!(is_playlist("https://www.youtube.com/playlist?list=PL123"));
    assert!(is_playlist(
        "https://music.youtube.com/playlist?list=PL123&si=x"
    ));
    assert!(!is_playlist(
        "https://www.youtube.com/watch?v=abc&list=PL123"
    ));
    assert!(!is_playlist("https://www.youtube.com/playlist"));
    assert!(!is_playlist("https://notyoutube.com/playlist?list=PL123"));
    let items = parse_playlist(
        r#"{"title":"Aulas","entries":[
            {"id":"jNQXAC9IVRw","title":"Primeira"},
            {"id":"xxxxxxxxxxx","title":"[Private video]"},
            {"id":"../fora","title":"ruim"},
            {"id":"dQw4w9WgXcQ","title":null}]}"#
            .as_bytes(),
    )
    .unwrap();
    let got: Vec<_> = items
        .iter()
        .map(|i| (i.url.as_str(), i.name.as_deref().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("https://www.youtube.com/watch?v=jNQXAC9IVRw", "Primeira"),
            ("https://www.youtube.com/watch?v=dQw4w9WgXcQ", "dQw4w9WgXcQ"),
        ]
    );
    assert_eq!(items[0].package.as_deref(), Some("Aulas"));
}

#[tokio::test]
async fn local_media() {
    use axum::{routing::get, Router};
    let dir = tempfile::tempdir().unwrap();
    for name in ["yt-dlp", "ffmpeg", "ffprobe"] {
        if std::process::Command::new(name)
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
    }
    let created = Command::new("ffmpeg")
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=1920x1080:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "sample.mp4",
        ])
        .current_dir(dir.path())
        .output()
        .await
        .unwrap();
    assert!(created.status.success());
    let bytes = std::fs::read(dir.path().join("sample.mp4")).unwrap();
    let app = Router::new().route(
        "/sample.mp4",
        get(move || async move { ([("content-type", "video/mp4")], bytes) }),
    ).route("/sample",get(||async{axum::response::Html(r#"<html><head><title>Teste local</title></head><body><video controls><source src="/sample.mp4" type="video/mp4"><track kind="subtitles" srclang="pt" src="/pt.vtt"></video></body></html>"#)}))
    .route("/pt.vtt",get(||async{([("content-type","text/vtt")],"WEBVTT\n\n00:00:00.000 --> 00:00:00.900\nOlá\n")}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/sample", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dest = dir.path().join("video.mp4");
    let result = download(
        &Config {
            video_subtitles: "pt".into(),
            ..Default::default()
        },
        &url,
        None,
        &dest,
        &Control::default(),
        &Progress::default(),
    )
    .await;
    assert!(result.is_ok());
    assert!(vz_net::part_path(&dest).is_file());
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type,height"])
        .arg(vz_net::part_path(&dest))
        .output()
        .await
        .unwrap();
    let info = String::from_utf8_lossy(&probe.stdout);
    assert!(
        info.contains("height=1080") && info.contains("codec_type=subtitle"),
        "{info}"
    );
    let second = download(
        &Config {
            video_subtitles: "pt".into(),
            video_srt: true,
            ..Default::default()
        },
        &url,
        None,
        &dir.path().join("two.mp4"),
        &Control::default(),
        &Progress::default(),
    )
    .await
    .ok()
    .unwrap();
    assert!(std::fs::read_to_string(second.1.unwrap())
        .unwrap()
        .contains("Olá"));
    server.abort();
}
