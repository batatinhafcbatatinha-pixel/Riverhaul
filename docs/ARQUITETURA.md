# Riverhaul: arquitetura e roadmap

> Nome provisório. "Riverhaul" é a quantidade que passa por um canal, ou seja, a velocidade de download.
> Este documento define **o que** vamos construir e **como**, antes de escrever código.

---

## 1. Objetivo

Um gerenciador de downloads para desktop (primeiro Windows, depois Linux e macOS) que:

- baixa **na velocidade máxima** da conexão, usando várias conexões por arquivo;
- reaproveita o catálogo de **plugins de sites do JDownloader** em vez de começar do zero;
- tem uma **pasta `plugins/`** aberta à comunidade, com recarga ao vivo e um guia para criar plugins;
- tem uma interface moderna e clara, que mostra o que está acontecendo e **não parece "feita por IA"**;
- é **seguro por padrão**: logins criptografados, hash verificado, Windows Defender e espaço em disco checados;
- oferece **API pública** para integração com outros programas e com um futuro app mobile.

### Princípios

1. **O núcleo não depende da interface.** O motor roda sem janela (modo serviço). A interface Slint, a API, a CLI e o app mobile são todos *clientes* do mesmo núcleo.
2. **Nada bloqueia a interface.** Todo I/O é assíncrono (tokio), e a interface só recebe eventos e snapshots.
3. **Falhar alto e claro.** Todo erro vira uma mensagem legível na interface ("o servidor recusou o retome; recomeçando do zero"), e não um "Erro 0x…".
4. **Plugins nunca veem mais do que precisam.** Cada um roda isolado e só acessa a conta do próprio domínio.

---

## 2. Licença e nome

- **GPLv3.** Os plugins portados do JDownloader derivam de código GPLv3, então o projeto inteiro precisa ser GPLv3. O Slint oferece licença GPLv3, o que é compatível.
- **Não usar "JDownloader" no nome nem na marca**, porque é marca da AppWork. Nos créditos, escrever: "plugins adaptados do JDownloader (GPLv3)".
- Os arquivos portados mantêm o cabeçalho de copyright original, com uma nota sobre a origem.

---

## 3. Stack

| Área | Escolha | Por quê |
|---|---|---|
| Linguagem do núcleo | **Rust** (edição 2021, toolchain MSVC) | Desempenho e segurança de memória |
| Async / rede | **tokio** + **reqwest** (hyper, rustls, HTTP/2) | Muitas conexões simultâneas com custo baixo |
| Interface | **Slint** | Nativo, leve, GPLv3, tema próprio sem "cara de web" |
| Banco local | **SQLite** (rusqlite, WAL, **FTS5**) | Fila, histórico, estatísticas, busca |
| Runtime de plugins JS | **rquickjs** (QuickJS) | Pequeno, embutível, isolável, recarregável |
| Recarga ao vivo | **notify** (watcher de pasta) + `arc-swap` | Troca o plugin sem parar os downloads |
| Criptografia | **XChaCha20-Poly1305** + **Argon2id**, ou **DPAPI** do Windows | Cofre de contas |
| Extração | **7-Zip CLI** (`7z.exe`) como processo externo | Lê zip, 7z, rar e rar multiparte; ser processo externo evita conflito de licença com o unRAR |
| Vídeo | **yt-dlp** + **ffmpeg** (processos externos) | Mais de 1.800 sites, escolha de formato, codec e legendas |
| API | **axum** (REST + WebSocket) | Leve, assíncrono e no mesmo runtime |
| Monitor de sistema | **sysinfo** | CPU e RAM para os workers automáticos de extração |
| Notificações | toast nativo do Windows (WinRT) | Aviso de "concluído" ou "falhou" |
| Captcha manual | **WebView2** em janela própria | reCAPTCHA, hCaptcha e Turnstile resolvidos pelo usuário |

Usamos **C ou Assembly** apenas se o profiling mostrar um gargalo que o Rust não resolve, por exemplo um hash específico. A expectativa é que não seja necessário: as crates de hash já usam SIMD.

---

## 4. Organização do código (workspace Cargo)

