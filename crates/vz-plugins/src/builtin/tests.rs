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
fn github_repository_lists_the_latest_release() {
    const API: &str = "https://api.github.com/repos/u/app/releases";
    let release = r#"{"tag_name":"v2.0","assets":[
        {"name":"app.zip","size":10,"digest":"sha256:DIGEST",
         "browser_download_url":"https://github.com/u/app/releases/download/v2.0/app.zip"},
        {"name":"app.deb","size":20,"digest":null,
         "browser_download_url":"https://github.com/u/app/releases/download/v2.0/app.deb"}]}"#
        .replace("DIGEST", &"a".repeat(64));
    let p = plugin(
        "github.js",
        Fake::default()
            .json(&format!("{API}/latest"), &release)
            .json(
                &format!("{API}/tags/v1.0"),
                r#"{"tag_name":"v1.0","assets":[]}"#,
            )
            .page(
                "https://api.github.com/repos/u/beta/releases/latest",
                404,
                "",
            )
            .json(
                "https://api.github.com/repos/u/beta/releases?per_page=1",
                &format!("[{release}]"),
            ),
    );
    for url in [
        "https://github.com/u/app",
        "https://github.com/u/app/releases/latest",
        "https://github.com/u/beta",
    ] {
        assert!(p.expands(url), "{url}");
        let items = p.expand_blocking(&link(url)).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name.as_deref(), Some("app.zip"));
        assert_eq!(items[0].hash.as_ref().unwrap().hex, "a".repeat(64));
        assert!(items[1].hash.is_none());
    }
    // Um release específico, e páginas que não são de um repositório.
    let tag = p.expand_blocking(&link("https://github.com/u/app/releases/tag/v1.0"));
    assert!(tag.unwrap_err().to_string().contains("v1.0"));
    assert!(p
        .expand_blocking(&link("https://github.com/topics/rust"))
        .is_err());
    // Arquivo já escolhido: baixa direto.
    assert!(!p.accepts("https://github.com/u/app/releases/download/v2.0/app.zip"));
    assert!(!p.accepts("https://github.com/u/app/blob/main/README.md"));
}

