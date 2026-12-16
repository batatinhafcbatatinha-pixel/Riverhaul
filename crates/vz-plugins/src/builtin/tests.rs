//! Os plugins embutidos contra páginas de exemplo (sem rede). Os formatos
//! imitam as respostas reais dos sites; quando um site mudar, o teste
//! continua passando e quem avisa é o uso (ou o teste `live`, ignorado).

use super::SOURCES;
use crate::js::tests::{env_with, link, Fake};
use crate::js::JsPlugin;
use crate::{HostPlugin, PluginError};

fn plugin(file: &str, http: Fake) -> JsPlugin {
    let src = SOURCES.iter().find(|(f, _)| *f == file).unwrap().1;
    JsPlugin::load(file, src, env_with(http)).unwrap()
}

#[test]
fn all_builtins_load() {
    for (file, src) in SOURCES {
        JsPlugin::load(file, src, env_with(Fake::default()))
            .unwrap_or_else(|e| panic!("{file}: {e}"));
    }
}

#[test]
fn pixeldrain_file_and_list() {
    let http = Fake::default()
        .json(
            "https://pixeldrain.com/api/file/abc123/info",
            r#"{"success":true,"id":"abc123","name":"filme.mkv","size":1024,"hash_sha256":"AB12"}"#,
        )
        .json(
            "https://pixeldrain.com/api/list/L1",
            r#"{"success":true,"title":"Férias","files":[{"id":"f1","name":"a.jpg","size":5},{"id":"f2","name":"b.jpg","size":6}]}"#,
        )
        .with(
            "https://pixeldrain.com/api/file/gone/info",
            404,
            &[("content-type", "application/json")],
            r#"{"success":false,"value":"not_found","message":"The entity you requested could not be found"}"#,
        );
    let p = plugin("pixeldrain.js", http);
    assert!(p.accepts("https://pixeldrain.com/u/abc123"));
    let r = p
        .resolve_blocking(&link("https://pixeldrain.com/u/abc123"))
        .unwrap();
    assert_eq!(r.url, "https://pixeldrain.com/api/file/abc123?download");
    assert_eq!(r.name.as_deref(), Some("filme.mkv"));
    assert_eq!(r.hash.unwrap().hex, "ab12");
    assert_eq!(r.max_connections, Some(4));

    assert!(p.expands("https://pixeldrain.com/l/L1"));
    let items = p
        .expand_blocking(&link("https://pixeldrain.com/l/L1"))
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].url, "https://pixeldrain.com/u/f1");
    assert_eq!(items[1].package.as_deref(), Some("Férias"));

    let e = p
        .resolve_blocking(&link("https://pixeldrain.com/u/gone"))
        .unwrap_err();
    assert!(
        matches!(e, PluginError::Failed(ref m) if m.contains("indisponível")),
        "{e:?}"
    );
}

#[test]
fn dropbox_rewrites_to_direct_download() {
    let p = plugin("dropbox.js", Fake::default());
    let r = p
        .resolve_blocking(&link(
            "https://www.dropbox.com/scl/fi/xyz/Meu%20Arquivo.zip?rlkey=k&dl=0",
        ))
        .unwrap();
    assert_eq!(
        r.url,
        "https://www.dropbox.com/scl/fi/xyz/Meu%20Arquivo.zip?rlkey=k&dl=1"
    );
    assert_eq!(r.name.as_deref(), Some("Meu Arquivo.zip"));
    let r = p
        .resolve_blocking(&link("https://www.dropbox.com/s/abc/foto.jpg"))
        .unwrap();
    assert_eq!(r.url, "https://www.dropbox.com/s/abc/foto.jpg?dl=1");
    let r = p
        .resolve_blocking(&link("https://www.dropbox.com/scl/fo/abc/Pasta?rlkey=k"))
        .unwrap();
    assert_eq!(r.name.as_deref(), Some("Pasta.zip"));
    assert!(
        r.headers.is_empty(),
        "sem HTTP: nada de cookies ou user agent"
    );
}

#[test]
fn mediafire_button_scrambled_and_folder() {
    let page = r#"<html><div class="filename">relatorio.pdf</div>
        <a class="input popsok" aria-label="Download file" href="https://download1234.mediafire.com/abc/relatorio.pdf" id="downloadButton">Download (1MB)</a></html>"#;
    let scrambled = format!(
        r#"<a id="downloadButton" href="javascript:void(0)" data-scrambled-url="{}">Download</a>"#,
        "aHR0cHM6Ly9kb3dubG9hZDIubWVkaWFmaXJlLmNvbS94L3kuemlw" // https://download2.mediafire.com/x/y.zip
    );
    let api = "https://www.mediafire.com/api/1.5/folder";
    let http = Fake::default()
        .page("https://www.mediafire.com/file/k1/relatorio.pdf/file", 200, page)
        .page("https://www.mediafire.com/file/k2/y.zip/file", 200, &scrambled)
        .redirect(
            "https://www.mediafire.com/file/k3/x.zip/file",
            "https://www.mediafire.com/error.php?errno=320",
            "",
        )
        .json(
            &format!("{api}/get_info.php?folder_key=F1&response_format=json"),
            r#"{"response":{"result":"Success","folder_info":{"name":"Pasta X"}}}"#,
        )
        .json(
            &format!("{api}/get_content.php?folder_key=F1&content_type=files&chunk=1&response_format=json"),
            r#"{"response":{"result":"Success","folder_content":{"more_chunks":"yes","files":[{"quickkey":"q1","filename":"1.zip","size":"10","links":{"normal_download":"https://www.mediafire.com/file/q1/1.zip/file"}}]}}}"#,
        )
        .json(
            &format!("{api}/get_content.php?folder_key=F1&content_type=files&chunk=2&response_format=json"),
            r#"{"response":{"result":"Success","folder_content":{"more_chunks":"no","files":[{"quickkey":"q2","filename":"2.zip","size":"20"}]}}}"#,
        );
    let p = plugin("mediafire.js", http);
    let r = p
        .resolve_blocking(&link(
            "https://www.mediafire.com/file/k1/relatorio.pdf/file",
        ))
        .unwrap();
    assert_eq!(
        r.url,
        "https://download1234.mediafire.com/abc/relatorio.pdf"
    );
    assert_eq!(r.name.as_deref(), Some("relatorio.pdf"));
    assert_eq!(r.max_connections, Some(1));
    let r = p
        .resolve_blocking(&link("https://www.mediafire.com/file/k2/y.zip/file"))
        .unwrap();
    assert_eq!(r.url, "https://download2.mediafire.com/x/y.zip");
    let e = p
        .resolve_blocking(&link("https://www.mediafire.com/file/k3/x.zip/file"))
        .unwrap_err();
    assert!(e.to_string().contains("indisponível"), "{e}");

    let items = p
        .expand_blocking(&link("https://www.mediafire.com/folder/F1/Pasta"))
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].url, "https://www.mediafire.com/file/q2");
    assert_eq!(items[1].size, Some(20));
    assert_eq!(items[0].package.as_deref(), Some("Pasta X"));
}