```
riverhaul/
├─ crates/
│  ├─ vz-core/        # tipos, fila, agendador, eventos, configuração, banco
│  ├─ vz-net/         # motor de download (segmentos, limite de velocidade, retomada)
│  ├─ vz-plugins/     # trait HostPlugin, runtime JS, registro e recarga ao vivo
│  ├─ vz-hosts/       # plugins nativos em Rust (os mais usados ou pesados)
│  ├─ vz-extract/     # extração (7z), agrupamento de partes, senhas
│  ├─ vz-guard/       # hash, Defender, espaço em disco, duplicados, quarentena
│  ├─ vz-vault/       # cofre de contas e cookies criptografado
│  ├─ vz-media/       # integração com yt-dlp e ffmpeg
│  ├─ vz-api/         # REST, WebSocket, Click'n'Load (porta 9666)
│  ├─ vz-ui/          # app Slint (binário principal)
│  └─ vz-cli/         # `vz add <url>`, `vz list`, etc.
├─ plugins/           # plugins JS (da comunidade e convertidos)
├─ tools/jd-port/     # conversor Java → JS e Rust dos plugins do JD
└─ docs/
   ├─ ARQUITETURA.md
   └─ PLUGINS.md      # como criar seu plugin
```

O `vz-core` expõe uma única **fachada** (`Engine`) com comandos (`add_links`, `start`, `pause`, `reorder`…) e um **barramento de eventos** (`tokio::broadcast`). A interface, a API e a CLI usam exatamente essa fachada, então nenhuma funcionalidade fica exclusiva da interface.

---

## 5. Motor de download (`vz-net`)

### 5.1 Velocidade máxima

- **Segmentação dinâmica**, no estilo IDM e aria2:
  - o arquivo é dividido em N segmentos com HTTP `Range`;
  - quando um segmento termina, o maior trecho restante é dividido ao meio e uma nova conexão assume a metade final;
  - no fim do download não sobra uma conexão lenta sozinha.
- **Sondagem**: o primeiro pedido descobre `Content-Length`, `Accept-Ranges` e `ETag`/`Last-Modified`. Sem suporte a Range, o download usa uma conexão só e o motivo aparece na interface.
- **Escrita posicional** (`seek_write` / `pwrite`) num arquivo **pré-alocado**. Isso evita fragmentação e já detecta falta de espaço logo no início.
- **Buffers grandes e reutilizados** (256 KiB a 1 MiB) e flush agrupado, para não travar no disco.
- **Retomada**: um arquivo lateral `arquivo.ext.vzpart.json` guarda os segmentos concluídos e o `ETag`. Se o `ETag` mudou, o download recomeça do zero e o usuário é avisado.
- **Retentativas** com backoff exponencial e jitter, distinguindo erro temporário (5xx, timeout) de erro permanente (404, 410).
- **Espelhos**: se o plugin devolver várias URLs para o mesmo arquivo, os segmentos se distribuem entre elas.

### 5.2 Workers e limites (todos configuráveis)

| Configuração | Padrão | Observação |
|---|---|---|
| Downloads simultâneos | 5 | Global; tem a opção "sem limite" (os limites por site continuam valendo) |
| Conexões por arquivo | **Auto** (1 a 16) | Auto: aumenta enquanto a vazão sobe e para quando estabiliza |
| Conexões por host | Definido pelo plugin | Muitos hosts limitam (ex.: 1 conexão no plano grátis) |
| Limite de velocidade | Desligado | Token bucket global, com limite opcional por download e agenda ("ilimitado de madrugada") |

O modo **Auto** de conexões procura o ponto ótimo: a cada intervalo ele adiciona uma conexão enquanto o ganho de vazão passar de 5%.

### 5.3 Estimativas ("chute" de velocidade e tempo)

- **Velocidade atual**: média móvel exponencial (EWMA), que suaviza sem ficar atrasada demais.
- **Antes de começar**: a velocidade é "chutada" pelo **histórico do host**, usando a mediana dos últimos downloads daquele host com o mesmo tipo de conta (grátis ou premium). Aparece como "≈ 12 MB/s (histórico de mega.nz)".
- **Tempo restante por item** e **horário previsto de término da fila inteira**: o agendador **simula** a fila na ordem e com a concorrência configuradas e mostra "termina por volta de 14:32".
- **Faixa de confiança**: quando a velocidade oscila muito, mostra "entre 8 e 15 min" em vez de um número falso.

---