#[test]
fn reddit_gallery_photo_and_video() {
    let embed = |id: &str| format!("https://embed.reddit.com/r/reddit/comments/{id}/?embed=true");
    let img = |id: &str| {
        format!(r#"<img src="https://preview.redd.it/um-titulo-v0-{id}.png?width=512&amp;s=x">"#)
    };
    let p = plugin(
        "reddit.js",
        Fake::default()
            .page(
                &embed("gal1"),
                200,
                &format!(
                    r#"<a id="embed-title">Minha galeria</a>{}{}{}"#,
                    img("aaa1"),
                    img("aaa1"),
                    img("bbb2")
                ),
            )
            .page(
                &embed("vid1"),
                200,
                r#"<a id="embed-title">Um vídeo</a><x data="https://v.redd.it/zzz">"#,
            )
            .page(&embed("txt1"), 200, r#"<a id="embed-title">Só texto</a>"#)
            .page(&embed("ruim"), 200, "<html></html>"),
    );
    let items = p
        .expand_blocking(&link("https://www.reddit.com/gallery/gal1"))
        .unwrap();
    let got: Vec<_> = items
        .iter()
        .map(|i| (i.url.as_str(), i.name.as_deref().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("https://i.redd.it/aaa1.png", "1 aaa1.png"),
            ("https://i.redd.it/bbb2.png", "2 bbb2.png"),
        ]
    );
    assert_eq!(items[0].package.as_deref(), Some("Minha galeria"));

    // O vídeo sai com um endereço que o plugin não pega de novo.
    let video = p
        .expand_blocking(&link(
            "https://old.reddit.com/r/x/comments/vid1/titulo/?a=b",
        ))
        .unwrap();
    assert_eq!(video[0].url, "https://www.reddit.com/comments/vid1#video");
    assert!(!p.accepts(&video[0].url));
    let error = |url: &str| p.expand_blocking(&link(url)).unwrap_err().to_string();
    assert!(error("https://redd.it/txt1").contains("não achei foto"));
    // Página sem o post: a culpa não é do link.
    assert!(error("https://redd.it/ruim").contains("tente de novo"));
}

#[test]
fn tumblr_post_photos_and_video() {
    let api = |id: u32| format!("https://blog.tumblr.com/api/read/json?id={id}");
    let body = |post: &str| format!("var tumblr_api_read = {{\"posts\":[{post}]}};\n");
    let p = plugin(
        "tumblr.js",
        Fake::default()
            .page(
                &api(1),
                200,
                &body(
                    r#"{"type":"regular","regular-body":"<img src='https://fora.com/x.png'><img src=\"https://64.media.tumblr.com/a/s640x960/m.png\" srcset=\"https://64.media.tumblr.com/a/s1280x1920/g.png 1080w, https://64.media.tumblr.com/a/s100x200/p.png 100w\"/><video poster=\"https://64.media.tumblr.com/capa.jpg\"><source src=\"https://va.media.tumblr.com/tumblr_v.mp4\" type=\"video/mp4\"></source></video>"}"#,
                ),
            )
            .page(
                &api(2),
                200,
                &body(r#"{"type":"photo","photo-url-1280":"https://64.media.tumblr.com/u.jpg","photos":[]}"#),
            )
            .page(&api(3), 200, &body(r#"{"type":"regular","regular-body":"<p>oi</p>"}"#))
            .page(&api(4), 404, ""),
    );
    // Os três formatos de endereço; do srcset sai a maior foto.
    for url in [
        "https://blog.tumblr.com/post/1/titulo",
        "https://www.tumblr.com/blog/1/titulo?source=share",
        "https://www.tumblr.com/blog/view/blog/1",
    ] {
        assert!(p.expands(url), "{url}");
        let items = p.expand_blocking(&link(url)).unwrap();
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.url.as_str(), i.name.as_deref().unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                ("https://64.media.tumblr.com/a/s1280x1920/g.png", "1 g.png"),
                ("https://va.media.tumblr.com/tumblr_v.mp4", "2 tumblr_v.mp4"),
            ]
        );
    }
    let one = p
        .expand_blocking(&link("https://blog.tumblr.com/post/2"))
        .unwrap();
    assert_eq!(one[0].name.as_deref(), Some("u.jpg"));
    assert!(p
        .expand_blocking(&link("https://blog.tumblr.com/post/3"))
        .is_err());
    assert!(p
        .expand_blocking(&link("https://blog.tumblr.com/post/4"))
        .is_err());
    // A foto em si baixa direto.
    assert!(!p.accepts("https://64.media.tumblr.com/a/s1280x1920/g.png"));
}

#[test]
fn pinterest_photo_video_and_pages() {
    let api = |id: u32| {
        let data =
            format!(r#"{{"options":{{"field_set_key":"unauth_react_main_pin","id":"{id}"}}}}"#);
        let data: String = data
            .chars()
            .map(|c| match c {
                '{' => "%7B".into(),
                '}' => "%7D".into(),
                '"' => "%22".into(),
                ':' => "%3A".into(),
                ',' => "%2C".into(),
                c => c.to_string(),
            })
            .collect();
        format!("https://www.pinterest.com/resource/PinResource/get/?data={data}")
    };
    let body = |pin: &str| format!(r#"{{"resource_response":{{"data":{pin}}}}}"#);
    let img = |n: &str| {
        format!(
            r#"{{"736x":{{"url":"https://i.pinimg.com/736x/{n}"}},"orig":{{"url":"https://i.pinimg.com/originals/{n}"}}}}"#
        )
    };
    let photo = body(&format!(
        r#"{{"title":"Uma foto","videos":null,"images":{}}}"#,
        img("a.jpg")
    ));
    let video = body(&format!(
        r#"{{"title":"","images":{},"videos":{{"video_list":{{
            "V_HLSV4":{{"url":"https://v1.pinimg.com/v.m3u8","height":1920}},
            "V_480P":{{"url":"https://v1.pinimg.com/480.mp4","height":480}},
            "V_720P":{{"url":"https://v1.pinimg.com/720.mp4","height":1280}}}}}}}}"#,
        img("capa.jpg")
    ));
    let hls = body(
        r#"{"title":"Em partes","videos":{"video_list":{"V_HLSV4":{"url":"https://v1.pinimg.com/v.m3u8"}}}}"#,
    );
    let pages = body(&format!(
        r#"{{"title":"Passo a passo","images":{},"story_pin_data":{{"pages":[
            {{"blocks":[{{"image":{{"images":{}}}}},{{"text":"oi"}}]}},
            {{"blocks":[{{"image":{{"images":{}}}}}]}}]}}}}"#,
        img("capa.jpg"),
        img("p1.jpg"),
        img("p2.jpg")
    ));
    let p = plugin(
        "pinterest.js",
        Fake::default()
            .json(&api(1), &photo)
            .json(&api(2), &video)
            .json(&api(3), &hls)
            .json(&api(4), &pages)
            .page(&api(5), 404, "")
            .redirect(
                "https://pin.it/abc",
                "https://www.pinterest.com/pin/1/sent/?x=1",
                "",
            ),
    );
    let urls = |url: &str| -> Vec<String> {
        assert!(p.expands(url), "{url}");
        let items = p.expand_blocking(&link(url)).unwrap();
        items.into_iter().map(|i| i.url).collect()
    };
    for url in [
        "https://www.pinterest.com/pin/1/",
        "https://br.pinterest.com/pin/uma-foto--1/?x=1",
        "https://pin.it/abc",
    ] {
        assert_eq!(urls(url), ["https://i.pinimg.com/originals/a.jpg"]);
    }
    assert_eq!(
        urls("https://www.pinterest.com/pin/2/"),
        ["https://v1.pinimg.com/720.mp4"]
    );
    let split = urls("https://www.pinterest.com/pin/3/");
    assert_eq!(split, ["https://www.pinterest.com/pin/3/#video"]);
    assert!(!p.accepts(&split[0]));
    assert_eq!(
        urls("https://www.pinterest.com/pin/4/"),
        [
            "https://i.pinimg.com/originals/p1.jpg",
            "https://i.pinimg.com/originals/p2.jpg"
        ]
    );
    assert!(p
        .expand_blocking(&link("https://www.pinterest.com/pin/5/"))
        .is_err());
}