#[test]
fn google_drive_direct_warning_and_private() {
    let direct =
        |id: &str| format!("https://drive.usercontent.google.com/download?id={id}&export=download");
    let warning = r#"<html><span class="uc-name-size"><a href="/open?id=BIG">grande.iso</a> (4G)</span>
        <form id="download-form" action="https://drive.usercontent.google.com/download" method="get">
        <input type="hidden" name="id" value="BIGFILE0001"><input type="hidden" name="export" value="download">
        <input type="hidden" name="confirm" value="t"><input type="hidden" name="uuid" value="u-1"></form></html>"#;
    let http = Fake::default()
        .with(
            &direct("SMALLFILE01"),
            206,
            &[
                ("content-type", "application/zip"),
                (
                    "content-disposition",
                    "attachment; filename*=UTF-8''pequeno%20arq.zip",
                ),
            ],
            "P",
        )
        .page(&direct("BIGFILE0001"), 200, warning)
        .with(
            &direct("PRIVATE0001"),
            403,
            &[("content-type", "text/html")],
            "denied",
        );
    let p = plugin("googledrive.js", http);
    let r = p
        .resolve_blocking(&link(
            "https://drive.google.com/file/d/SMALLFILE01/view?usp=sharing",
        ))
        .unwrap();
    assert_eq!(r.url, direct("SMALLFILE01"));
    assert_eq!(r.name.as_deref(), Some("pequeno arq.zip"));
    let r = p
        .resolve_blocking(&link(
            "https://drive.google.com/uc?export=download&id=BIGFILE0001",
        ))
        .unwrap();
    assert_eq!(
        r.url,
        "https://drive.usercontent.google.com/download?id=BIGFILE0001&export=download&confirm=t&uuid=u-1"
    );
    assert_eq!(r.name.as_deref(), Some("grande.iso"));
    let e = p
        .resolve_blocking(&link("https://drive.google.com/open?id=PRIVATE0001"))
        .unwrap_err();
    assert!(e.to_string().contains("privado"), "{e}");
}

#[test]
fn wetransfer_short_link_and_api() {
    let full = "https://wetransfer.com/downloads/aa11/bb22/cc33";
    let http = Fake::default()
        .redirect(
            "https://we.tl/t-XYZ",
            full,
            r#"<html><head><meta name="csrf-token" content="tok"></head></html>"#,
        )
        .json(
            "https://wetransfer.com/api/v4/transfers/aa11/download",
            r#"{"direct_link":"https://download.wetransfer.com/eu2/aa11/arquivos.zip?token=x"}"#,
        );
    let seen = http.seen.clone();
    let p = plugin("wetransfer.js", http);
    let r = p.resolve_blocking(&link("https://we.tl/t-XYZ")).unwrap();
    assert_eq!(
        r.url,
        "https://download.wetransfer.com/eu2/aa11/arquivos.zip?token=x"
    );
    let seen = seen.lock().unwrap();
    let post = &seen[1];
    assert_eq!(post.method, "POST");
    let body: serde_json::Value = serde_json::from_slice(post.body.as_ref().unwrap()).unwrap();
    assert_eq!(body["security_hash"], "cc33");
    assert_eq!(body["recipient_id"], "bb22");
    assert!(post
        .headers
        .contains(&("x-csrf-token".into(), "tok".into())));
}

/// Contra os sites de verdade. `VAZAO_LIVE_<PLUGIN>=<url pública>` e
/// `cargo test -p vz-plugins live -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "usa a internet e links públicos informados por variável de ambiente"]
async fn live() {
    use crate::http::Web;
    use crate::js::Env;
    use crate::storage::Storage;
    use std::sync::Arc;
    let env = Arc::new(Env::new(
        Arc::new(Web::new(tokio::runtime::Handle::current())),
        Arc::new(Storage::in_memory()),
    ));
    for (file, src) in SOURCES {
        let id = file.trim_end_matches(".js").to_ascii_uppercase();
        let Ok(url) = std::env::var(format!("VAZAO_LIVE_{id}")) else {
            continue;
        };
        let p = JsPlugin::load(file, src, env.clone()).unwrap();
        let l = link(&url);
        if p.expands(&url) {
            println!("{file}: {:#?}", p.expand(&l).await);
        } else {
            println!("{file}: {:#?}", p.resolve(&l).await);
        }
    }
}