## 6. Fila, pacotes e ordenação (`vz-core`)

- **Pacote** = grupo de links que forma um todo (partes de um RAR, episódios etc.). O código de agrupamento vem do `parts.rs` do buscador-roms, estendido.
- **Juntar vários links num pacote**: arrastar para o mesmo grupo ou usar "Mesclar pacotes".
- A **ordem de download** é uma *estratégia do agendador*, e não só a ordem de exibição. As opções são:
  - manual (mover para cima, para baixo, para o início ou para o fim);
  - menor tamanho restante primeiro, ou maior primeiro;
  - por fonte ou host (agrupa e respeita os limites de cada host);
  - por data de adição;
  - por prioridade (alta, normal ou baixa);
  - por tempo estimado;
  - por nome.
- **Prioridade** por item e por pacote, e "baixar agora" para furar a fila.
- **Pasta de destino** global e por pacote, com variáveis: `{host}`, `{pacote}`, `{data}`.

---

## 7. Coletor de links

- Entradas:
  - colar;
  - arrastar e soltar;
  - **capturar a área de transferência**, como no JDownloader: ligada por padrão e desligável. Pega só links de arquivo ou que algum plugin reconheça, inclusive de HTML copiado, e manda para o Coletor;
  - importar `.txt`, `.dlc`, `.crawljob`;
  - **Click'n'Load** na porta 9666, para que as extensões de navegador que já existem funcionem sem mudança;
  - API e CLI.
- Etapas:
  1. Os **decrypters** (plugins de pasta ou link protegido) expandem os links.
  2. O **online check** obtém nome, tamanho, hash (quando o host informa) e disponibilidade.
  3. Os links são agrupados em pacotes.
  4. A **checagem de duplicados** compara a URL normalizada, o hash informado e o histórico.
- **Baixar assim que coletar**: opcional, configurável globalmente e por host.

---

## 8. Plugins (`vz-plugins`)

### 8.1 Dois tipos, uma só interface

```rust
#[async_trait]
pub trait HostPlugin: Send + Sync {
    fn manifest(&self) -> &Manifest;                       // id, versão, domínios, padrões de URL
    async fn check(&self, ctx: &Ctx, link: &Link) -> Result<LinkInfo>;    // online check
    async fn resolve(&self, ctx: &Ctx, link: &Link) -> Result<Resolved>; // URL final + headers/cookies
    async fn login(&self, ctx: &Ctx, acc: &Account) -> Result<AccountInfo> { unsupported() }
}
pub trait Decrypter { async fn expand(&self, ctx: &Ctx, link: &Link) -> Result<Vec<Link>>; }
```

- **Nativos em Rust** (`vz-hosts`): compilados no programa. Ficam aqui os hosts mais usados e os mais pesados, com lógica complexa, criptografia própria ou alto volume. Eles são atualizados junto com o programa.
- **JavaScript** (`plugins/*.js`): escritos pela comunidade e pelos portes simples. Executam no QuickJS com uma **API restrita**:
  - `http` com cookie jar;
  - `html` (seletores CSS) e `regex`;
  - `captcha.request(desafio)` e `captcha.solve(desafio)` (OCR local, serviços ou janela manual);
  - `account` (só as contas do próprio domínio);
  - `storage` (chave e valor do plugin);
  - `log`.
  - Não têm acesso a sistema de arquivos, processos ou rede fora do `http` controlado.
- O **manifesto** fica no topo do arquivo JS:

```js
export const manifest = {
  id: "exemplohost", version: "1.2.0", author: "fulano",
  domains: ["exemplohost.com"], patterns: ["https?://(www\\.)?exemplohost\\.com/f/(\\w+)"],
  maxConnections: { free: 1, premium: 8 }, needsAccount: false
};
export async function resolve(link, ctx) { /* ... */ }
```

**Como ficou na fase 4** (o guia completo está em [`PLUGINS.md`](PLUGINS.md)):