#[test]
fn vikingfile_resolves_turnstile_with_service_or_waits_manual() {
    use crate::captcha::{CaptchaSolve, Challenge};
    use std::sync::{Arc, Mutex};
    struct FixedCaptcha {
        token: String,
        seen: Arc<Mutex<Vec<Challenge>>>,
    }
    impl CaptchaSolve for FixedCaptcha {
        fn solve(&self, challenge: &Challenge) -> Result<String, String> {
            self.seen.lock().unwrap().push(challenge.clone());
            Ok(self.token.clone())
        }
    }
    const URL: &str = "https://vikingfile.com/f/63iKJ151as";
    let page = r#"<script>turnstile.render('#captcha', { sitekey: '0x4AAAAAAAgbsMNBuk2d3Qp6' });</script>
        <a id="download-link" class="button hidden">Generating download link</a>"#;
    let http = Fake::default()
        .json(
            "https://vikingfile.com/api/check-file",
            r#"[{"exist":true,"name":"f-1.mp4"}]"#,
        )
        .page(URL, 200, page)
        .post(
            URL,
            200,
            &[("content-type", "application/json")],
            r#"{"link":"https://vik1ngf1le.online/d/abc/f-1.mp4"}"#,
        );
    let seen_requests = http.seen.clone();
    let mut env = env_with(http);
    let seen = Arc::new(Mutex::new(Vec::new()));
    Arc::get_mut(&mut env).unwrap().captcha = Some(Arc::new(FixedCaptcha {
        token: "token-123".into(),
        seen: seen.clone(),
    }));
    let src = SOURCES
        .iter()
        .find(|(f, _)| *f == "vikingfile.js")
        .unwrap()
        .1;
    let p = JsPlugin::load("vikingfile.js", src, env).unwrap();
    let r = p.resolve_blocking(&link(URL)).unwrap();
    assert_eq!(r.url, "https://vik1ngf1le.online/d/abc/f-1.mp4");
    assert_eq!(r.name.as_deref(), Some("f-1.mp4"));
    let challenge = seen.lock().unwrap().remove(0);
    match &challenge {
        Challenge::Turnstile {
            site_key, page_url, ..
        } => {
            assert_eq!(site_key, "0x4AAAAAAAgbsMNBuk2d3Qp6");
            assert_eq!(page_url, URL);
        }
        other => panic!("{other:?}"),
    }
    let reqs = seen_requests.lock().unwrap();
    let post = reqs.last().unwrap();
    assert_eq!(post.method, "POST");
    assert_eq!(
        post.body.as_deref(),
        Some(&b"cf-turnstile-response=token-123"[..])
    );

    // Sem serviço configurado, o link espera a janela manual.
    let http = Fake::default()
        .json(
            "https://vikingfile.com/api/check-file",
            r#"[{"exist":true,"name":"f-1.mp4"}]"#,
        )
        .page(URL, 200, page);
    let p = plugin("vikingfile.js", http);
    assert_eq!(
        p.resolve_blocking(&link(URL)).unwrap_err(),
        PluginError::Captcha
    );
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
fn pixeldrain_prefers_bypass_mirror() {
    let http = Fake::default()
        .json(
            "https://pixeldrain.com/api/file/abc123/info",
            r#"{"success":true,"name":"filme.mkv","size":1024,"hash_sha256":"ab12"}"#,
        )
        .with(
            "https://cdn.pixeldrain.eu.cc/abc123",
            302,
            &[("location", "https://cdn34.pixeldrain.eu.cc/api/file/abc123")],
            "",
        )
        .json(
            "https://cdn.pixeldrain.eu.cc/proxy-api/filesystem/D1",
            r#"{"path":[{"name":"Pasta","type":"dir"}],"base_index":0,"children":[
              {"type":"file","name":"a b.zip","file_size":10},
              {"type":"file","name":".search_index.gz"},{"type":"dir","name":"sub"}]}"#,
        );
    let p = plugin("pixeldrain.js", http);
    let r = p
        .resolve_blocking(&link("https://pixeldrain.com/u/abc123"))
        .unwrap();
    assert_eq!(r.url, "https://cdn.pixeldrain.eu.cc/abc123");
    assert_eq!(r.max_connections, Some(1), "o espelho não aceita Range");
    assert_eq!(
        r.hash.unwrap().hex,
        "ab12",
        "o hash oficial confere o espelho"
    );

    assert!(p.expands("https://pixeldrain.com/d/D1"));
    let items = p
        .expand_blocking(&link("https://pixeldrain.com/d/D1"))
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].url, "https://pixeldrain.com/d/D1/a%20b.zip");
    assert_eq!(items[0].package.as_deref(), Some("Pasta"));
    assert!(p.accepts(&items[0].url) && !p.expands(&items[0].url));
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

