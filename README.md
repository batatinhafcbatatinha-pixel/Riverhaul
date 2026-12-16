# Vazão

> Nome provisório. **Fase atual:** 4, os plugins. As fases 0 (base), 1 (motor), 2 (interface) e 3 (segurança) estão prontas. Veja o [roadmap](docs/ARQUITETURA.md#20-roadmap).

## Desenvolvimento

Precisa do Rust (toolchain MSVC) e do Visual Studio Build Tools com o workload "C++".

```powershell
cargo test --all
cargo clippy --all-targets -- -D warnings
```

Gerenciador de downloads para desktop escrito em **Rust** com interface em **Slint**. Os objetivos são:

- baixar na velocidade máxima, com várias conexões por arquivo;
- ter plugins de sites com recarga ao vivo, aproveitando o catálogo do JDownloader;
- ser seguro por padrão: contas criptografadas, verificação de hash e do Windows Defender;
- ter uma interface moderna, nos temas claro e escuro.

## Documentação

- [Arquitetura e roadmap](docs/ARQUITETURA.md)

## Licença

[GPLv3](LICENSE). Os plugins adaptados do [JDownloader](https://jdownloader.org) (GPLv3) mantêm os créditos originais. Este projeto não tem ligação com a AppWork GmbH.