- Cada chamada roda num runtime QuickJS novo, numa thread de bloqueio, com 64 MB e 90 s (sem contar `ctx.wait`). As funções de `ctx` são síncronas por baixo: `await` funciona, e não há futures do Rust dentro do JS.
- `ctx`: `http` (cookies por chamada, sem rede local, até 60 requisições, corpo até 8 MB), `html` (seletores CSS com `scraper`), `regex`/`regexAll`, `url`, `base64`, `storage`, `log`, `wait`, `offline`, `captcha` e `account`.
- Além de `resolve`, o plugin pode exportar `expand` para URLs de `listPatterns` (pastas, álbuns, galerias). O link da lista fica "Aguardando: lendo a lista…" e é trocado pelos itens, já em pacotes. Listas dentro de listas são seguidas até 3 níveis.
- Os cookies e o User-Agent da sessão do plugin seguem para o download. O hash informado pelo plugin é conferido pelo `vz-guard`.
- Plugins embutidos: `plugins/*.js` do repositório, compilados dentro do programa. Um arquivo da pasta do usuário com o mesmo `id` os substitui.

### 8.2 Recarga ao vivo

1. O `notify` vigia a pasta `plugins/`.
2. Quando um arquivo muda, o plugin é **compilado e validado** (manifesto, padrões de URL) numa sandbox.
3. Se passar, o novo plugin entra no registro via `arc-swap`. Os downloads em andamento terminam com a versão antiga e os novos usam a nova.
4. Se falhar, a versão antiga continua ativa e a interface mostra o erro com a linha.
5. As **atualizações online** vêm de um repositório de plugins **assinado (ed25519)**. Plugin sem assinatura só roda com o "modo desenvolvedor" ligado. O endereço e a chave pública são configuráveis. Não há repositório oficial pré-configurado.

### 8.3 Reaproveitar os plugins do JDownloader (`tools/jd-port`)

Os plugins do JD são classes Java (`PluginForHost` / `PluginForDecrypt`) que dependem do framework do JD (`Browser`, `br.getPage`, `br.getRegex`, `AccountInfo`…). Eles não rodam direto no Rust. O plano é **converter**:

1. **Inventário**: o `tree-sitter-java` lê todo o SVN do JD e extrai domínios, padrões de URL, limites de conexão e a classe-base (muitos herdam de templates genéricos como `XFileSharingProBasic`, `YetiShareCore`, `KernelVideoSharingCom`).
2. **Templates primeiro**: centenas de hosts são apenas *configuração* de um template genérico. Portamos cada template **uma vez, em Rust**, e transformamos os hosts que o usam em **arquivos de configuração**. Esse é o maior ganho, porque cobre a maior parte do catálogo com pouco código.
3. **Conversão assistida** dos plugins avulsos: o conversor traduz para JS as chamadas mais comuns (`br.getPage` → `await ctx.http.get`, `br.getRegex(...).getMatch(0)` → `ctx.regex(...)`) e marca com `// TODO(port)` o que não souber converter.
4. **Prioridade** por popularidade dos hosts. Os pesados ou críticos vão para Rust nativo.
5. **Testes**: cada plugin portado ganha um teste com uma URL pública conhecida, rodado periodicamente para detectar quando o site muda.

### 8.4 Vídeo (yt-dlp)

- Um plugin especial delega ao yt-dlp os sites que ele suporta, quando não existe plugin dedicado.
- Diálogo de escolha:
  - **resolução**;
  - **contêiner** (mp4, mkv, webm);
  - **codec de vídeo** (H.264, H.265, VP9, AV1);
  - **faixa de áudio** e idioma;
  - **legendas** (embutidas ou em arquivo `.srt`).
- O usuário pode salvar a escolha como **predefinição** ("sempre 1080p H.264 + legendas PT").
- O yt-dlp e o ffmpeg são baixados e atualizados pelo próprio programa, com o hash conferido.

---

## 9. Captcha

Escalonado, do mais automático para o manual:

1. **Plugins** que evitam o captcha: conta premium, cookies do navegador, endpoints de API.
2. **OCR local** (`ocrs` + modelos ONNX em cache na pasta de dados) para captchas simples de imagem, sem enviar a imagem para fora.
3. **Serviços de resolução** (2Captcha, Anti-Captcha, CapSolver), só com a chave do próprio usuário guardada no cofre.
4. **Janela de resolução manual** (WebView2) com fila, notificação e um contador ("3 captchas esperando"). Os downloads que não dependem do captcha continuam rodando.

---

## 10. Contas e cofre (`vz-vault`)