/// Contra os sites de verdade. `RIVERHAUL_LIVE_<PLUGIN>=<url pública>` e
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
    let registry = crate::Registry::new(env);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(crate::http::USER_AGENT)
        .build()
        .unwrap();
    let mut checked = 0;
    for info in registry.list() {
        let id = info.id.to_ascii_uppercase();
        let Ok(url) = std::env::var(format!("RIVERHAUL_LIVE_{id}")) else {
            continue;
        };
        let p = registry.find(&url).expect("URL sem plugin");
        assert_eq!(info.id, p.manifest().id);
        let l = link(&url);
        if p.expands(&url) {
            let items = match p.expand(&l).await {
                Ok(items) => items,
                Err(e) => panic!("{id}: falha ao ler a lista: {e:?}"),
            };
            if std::env::var_os("RIVERHAUL_LIVE_DEBUG").is_some() {
                println!("{id}: {items:#?}");
            }
            assert!(!items.is_empty(), "{id}: lista inválida");
            for item in items {
                assert!(
                    item.url.starts_with("http://") || item.url.starts_with("https://"),
                    "{id}: item inválido: {}",
                    item.url
                );
            }
        } else {
            let resolved = match p.resolve(&l).await {
                Ok(r) => r,
                Err(e) => panic!("{id}: falha ao resolver: {e:?}"),
            };
            if std::env::var_os("RIVERHAUL_LIVE_DEBUG").is_some() {
                println!("{id}: {resolved:#?}");
            }
            assert!(
                resolved.url.starts_with("http://") || resolved.url.starts_with("https://"),
                "{id}: URL resolvida inválida: {}",
                resolved.url
            );
            let mut req = client.get(resolved.url).header("Range", "bytes=0-1023");
            for (k, v) in resolved.headers {
                req = req.header(k, v);
            }
            let Ok(mut response) = req.send().await else {
                panic!("{id}: falha na transferência")
            };
            assert!(
                response.status().is_success(),
                "{id}: HTTP {}",
                response.status()
            );
            assert!(
                response
                    .chunk()
                    .await
                    .is_ok_and(|c| c.is_some_and(|s| !s.is_empty())),
                "{id}: sem dados"
            );
        }
        checked += 1;
        println!("{id}: OK");
    }
    assert!(
        checked > 0,
        "Configure pelo menos uma URL pública em RIVERHAUL_LIVE_<ID>"
    );
}

