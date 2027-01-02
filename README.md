# Riverhaul

**English** | [Português (Brasil)](docs/README.pt-BR.md)

Download manager for Windows, written in **Rust** with a **Slint** interface. The app follows your Windows language: Portuguese or English.

![Download list](docs/img/downloads.jpg)

- Several connections per file, resume, and speed limits: global, by time of day or per download.
- Link collector: clipboard, drag and drop, `.txt`, `.crawljob`, `.dlc` and Click'n'Load.
- 37 site plugins in JavaScript, and you can [write your own](docs/PLUGINS.md).
- Video through yt-dlp and FFmpeg, including YouTube playlists.
- Hash check, Windows Defender scan, quarantine and automatic extraction.
- Accounts and passwords in an encrypted vault.
- Local API, command line (`vz`) and a page for your phone.

## Sites

| Site | What it downloads |
|---|---|
| YouTube | Videos and playlists |
| Instagram | A whole profile, one package each for feed, stories, highlights and tagged photos; without a saved account, the 12 latest posts and, on some profiles, the highlights. Videos from a post |
| Facebook, TikTok, X, Vimeo and others | Videos |
| Reddit | Photos and galleries; videos need a saved account |
| Pinterest, Tumblr | Photos and videos from a post |
| GitHub | Every file in the latest release, or in the one you link to |
| MEGA, Google Drive, Dropbox, GoFile, Pixeldrain and others | Files |

The **Plugins** screen has the full list. Direct links work from any site.

![Collector listing a GitHub release](docs/img/collector.jpg)

## Build

There is no installer yet. You need Rust 1.91+ (MSVC toolchain) and the Visual Studio Build Tools with the C++ workload.

```powershell
cargo build --release --workspace
```

Run `target\release\riverhaul.exe`. yt-dlp and FFmpeg are downloaded with your first video. To extract archives, install [7-Zip](https://www.7-zip.org) and add `7z.exe` to PATH.

## Docs (in Portuguese)

[User guide](docs/USO.md) · [Writing plugins](docs/PLUGINS.md) · [Architecture](docs/ARQUITETURA.md)

## License

[GPLv3](LICENSE). Plugins adapted from [JDownloader](https://jdownloader.org) (GPLv3) keep their original credits. Not affiliated with AppWork GmbH.
