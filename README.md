# Vazão

Gerenciador de downloads para Windows, escrito em **Rust** com interface em **Slint**.

- Várias conexões por arquivo, retomada e limite de velocidade global, por horário e por download.
- 35 plugins de sites em JavaScript, com recarga ao vivo, e 19 configurações prontas para repositórios públicos. Dá para [criar os seus](docs/PLUGINS.md).
- Coletor de links: área de transferência, arrastar e soltar, `.txt`, `.crawljob`, `.dlc` e Click'n'Load.
- Hash, Windows Defender, quarentena e espaço em disco conferidos antes de liberar o arquivo.
- Contas e senhas num cofre criptografado (DPAPI ou senha mestra).
- Extração automática com 7-Zip e vídeos com yt-dlp e FFmpeg, inclusive playlists do YouTube.
- API local, linha de comando (`vz`) e página para o celular.

Ainda não há instalador: é preciso compilar.

## Compilar

Precisa do Rust (toolchain MSVC) e do Visual Studio Build Tools com o workload "C++".

```powershell
cargo build --release --workspace
```

Execute `target\release\vazao.exe`. O mesmo build gera `vz.exe`, para a API local, e `jd-port.exe`, para analisar plugins Java.

Testes e análise:

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Documentação

- [Guia de uso](docs/USO.md), com as [limitações conhecidas](docs/USO.md#pendências-do-roadmap)
- [Como criar um plugin](docs/PLUGINS.md)
- [Arquitetura e roadmap](docs/ARQUITETURA.md)

## Licença

[GPLv3](LICENSE). Os plugins adaptados do [JDownloader](https://jdownloader.org) (GPLv3) mantêm os créditos originais. Este projeto não tem ligação com a AppWork GmbH.