#[test]
fn mega_files_and_folders() {
    // Vetores gerados com OpenSSL, chaves e IV zerados.
    let reply = r#"[{"g":"https://cdn.test/data","at":"Ie13lY-2IRIiEOxwAhV5ZzoJIM2EwH2M5CHUiD2u6lI","f":[
        {"h":"root0000","t":1,"k":"u:ZulL1O-KLDuITPpZyjQrLg","a":"luCB1gghcqPHY5KM4HsW5qQGYYdapiGbmtT5fgEFhGI"},
        {"h":"sub00000","p":"root0000","t":1,"k":"u:ZulL1O-KLDuITPpZyjQrLg","a":"Gasw1v5YWgGcuWaxxWbCC--EXQxs50CySqAfir1r9Yg"},
        {"h":"file0000","p":"sub00000","t":0,"s":42,"k":"u:ZulL1O-KLDuITPpZyjQrLmbpS9Tviiw7iEz6Wco0Ky4","a":"Ie13lY-2IRIiEOxwAhV5ZzoJIM2EwH2M5CHUiD2u6lI"}
    ]}]"#;
    let http = Fake::default()
        .json("https://g.api.mega.co.nz/cs?id=0", reply)
        .json("https://g.api.mega.co.nz/cs?id=0&n=share000", reply);
    let src = SOURCES.iter().find(|(f, _)| *f == "mega.js").unwrap().1;
    let src = src.replace("Math.random()", "0");
    let p = JsPlugin::load("mega.js", &src, env_with(http)).unwrap();
    let key = "A".repeat(43);
    let folder = format!("https://mega.nz/folder/share000#{}", &key[..22]);
    let old = format!("https://mega.co.nz/#F!share000!{}", &key[..22]);
    let file = format!("{folder}/file/file0000");
    for url in [
        format!("https://mega.io/file/file0000#{key}"),
        format!("https://mega.nz/#!file0000!{key}"),
        file.clone(),
        format!("{old}?file0000"),
    ] {
        assert!(p.accepts(&url) && !p.expands(&url));
        let r = p.resolve_blocking(&link(&url)).unwrap();
        assert_eq!(r.name.as_deref(), Some("ação.zip"));
        assert_eq!(r.decrypt.unwrap().mega_mac, Some([0; 8]));
    }
    for (url, package) in [
        (folder.clone(), "Raiz/Sub"),
        (old.clone(), "Raiz/Sub"),
        (format!("{folder}/folder/sub00000"), "Sub"),
        (format!("{old}!sub00000"), "Sub"),
    ] {
        assert!(p.expands(&url));
        let items = p.expand_blocking(&link(&url)).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].url, file);
        assert_eq!(items[0].package.as_deref(), Some(package));
    }
}

#[test]
fn pixeldrain_account_reads_plan_and_transfer() {
    let vault = |dir: &std::path::Path| {
        let mut v = vz_vault::Vault::open(dir, Some("teste")).unwrap();
        v.data.accounts.push(vz_vault::Account {
            domain: "pixeldrain.com".into(),
            cookie: "pd_auth_key=abc".into(),
            premium: false,
            expires: 0,
            checked_at: 0,
            valid: None,
            traffic_left: None,
            note: None,
        });
        v
    };
    let src = SOURCES
        .iter()
        .find(|(f, _)| *f == "pixeldrain.js")
        .unwrap()
        .1;
    let dir = tempfile::tempdir().unwrap();

    let http = Fake::default().json(
        "https://pixeldrain.com/api/user",
        r#"{"username":"x","subscription":{"id":"prepaid","name":"Prepaid","type":"prepaid","monthly_transfer_cap":0},
            "monthly_transfer_used":1000,"balance_micro_eur":4250000}"#,
    );
    let env = env_with(http);
    *env.vault.lock().unwrap() = Some(vault(dir.path()));
    let p = JsPlugin::load("pixeldrain.js", src, env).unwrap().builtin();
    let s = p.account_blocking("pixeldrain.com").unwrap().unwrap();
    assert!(s.valid);
    assert_eq!(s.premium, Some(true));
    assert_eq!(s.traffic_left, None);
    assert_eq!(s.message.as_deref(), Some("plano Prepaid, saldo € 4,25"));

    let http = Fake::default().json(
        "https://pixeldrain.com/api/user",
        r#"{"subscription":{"id":"","name":"Free","type":"","monthly_transfer_cap":6000},"monthly_transfer_used":1000}"#,
    );
    let env = env_with(http);
    *env.vault.lock().unwrap() = Some(vault(dir.path()));
    let p = JsPlugin::load("pixeldrain.js", src, env).unwrap().builtin();
    let s = p.account_blocking("pixeldrain.com").unwrap().unwrap();
    assert_eq!((s.premium, s.traffic_left), (Some(false), Some(5000)));

    let http = Fake::default().with(
        "https://pixeldrain.com/api/user",
        401,
        &[("content-type", "application/json")],
        r#"{"success":false,"value":"authentication_required"}"#,
    );
    let env = env_with(http);
    *env.vault.lock().unwrap() = Some(vault(dir.path()));
    let p = JsPlugin::load("pixeldrain.js", src, env).unwrap().builtin();
    assert!(!p.account_blocking("pixeldrain.com").unwrap().unwrap().valid);
}