- Contas de hosts, redes sociais e outros sites. Os logins podem ser feitos de três formas:
  - **usuário e senha**;
  - **login numa janela WebView2**, que captura os cookies e funciona com 2FA e login social;
  - **importar cookies** do navegador.
- **Tudo criptografado** num único arquivo `vault.bin`:
  - XChaCha20-Poly1305;
  - a chave vem do **DPAPI** do Windows (padrão, sem senha extra) ou de uma **senha mestra** (Argon2id), à escolha do usuário;
  - segredos ficam zerados da memória após o uso (`zeroize`);
  - nunca aparecem em logs ou relatórios de erro.
- Cada plugin recebe **só** as credenciais dos domínios do próprio manifesto.
- Mostra o status da conta: válida, expirada, premium até tal data e tráfego restante.

---

## 11. Segurança e integridade (`vz-guard`)

### Antes do download
- **Espaço em disco**: verifica o tamanho total do pacote mais uma folga. Se a extração estiver ativa, soma uma estimativa do tamanho extraído. Se não couber, o download não começa e aparece um **aviso**, com as opções "abrir pasta" (para liberar espaço), "tentar de novo", "trocar pasta" (parciais vão junto) e "baixar mesmo assim".
- **Duplicados**: compara a URL, o hash informado pelo host e o histórico de hashes de arquivos já baixados.
- **Lista de bloqueio** de domínios e **aviso para executáveis** (`.exe`, `.scr`, `.bat`, `.msi`…).

> **Limitação:** o Windows Defender só analisa arquivos que **já existem no disco**. Não dá para analisar "antes de baixar". O que fazemos é **baixar para uma pasta de staging**, verificar e **só depois liberar**, de modo que nada não verificado chegue à pasta final ou seja extraído.

### Depois do download (pipeline)
```
baixado (staging) → hash → Defender → [extração] → Defender nos extraídos → pasta final
                       └─ falhou ─→ _quarentena/  (com o motivo registrado)
```
- **Hash**: usa o informado pelo host ou plugin, ou os arquivos `.sfv`, `.md5` e `.sha256` do pacote. O cálculo acontece **durante o download** (streaming), quando a ordem dos segmentos permite. Caso contrário, roda depois em paralelo.
- **Defender**: `MpCmdRun.exe -Scan -ScanType 3 -File <arquivo> -DisableRemediation`. Esse fluxo vem do `verify.rs` do buscador-roms.
- **Duplicados por hash**: o hash final vai para o banco. Se um arquivo idêntico já existir, o programa oferece "manter os dois", "apagar o novo" ou "criar hardlink".


---

## 12. Extração (`vz-extract`)

- Opcional, configurável globalmente e por pacote. Suporta zip, 7z, rar (multiparte, `.partN`, `.r00`), tar e gz.
- **Lista de senhas** (no cofre) testadas automaticamente. A senha que funcionou fica lembrada por pacote.
- **Workers de extração**:
  - **fixo**: N extrações simultâneas;
  - **automático**: um monitor (sysinfo) observa CPU, RAM e disco e abre ou pausa extrações para manter o sistema responsivo. O usuário escolhe o alvo, por exemplo "até 70% de CPU" ou "deixar 2 GB de RAM livres".
- Depois de extrair, pode apagar os arquivos compactados, mover para a lixeira ou manter (configurável).

---

## 13. Notificações

- Toast do Windows para:
  - download concluído;
  - pacote concluído;
  - falha;
  - captcha esperando;
  - conta expirada;
  - disco quase cheio.
- Cada tipo pode ser ligado ou desligado, e há um modo "não perturbe".

---

## 14. API pública (`vz-api`)

- **REST + WebSocket** em `127.0.0.1:<porta>`, com **token** gerado na primeira execução.
- Endpoints: `POST /links`, `GET /downloads`, `POST /downloads/{id}/pause`, `PATCH /queue/order`, `GET /stats`, `GET /plugins`…
- O WebSocket `/events` envia progresso, conclusões e erros em tempo real.
- **Especificação OpenAPI** publicada e a CLI `vz` como cliente de exemplo.
- **Click'n'Load** (porta 9666) para compatibilidade com as extensões e sites atuais.
- **Futuro app mobile**: usa a mesma API pelo acesso remoto. O acesso remoto fica desligado por padrão e, quando ligado, exige pareamento por QR code e TLS.

