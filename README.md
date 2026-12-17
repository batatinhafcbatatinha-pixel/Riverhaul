# Vazão

> Nome provisório. O trabalho nas fases 5 a 11 está em andamento. Veja o [guia de uso e validação](docs/USO.md), o [guia de plugins](docs/PLUGINS.md) e o [roadmap](docs/ARQUITETURA.md#20-roadmap).

## Desenvolvimento

Precisa do Rust (toolchain MSVC) e do Visual Studio Build Tools com o workload "C++".

```powershell
cargo build --workspace
cargo test --all
cargo clippy --all-targets -- -D warnings
```

Execute `target\debug\vazao.exe`. O mesmo build gera `vz.exe` para a API local e `jd-port.exe` para analisar plugins Java.

Gerenciador de downloads para desktop escrito em **Rust** com interface em **Slint**. Os objetivos são:

- baixar na velocidade máxima, com várias conexões por arquivo;
- ter plugins de sites com recarga ao vivo, aproveitando o catálogo do JDownloader;
- ser seguro por padrão: contas criptografadas, verificação de hash e do Windows Defender;
- ter uma interface moderna, nos temas claro e escuro.

## Documentação

- [Arquitetura e roadmap](docs/ARQUITETURA.md)

## Licença

[GPLv3](LICENSE). Os plugins adaptados do [JDownloader](https://jdownloader.org) (GPLv3) mantêm os créditos originais. Este projeto não tem ligação com a AppWork GmbH.