#[test]
fn datanodes_sends_page_sitekey_to_captcha_services() {
    use crate::captcha::{CaptchaSolve, Challenge};
    use std::sync::{Arc, Mutex};
    struct Seen(Arc<Mutex<Vec<Challenge>>>);
    impl CaptchaSolve for Seen {
        fn solve(&self, challenge: &Challenge) -> Result<String, String> {
            self.0.lock().unwrap().push(challenge.clone());
            Ok("tok".into())
        }
    }
    const URL: &str = "https://datanodes.to/abcd1234efgh/video.mkv";
    let http = Fake::default()
        .page(
            URL,
            200,
            r#"<div class="cf-turnstile" data-sitekey="0x4AAAAAAAdnKey_1"></div>"#,
        )
        .post(
            "https://datanodes.to/download",
            200,
            &[("content-type", "application/json")],
            r#"{"error":"Please complete the robot check"}"#,
        );
    let mut env = env_with(http);
    let seen = Arc::new(Mutex::new(Vec::new()));
    Arc::get_mut(&mut env).unwrap().captcha = Some(Arc::new(Seen(seen.clone())));
    let src = SOURCES
        .iter()
        .find(|(f, _)| *f == "datanodes.js")
        .unwrap()
        .1;
    let p = JsPlugin::load("datanodes.js", src, env).unwrap();
    // O Fake recusa de novo depois do token: o erro vem do site.
    let e = p.resolve_blocking(&link(URL)).unwrap_err();
    assert!(e.to_string().contains("robot check"), "{e}");
    let challenge = seen.lock().unwrap().remove(0);
    match &challenge {
        Challenge::Turnstile {
            site_key, page_url, ..
        } => {
            assert_eq!(site_key, "0x4AAAAAAAdnKey_1");
            assert_eq!(page_url, URL);
        }
        other => panic!("{other:?}"),
    }
}

/// Página do Instagram com os dados dentro, como o site manda.
fn instagram_page(data: &str) -> String {
    format!(
        r#"<script>"csrf_token":"c" "LSD",[],{{"token":"l"}} "dtsg":{{"token":"d"}} "profile_id":"77"</script>
           <script type="application/json" data-sjs>{{"require":[{{"result":{{"data":{data}}}}}]}}</script>"#
    )
}

const IG_PHOTO: &str = r#"{"code":"AAA","media_type":1,"taken_at":1796675472,
    "image_versions2":{"candidates":[{"url":"https://cdn.ig/a.jpg?oe=1"},{"url":"https://cdn.ig/a-menor.jpg"}]}}"#;
const IG_ALBUM: &str = r#"{"code":"BBB","media_type":8,"taken_at":1796675472,
    "image_versions2":{"candidates":[{"url":"https://cdn.ig/capa.jpg"}]},
    "carousel_media":[
      {"media_type":1,"image_versions2":{"candidates":[
        {"url":"https://cdn.ig/b1-menor.jpg","width":320,"height":320},
        {"url":"https://cdn.ig/b1.jpg","width":1080,"height":1080}]}},
      {"media_type":2,"image_versions2":{"candidates":[{"url":"https://cdn.ig/b2.jpg"}]},
       "video_versions":[{"type":101,"url":"https://cdn.ig/b2.mp4?x=1"}]}]}"#;

fn instagram_reel(title: &str) -> String {
    format!(
        r#"{{"edges":[{{"node":{{"id":"highlight:5","title":"{title}","items":[{}]}}}}],
            "page_info":{{"has_next_page":false}}}}"#,
        IG_PHOTO.replace("AAA", "SSS").replace("a.jpg", "s.jpg")
    )
}

/// `(pacote, nome, url)` de cada item.
fn instagram_items(p: &JsPlugin, url: &str) -> Vec<(String, String, String)> {
    assert!(p.expands(url), "{url}");
    let items = p.expand_blocking(&link(url)).unwrap();
    items
        .into_iter()
        .map(|i| (i.package.unwrap(), i.name.unwrap(), i.url))
        .collect()
}

fn owned(list: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
    list.iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect()
}