---

## 15. Busca e estatísticas

- **Busca** (SQLite FTS5) por nome, URL, host, pacote, hash e status, incluindo o histórico. Também tem filtros rápidos: "falhou", "hoje", "> 1 GB".
- **Estatísticas**:
  - bytes por dia, semana e mês;
  - velocidade média por host;
  - taxa de sucesso por host;
  - tempo economizado com segmentação;
  - espaço liberado pela remoção de duplicados.
- Os gráficos são simples, e nada é enviado para fora: as estatísticas são **100% locais**.

---

## 16. Interface (Slint)

### Telas
1. **Downloads**: lista virtualizada (aguenta mais de 10 mil itens), agrupada por pacote, com barra de status global (velocidade, horário previsto de término, espaço livre).
2. **Coletor**: links recém-adicionados, com status do online check e botão "Iniciar".
3. **Contas**.
4. **Plugins**: lista, versão, status, erros e botão "Recarregar".
5. **Estatísticas**.
6. **Configurações**, com busca.

### Como não parecer "feito por IA"
Na prática, o que denuncia é o *visual padrão de template*. Regras:
- **Sem** gradiente roxo e azul, glassmorphism, emoji como ícone, cards gigantes com sombra difusa, cantos excessivamente arredondados ou tudo centralizado.
- **Densidade de ferramenta de trabalho**: lista tabular compacta, alinhamento rigoroso e **números tabulares** (velocidades e tamanhos não "pulam").
- **Uma** cor de destaque; o resto em tons neutros. Estados (erro, aviso, ok) em cores dessaturadas.
- **Ícones de traço** consistentes, de um conjunto só (ex.: Lucide).
- **Feedback concreto**: cada estado tem um texto específico ("Aguardando slot livre no host (1/1)", "Verificando com o Defender…"), progresso real em vez de spinner infinito e tooltips com detalhes técnicos.
- **Microinterações curtas** (120 a 180 ms), sem animação decorativa.
- **Teclado**: atalhos, menu de contexto completo e seleção múltipla.
- Tema **claro, escuro e seguir o sistema**, definidos por tokens de design. Nenhuma cor fica fixa nas telas.
- **Contraste medido**: texto secundário com pelo menos 4,5:1 sobre o fundo; o tom mais apagado (3:1) só em detalhe que não carrega informação sozinho.
- **Dois raios**: um para controles (4 px) e outro para superfícies (6 px). Cada superfície tem **uma** borda fina **ou** sombra, nunca as duas.
- **Um botão preenchido por tela**. Os outros são contorno (sozinhos num formulário) ou texto (barras de ferramentas). Ação destrutiva em vermelho, sem caixa.
- **Títulos em caixa normal**, sem versalete espaçado; escala de tipo com passos claros (11,5 / 13 / 14 / 18 / 22 px).
- **Chips só para filtros**, nunca como etiqueta decorativa. A faixa colorida à esquerda é só para avisos que pedem ação.
- **Tabela em vez de cartões**: contas, estatísticas e resultados de busca são listas alinhadas, com números à direita.
- Referências usadas na revisão: "12 signs a screen was made by AI" (pdudchenko.com), "signs-of-ai-design" (febbhav, GitHub), "Design IA générique" (noqode.fr) e "Signs of AI-generated UI" (innovatemap.com).

---

## 17. Persistência

