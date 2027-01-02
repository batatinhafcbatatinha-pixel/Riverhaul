# Riverhaul

[English](../README.md) | **Português (Brasil)**

Gerenciador de downloads para Windows, escrito em **Rust** com interface em **Slint**. A língua segue a do Windows: português ou inglês.

![Lista de downloads](img/downloads.pt-BR.jpg)

- Várias conexões por arquivo, retomada e limite de velocidade global, por horário ou por download.
- Coletor de links: área de transferência, arrastar e soltar, `.txt`, `.crawljob`, `.dlc` e Click'n'Load.
- 37 plugins de sites em JavaScript, e dá para [criar os seus](PLUGINS.md).
- Vídeos com yt-dlp e FFmpeg, inclusive playlists do YouTube.
- Conferência de hash, Windows Defender, quarentena e extração automática.
- Contas e senhas num cofre criptografado.
- API local, linha de comando (`vz`) e página para o celular.

## Sites

| Site | O que baixa |
|---|---|
| YouTube | Vídeos e playlists |
| Instagram | Um perfil inteiro, com um pacote para o feed, os stories, cada destaque e as fotos marcadas; sem conta salva, os 12 posts mais recentes e, em alguns perfis, os destaques. Vídeos de um post |
| Facebook, TikTok, X, Vimeo e outros | Vídeos |
| Reddit | Fotos e galerias; vídeos pedem uma conta salva |
| Pinterest, Tumblr | Fotos e vídeos de um post |
| GitHub | Todos os arquivos do último release, ou do release do link |
| MEGA, Google Drive, Dropbox, GoFile, Pixeldrain e outros | Arquivos |

A lista completa está na tela **Plugins**. Links diretos funcionam em qualquer site.

![Coletor com um release do GitHub](img/collector.pt-BR.jpg)

## Compilar

Ainda não há instalador. Precisa do Rust 1.91 ou mais novo (toolchain MSVC) e do Visual Studio Build Tools com o workload C++.

```powershell
cargo build --release --workspace
```

Execute `target\release\riverhaul.exe`. O yt-dlp e o FFmpeg são baixados no primeiro vídeo. Para extrair compactados, instale o [7-Zip](https://www.7-zip.org) e deixe o `7z.exe` no PATH.

## Documentação

[Guia de uso](USO.md) · [Criar plugins](PLUGINS.md) · [Arquitetura](ARQUITETURA.md)

## Licença

[GPLv3](../LICENSE). Os plugins adaptados do [JDownloader](https://jdownloader.org) (GPLv3) mantêm os créditos originais. Sem ligação com a AppWork GmbH.