#[test]
fn instagram_public_profile_without_account() {
    const SITE: &str = "https://www.instagram.com";
    let profile = |private: bool, more: bool| {
        instagram_page(&format!(
            r#"{{"xig_user_by_username":{{"is_private":{private},
                "polaris_ordered_timeline_connection":{{
                  "edges":[{{"node":{{"code":"AAA"}}}},{{"node":{{"code":"BBB"}}}}],
                  "page_info":{{"has_next_page":{more},"end_cursor":"x"}}}},
                "lox_highlights_connection":{{"edges":[{{"node":{{"id":"5","title":"Viagem"}}}}],
                  "page_info":{{"has_next_page":false}}}}}}}}"#
        ))
    };
    let empty = r#"{"xdt_api__v1__feed__reels_media__connection":{"edges":[]}}"#;
    let post = |media: &str| {
        instagram_page(&format!(
            r#"{{"xig_polaris_media":{{"if_not_gated_logged_out":{media}}}}}"#
        ))
    };
    let reel = instagram_page(&format!(
        r#"{{"xdt_api__v1__feed__reels_media__connection":{}}}"#,
        instagram_reel("Viagem")
    ));
    let p = plugin(
        "instagram.js",
        Fake::default()
            .page(&format!("{SITE}/ana.b/"), 200, &profile(false, true))
            .page(
                &format!("{SITE}/vazio/"),
                200,
                &profile(false, true).replace(r#""id":"5""#, r#""id":"6""#),
            )
            .page(
                &format!("{SITE}/stories/highlights/6/"),
                200,
                &instagram_page(empty),
            )
            .page(&format!("{SITE}/fechado/"), 200, &profile(true, false))
            .page(&format!("{SITE}/ninguem/"), 200, "<title>Instagram</title>")
            .redirect(
                &format!("{SITE}/barrado/"),
                &format!("{SITE}/accounts/login/?next=x"),
                "",
            )
            .page(&format!("{SITE}/p/AAA/"), 200, &post(IG_PHOTO))
            .page(&format!("{SITE}/p/BBB/"), 200, &post(IG_ALBUM))
            .page(&format!("{SITE}/stories/highlights/5/"), 200, &reel),
    );

    let section = |rest: &str| format!("{SITE}/ana.b/#riverhaul={rest}");
    assert_eq!(
        instagram_items(&p, "https://instagram.com/Ana.B?igsh=abc"),
        owned(&[
            (
                "ana.b - Feed",
                "2026-12-07 AAA.jpg",
                "https://cdn.ig/a.jpg?oe=1"
            ),
            (
                "ana.b - Feed",
                "2026-12-07 BBB 1.jpg",
                "https://cdn.ig/b1.jpg"
            ),
            (
                "ana.b - Feed",
                "2026-12-07 BBB 2.mp4",
                "https://cdn.ig/b2.mp4?x=1"
            ),
            ("ana.b - Feed", "Feed", &section("feed&pular=2")),
            ("ana.b - Destaques", "Destaques", &section("destaques")),
            ("ana.b - Stories", "Stories", &section("stories")),
            (
                "ana.b - Fotos marcadas",
                "Fotos marcadas",
                &section("marcadas")
            ),
        ])
    );
    assert_eq!(
        instagram_items(&p, &section("destaques")),
        owned(&[(
            "ana.b - Viagem",
            "2026-12-07 SSS.jpg",
            "https://cdn.ig/s.jpg?oe=1"
        )])
    );

    let error = |url: &str| p.expand_blocking(&link(url)).unwrap_err().to_string();
    for rest in ["feed&pular=2", "stories", "marcadas"] {
        assert!(error(&section(rest)).contains("salve a conta"), "{rest}");
    }
    let empty = error(&format!("{SITE}/vazio/#riverhaul=destaques"));
    assert!(empty.contains("salve a conta"), "{empty}");
    assert!(error(&format!("{SITE}/fechado/")).contains("privado"));
    assert!(error(&format!("{SITE}/ninguem/")).contains("não encontrado"));
    assert!(error(&format!("{SITE}/barrado/")).contains("pediu login"));
    assert!(error(&format!("{SITE}/explore/")).contains("não é de um perfil"));
    // Posts e reels continuam com o yt-dlp.
    assert!(!p.accepts(&format!("{SITE}/reel/AAA/")));
    assert!(!p.accepts(&format!("{SITE}/p/AAA/")));
}