- `%APPDATA%\Riverhaul\`:
  - `riverhaul.db` (SQLite WAL);
  - `vault.bin`;
  - `config.toml`;
  - `plugins/` (usuário);
  - `logs/` (com rotação).
- Tabelas principais:
  - `packages`, `links` (estado, segmentos e prioridade);
  - `history` (concluídos, com hash);
  - `host_stats`;
  - `accounts_meta` (sem segredos);
  - `plugin_state`;
  - `links_fts`.
- Escrita do progresso no banco **em lote** (a cada ~2 s), e nunca a cada chunk.

---

## 18. Metas de desempenho

| Meta | Alvo |
|---|---|
| Riverhaul | Saturar 1 Gbps num único arquivo (servidor permitindo) |
| CPU baixando a 1 Gbps | < 10% num processador moderno |
| RAM ociosa | < 120 MB |
| Abertura | < 1 s até a lista aparecer |
| Interface | 60 fps com 10 mil itens na fila |

---

## 19. O que vem do buscador-roms

| buscador-roms | Destino | Mudança |
|---|---|---|
| `download.rs` (fila, retomada, controle pausar/cancelar) | `vz-net` | Reescrever em async e multi-segmento; manter a lógica de `Control` |
| `dlmodel.rs` (estados, grupos, testes) | `vz-core` | Reaproveitar o modelo de estados e os testes |
| `parts.rs` (agrupar partes) | `vz-extract` / `vz-core` | Reaproveitar e estender |
| `verify.rs` (MD5/SHA1, Defender, quarentena) | `vz-guard` | Reaproveitar e adicionar SHA-256 e CRC32/SFV |
| `paths.rs` (sanitize, human_size, eta) | `vz-core` | Reaproveitar direto |
| `jd.rs` (Click'n'Load / crawljob) | `vz-api` | Inverter: agora nós **recebemos** o Click'n'Load |
| `theme.rs` (egui) | — | Só as cores e decisões de estilo viram tokens do Slint |

---

## 20. Roadmap

Os critérios abaixo são metas. O [guia de uso e validação](USO.md) descreve o que já está integrado e as limitações conhecidas. O conversor fica em `crates/jd-port`, os modelos nativos em `crates/vz-plugins/src/templates.rs` e a extração em `crates/vz-engine/src/extract.rs`.

| Fase | Entrega | Pronto quando | Situação |
|---|---|---|---|
| **0. Base** | Workspace, CI, `vz-core` (tipos, banco, eventos), `paths`, configuração | `cargo test` verde, banco migrando | Feito |
| **1. Motor** | `vz-net` multi-segmento, retomada, limite de velocidade, workers, ETA | Baixa um arquivo de 5 GB na velocidade da linha, pausa e retoma sem perder bytes | Feito |
| **2. Interface mínima** | Slint: Downloads + Coletor + Configurações, tema claro e escuro | Uso diário possível com links diretos | Feito; lista agrupada por pacote, menu de contexto e telas em tabela |
| **3. Segurança** | Staging, hash, Defender, quarentena, espaço em disco, duplicados, notificações | Pipeline completo da seção 11 | Feito |
| **4. Plugins** | Trait, runtime JS, recarga ao vivo, `PLUGINS.md`, 5 hosts de exemplo | Plugin editado é recarregado sem reiniciar | Feito |
| **5. Porte do JD** | `jd-port`: inventário, templates em Rust, conversão assistida, top 50 hosts | Os 50 hosts mais populares funcionando e testados | Conversor e modelos prontos; falta validar os 50 hosts mais populares |
| **6. Contas e captcha** | Cofre, login por WebView, janela de captcha, serviços de captcha | Conta premium usada automaticamente | Feito; consulta da conta no site existe para o Pixeldrain |
| **7. Extração** | 7z, senhas, workers fixos e automáticos | Pacote RAR multiparte extraído sozinho | Feito, com admissão por CPU, RAM e disco |
| **8. Vídeo** | yt-dlp, diálogo de formato, predefinições | Escolha de 1080p + legenda funcionando | Feito |
| **9. API** | REST, WebSocket, Click'n'Load, CLI, OpenAPI | Extensão de navegador do JD envia links para o Riverhaul | Feito |
| **10. Busca e estatísticas** | FTS5, telas de estatísticas | — | Feito |
| **11. Mobile** | App leve usando a API remota | — | Página servida pelo desktop; falta validar em aparelhos |

---

## 21. Riscos e decisões em aberto

- **Volume do porte**: o JD tem milhares de plugins, e muitos sites já morreram. A estratégia "templates primeiro + popularidade" deixa o esforço viável, mas o catálogo completo não sai no começo.
- **Sites mudam**: os plugins quebram com frequência. Os testes periódicos e a recarga ao vivo existem para isso.
- **Termos de uso**: alguns hosts proíbem downloaders. Os plugins só usam o que o usuário teria acesso pelo navegador.
- **Nome definitivo**: "Riverhaul" é provisório. Antes de publicar, verificar se o nome está livre (marca, domínio, GitHub).
- **Multiplataforma**: Defender e DPAPI são do Windows. No Linux e no macOS, entram ClamAV (opcional) e o keyring do sistema.