#[test]
fn instagram_profile_with_account_reads_every_section() {
    const SITE: &str = "https://www.instagram.com";
    let dir = tempfile::tempdir().unwrap();
    let mut vault = vz_vault::Vault::open(dir.path(), Some("teste")).unwrap();
    vault.data.accounts.push(vz_vault::Account {
        domain: "instagram.com".into(),
        cookie: "sessionid=1".into(),
        premium: false,
        expires: 0,
        checked_at: 0,
        valid: None,
        traffic_left: None,
        note: None,
    });
    let album_stub = r#"{"code":"BBB","media_type":8,"product_type":"carousel_container"}"#;
    let tagged = IG_PHOTO
        .replace("AAA", "TTT")
        .replace("a.jpg", "t.jpg")
        .replacen('{', r#"{"user":{"username":"bia"},"#, 1);
    let lists = format!(
        r#"{{"data":{{
            "xdt_api__v1__feed__user_timeline_graphql_connection":{{
                "edges":[{{"node":{IG_PHOTO}}},{{"node":{album_stub}}}],
                "page_info":{{"has_next_page":true,"end_cursor":"c=1"}}}},
            "xdt_api__v1__usertags__user_id__feed_connection":{{
                "edges":[{{"node":{tagged}}}],"page_info":{{"has_next_page":false}}}},
            "xdt_api__v1__feed__reels_media__connection":{}}}}}"#,
        instagram_reel("Viagem")
    );
    let singles = format!(
        r#"for (;;);{{"data":{{
            "highlights":{{"edges":[{{"node":{{"id":"highlight:5","title":"Viagem"}}}}],
                "page_info":{{"has_next_page":false}}}},
            "xdt_api__v1__media__shortcode__web_info":{{"items":[{IG_ALBUM}]}}}}}}"#
    );
    let http = Fake::default()
        .page(&format!("{SITE}/ana/"), 200, &instagram_page("{}"))
        .page(
            &format!("{SITE}/velha/"),
            200,
            &(instagram_page("{}") + r#""queryName":"PolarisLoggedOutDesktop""#),
        )
        .post(&format!("{SITE}/graphql/query"), 200, &[], &lists)
        .post(&format!("{SITE}/api/graphql"), 200, &[], &singles);
    let seen = http.seen.clone();
    let env = env_with(http);
    *env.vault.lock().unwrap() = Some(vault);
    let src = SOURCES
        .iter()
        .find(|(f, _)| *f == "instagram.js")
        .unwrap()
        .1;
    let p = JsPlugin::load("instagram.js", src, env).unwrap().builtin();

    let more = format!("{SITE}/ana/#riverhaul=feed&depois=c%3D1");
    let feed = [
        (
            "ana - Feed",
            "2026-12-07 AAA.jpg",
            "https://cdn.ig/a.jpg?oe=1",
        ),
        (
            "ana - Feed",
            "2026-12-07 BBB 1.jpg",
            "https://cdn.ig/b1.jpg",
        ),
        (
            "ana - Feed",
            "2026-12-07 BBB 2.mp4",
            "https://cdn.ig/b2.mp4?x=1",
        ),
    ];
    let mut all = feed.to_vec();
    all.extend([
        ("ana - Feed", "Feed", more.as_str()),
        (
            "ana - Stories",
            "2026-12-07 SSS.jpg",
            "https://cdn.ig/s.jpg?oe=1",
        ),
        (
            "ana - Viagem",
            "2026-12-07 SSS.jpg",
            "https://cdn.ig/s.jpg?oe=1",
        ),
        (
            "ana - Fotos marcadas",
            "2026-12-07 bia TTT.jpg",
            "https://cdn.ig/t.jpg?oe=1",
        ),
    ]);
    assert_eq!(instagram_items(&p, &format!("{SITE}/ana/")), owned(&all));
    // A continuação começa no cursor e para quando ele se repete.
    assert_eq!(instagram_items(&p, &more), owned(&feed));
    let sent = seen.lock().unwrap();
    let body =
        |r: &crate::http::Request| String::from_utf8(r.body.clone().unwrap_or_default()).unwrap();
    assert!(sent
        .iter()
        .any(|r| body(r).contains("%22after%22%3A%22c%3D1%22")));
    drop(sent);

    let expired = p.expand_blocking(&link(&format!("{SITE}/velha/")));
    assert!(expired.unwrap_err().to_string().contains("entre de novo"));
}

/// Quando o Instagram troca o id da consulta, o novo sai dos scripts do site.
#[test]
fn instagram_finds_a_renewed_query_id() {
    let src = SOURCES
        .iter()
        .find(|(f, _)| *f == "instagram.js")
        .unwrap()
        .1;
    let src = src.replace(
        "export async function expand(link, ctx) {",
        "export async function expand(link, ctx) {\n  return probe(ctx);\n}\nfunction probe(ctx) {\n\
         const s = { ctx, requests: 0, ms: 0, text: ctx.http.get(SITE + '/ana/').text };\n\
         const d = discover(s, QUERIES.feed);\n\
         return ['https://x/' + d.id + '/' + d.flags.join(',')];\n}\nasync function unused(link, ctx) {",
    );
    let js = "https://static.cdninstagram.com/rsrc.php/v4/a.js?_nc_x=1";
    let http = Fake::default()
        .page(
            "https://www.instagram.com/ana/",
            200,
            &format!(r#"<link rel="preload" href="{js}&amp;b=2" as="script">"#),
        )
        .page(
            &format!("{js}&b=2"),
            200,
            r#"__d("PolarisProfilePostsTabContentQuery_connection_instagramRelayOperation",[],(function(t,n,r,o,a,i){a.exports="123"}),null);
__d("PolarisProfilePostsTabContentQuery_connection.graphql",["PolarisProfilePostsTabContentQuery_connection_instagramRelayOperation","PolarisA.relayprovider","PolarisB.relayprovider","PolarisA.relayprovider"],(function(){}),null);"#,
        );
    let p = JsPlugin::load("instagram.js", &src, env_with(http)).unwrap();
    let items = p
        .expand_blocking(&link("https://www.instagram.com/ana/"))
        .unwrap();
    assert_eq!(items[0].url, "https://x/123/PolarisA,PolarisB");
}
