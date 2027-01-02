# Riverhaul no Windows

## Primeira execução

Compile com `cargo build --workspace`. Abra `target\debug\riverhaul.exe`. Os dados ficam em `%APPDATA%\Riverhaul`. Para testar com um perfil separado, defina `RIVERHAUL_DATA_DIR` antes de iniciar o programa e a CLI.

A pasta de dados inclui `config.toml`, `riverhaul.db`, a pasta `plugins`, a pasta `ocr` com os modelos de OCR baixados, o cofre `vault.bin` após salvar segredos a pasta `logs` e `api.token` quando a API estiver ativa. Não publique essa pasta. O SQLite contém as URLs completas, inclusive os fragmentos dos links do MEGA. O cofre protege senhas, sessões e chaves de serviços de captcha. A fila, o histórico e o índice de busca ficam no SQLite.

A interface segue a língua do Windows: em português se ele estiver em português, em inglês nos outros casos. Para trocar só no Riverhaul, defina `RIVERHAUL_LANG` como `pt` ou `en` antes de abrir. Os registros em `logs` ficam sempre em português. Para corrigir uma tradução ou incluir uma mensagem nova, edite `crates/vz-core/lang/en.txt`.

## Coletor e plugins

Em **Adicionar**, cole URLs ou importe texto UTF-8 de arquivos TXT e crawljob. O importador lê URLs e o campo `packageName`. Também é possível importar arquivos `.dlc` e atalhos `.url`. No Windows, links do navegador e esses arquivos podem ser arrastados para a janela: eles abrem **Adicionar links** já preenchido. O DLC é descriptografado localmente depois de trocar a chave final no serviço do JDownloader; os pacotes e URLs são adicionados à lista. Um único pacote preenche o campo de nome automaticamente. Arquivos com vários pacotes têm as URLs juntadas na mesma lista e entram como um pacote só; ajuste o nome antes de confirmar. Revise a lista antes de confirmar. A senha e a preferência de extração são aplicadas ao pacote antes do início da transferência. Com **Começar assim que coletar** desligado, ainda é possível listar sites que começam sozinhos (subdomínios incluídos); os links dos outros sites esperam no Coletor. Cada pacote vai para uma subpasta da pasta de destino. O nome sai do modelo em **Configurações → Downloads → Subpasta de cada pacote**, com as variáveis `{pacote}`, `{host}` (site do primeiro link) e `{data}` (AAAA-MM-DD). Por exemplo, `{host}/{pacote}` cria uma pasta por site. Barras criam níveis, `..` é ignorado e o modelo vale para os pacotes criados depois de salvar.

A tela **Plugins** mostra o catálogo, a origem e a versão de cada plugin. Pesquise por nome ou domínio. Para usar plugins locais sem assinatura, ative **Configurações → Modo desenvolvedor** e reinicie. **Recarregar** relê os arquivos locais nesse modo. O monitor também aplica edições automaticamente. Instale apenas plugins de confiança. Os arquivos locais podem substituir os embutidos e recebem os links e as senhas de pacote.

O catálogo inicial contém 37 módulos JavaScript e 19 configurações nativas em `crates/vz-plugins/src/templates.json`. A escolha das configurações usa famílias de URLs compatíveis. A lista não representa uma classificação de popularidade. Os modelos de repositório tratam arquivos públicos individuais.

No GitHub, o link do repositório ou de `/releases/latest` lista todos os arquivos do último release, e o de `/releases/tag/…` os daquele release. O link direto de um arquivo baixa só ele. No Reddit, o link de um post traz a foto, a galeria inteira ou o vídeo; para vídeos, o Reddit pede uma conta salva. No Tumblr, o link de um post traz as fotos, os GIFs e os vídeos dele. No Pinterest, o link de um pin traz a foto original, o vídeo ou todas as páginas dele. Posts de fotos do TikTok ainda não têm suporte.

No Instagram, o link de um perfil (`instagram.com/nome`) baixa as fotos e os vídeos dele, um pacote por seção: `nome - Feed`, `nome - Stories` (os que estão no ar), um pacote com o nome de cada destaque e `nome - Fotos marcadas`. Sem conta, o Instagram só mostra os 12 posts mais recentes de perfis públicos e, em alguns deles, os destaques. O resto fica na lista com o motivo: salve a conta do Instagram em **Contas** e inicie esses links de novo. Perfis privados só abrem com uma conta que os segue. Um perfil grande é lido aos poucos, com pausas, para o Instagram não bloquear a conta. Os endereços das fotos e dos vídeos vencem em poucos dias; não deixe um perfil muito tempo parado no Coletor. Se você der um nome ao pacote ao colar o link, tudo vai para ele, sem separar.

A lista agrupa os links por pacote. Pacotes com dois links ou mais ganham uma linha de cabeçalho com o nome, quantos terminaram, o progresso somado e a velocidade somada. Clicar no cabeçalho seleciona o pacote inteiro (Ctrl alterna), e o duplo clique abre a pasta do pacote. O botão direito numa linha abre o menu do link: iniciar, **Baixar agora**, pausar, prioridade, juntar, senha, copiar link, mostrar na pasta e remover. Ele age na seleção quando a linha faz parte dela; senão, só na linha. Antes de começar, links na fila, coletados ou pausados mostram em cinza um chute de velocidade e de tempo (por exemplo `≈ 12 MB/s` e `≈ 3 min`), a mediana dos últimos downloads do mesmo site. Sem histórico do site, as colunas ficam vazias. **Baixar agora** sobe a prioridade e começa na hora mesmo com todas as vagas ocupadas, mas respeita o limite de downloads simultâneos do site; se o site estiver no máximo, o link fica no topo da fila. **Juntar a seleção neste pacote** move os links selecionados para o pacote da linha clicada.

**Ordem** no menu do link (ou Alt+↑ e Alt+↓) muda a fila à mão: links de um pacote trocam de lugar dentro dele, e um pacote inteiro troca com o vizinho. Usar esses comandos passa a **Ordem de download** para Manual, partindo da ordem que estava na tela. A prioridade continua valendo antes da ordem. **Menor tempo primeiro** usa o tamanho que falta e a velocidade típica do site; links sem histórico ou sem tamanho vão para o fim.

## Limite de velocidade

O limite global vale na hora para todos os downloads, inclusive os do yt-dlp. Em **Configurações → Downloads** dá para definir outro limite numa faixa de horário, como sem limite das 0h às 7h. A faixa usa a hora local, pode passar da meia-noite e é conferida a cada 30 segundos. A barra lateral mostra o limite em vigor.

Um link também pode ter limite próprio, em **Limite de velocidade** no menu dele. Vale o menor entre o do link e o global, e a mudança vale na hora. A exceção é o yt-dlp, que só recebe o limite ao começar.

## Contas e captchas

Em **Contas**, use **Desbloquear** com a senha mestra ou deixe em branco para o perfil do Windows. A primeira gravação define o método. A senha mestra usa Argon2id. O método do Windows protege a chave via DPAPI. O conteúdo é cifrado com XChaCha20-Poly1305. Guarde uma cópia da senha mestra. O aplicativo não tem recuperação de senha.

Ao abrir um banco antigo com o cofre disponível, o Riverhaul migra senhas de pacotes para o cofre e deixa referências no SQLite. A migração não apaga cópias antigas do banco, backups ou dados residuais do WAL.

No Windows, digite o domínio de um plugin embutido ou de um site de vídeo, como `youtube.com` ou `instagram.com`, e use **Entrar**. A janela WebView2 tem perfil temporário. Faça login no próprio site e feche a janela. Confirme se deseja guardar a sessão daquele domínio. Outra opção é informar manualmente cookies no formato `nome=valor; outro=valor`, ou usar **Importar cookies.txt…** com um arquivo no formato Netscape, o mesmo das extensões de navegador e do yt-dlp. Só entram os cookies válidos do domínio digitado. Apague o arquivo depois: ele dá acesso à conta. A validade manual usa o fim da data em UTC. A opção premium informa a modalidade ao plugin. O site decide se a sessão tem acesso.

A sessão é usada em HTTPS pelo plugin JavaScript embutido do domínio correspondente, inclusive nos subdomínios. Um plugin local que substitui o embutido não recebe os cookies do cofre.

Nos sites de vídeo, a sessão vai para o yt-dlp num arquivo temporário, apagado no fim do download. Endereços curtos usam a conta do site principal: `youtu.be` usa a de `youtube.com`. O Google costuma recusar o login em janelas de aplicativos; para o YouTube, prefira **Importar cookies.txt…**.

Quando o plugin sabe consultar a conta (hoje, o Pixeldrain), o Riverhaul confere no site se a sessão ainda vale, se é premium, até quando e quanto tráfego resta. A consulta roda ao salvar ou entrar, ao abrir o cofre, a cada 6 horas e pelo botão **Conferir nos sites**. A tabela mostra a situação, a última consulta e a observação do site. Para os outros hosts valem os dados digitados.

AkiraBox, DataNodes e VikingFile podem solicitar captcha. O link aguarda sem ocupar uma vaga de download. Em **Contas**, abra o site e resolva o desafio. No Windows, confirme a transferência que a janela interceptar. Também é possível colar o HTTPS direto ou tentar novamente. Links vinculados à sessão do navegador podem expirar.

Em **Configurações → Captcha** há duas opções automáticas, sempre antes da resolução manual. **OCR local** lê captchas de imagem no próprio PC com o motor `ocrs`; na primeira utilização baixa dois modelos ONNX (~12 MB) para `%APPDATA%\Riverhaul\ocr`. Também é possível escolher um **serviço externo** (2Captcha, Anti-Captcha ou CapSolver): a chave da API é salva no cofre e usada só quando o plugin informa um desafio de imagem ou token. Se o OCR errar, o serviço falhar ou não houver resolvedor configurado, o link volta a aguardar o captcha manual. AkiraBox, DataNodes e VikingFile entregam o desafio Turnstile com a sitekey da página, então passam pelo navegador interno e pelos serviços antes de chegar à janela manual.

## Extração e vídeo

Instale o 7-Zip com `7z.exe` no PATH. A extração começa quando todos os links do pacote terminam. A opção do pacote prevalece sobre a global. O número zero de extrações simultâneas ativa a admissão automática: outra extração só começa com a CPU abaixo do alvo, memória livre acima do mínimo e o disco mais ocupado abaixo do limite (padrão 70% de CPU, 2 GB de RAM e 90% de disco, ajustáveis em **Configurações → Depois do download**). No Windows, a ocupação vem do contador `% Idle Time` de cada disco físico. Disco em 100% desliga esse critério. No modo fixo, escolha de 1 a 16. Para manter os originais, deixe a opção de apagar desligada. As opções de lixeira e exclusão incluem volumes contíguos identificados no próprio pacote. O programa verifica o espaço disponível antes de extrair e a cada 200 ms durante a extração. Se o espaço cair abaixo da margem configurada, ele interrompe o 7-Zip, descarta a saída temporária e mantém os originais.

A extração tenta a senha do pacote e depois as senhas cadastradas em **Contas**. Uma pasta temporária recebe o conteúdo. Se o Defender estiver ativado, o programa só libera os arquivos extraídos após uma resposta limpa. A pasta de saída termina em ` - extraído`. Se ela já existir, a extração para sem sobrescrever o conteúdo.

No Windows x64, o Riverhaul baixa o yt-dlp e o FFmpeg sozinho no primeiro vídeo, se eles não estiverem no PATH. Para atualizar, use **Instalar ou atualizar** nas configurações. O atualizador usa publicações de `yt-dlp/yt-dlp` e `FFmpeg-Builds/FFmpeg-Builds`, verifica tamanho e SHA-256 disponíveis na API do GitHub e instala em `media-tools`. O hash vem da mesma origem do arquivo.

Salve a altura máxima, o contêiner, o codec e os idiomas. Use `pt` para legendas em português. O aplicativo usa a predefinição nos domínios listados em `crates/vz-engine/src/video.rs` quando não existe plugin dedicado. Use **Vídeo** em **Adicionar links** para escolher um formato específico para os pacotes adicionados. As legendas podem ser embutidas ou gravadas em SRT separado, quando disponíveis. Uma transferência do yt-dlp pausada reinicia ao continuar.

O link de uma playlist do YouTube (`youtube.com/playlist?list=…`) vira um pacote com todos os vídeos. O link de um vídeo aberto dentro da playlist baixa só o vídeo. Para uma playlist privada, salve antes a conta do YouTube.

## API e CLI

Ligue **API local** e reinicie o programa. O padrão é `127.0.0.1:9765`. A CLI lê a porta e o token do mesmo perfil. Exemplo em PowerShell com o desktop aberto

```powershell
.\target\debug\vz.exe plugins
.\target\debug\vz.exe add https://github.com/rust-lang/rust/blob/master/README.md
.\target\debug\vz.exe downloads
.\target\debug\vz.exe search README
.\target\debug\vz.exe start 1
.\target\debug\vz.exe pause 1
.\target\debug\vz.exe now 1
.\target\debug\vz.exe order remaining_asc
.\target\debug\vz.exe top 1
.\target\debug\vz.exe limit 1 2,5
.\target\debug\vz.exe stats
```

Substitua 1 pelo ID retornado. `top`, `up`, `down` e `bottom` mudam a ordem da fila; `limit` recebe MB/s, e 0 tira o limite. A API exige `Authorization: Bearer <token>`. Consulte [OpenAPI](openapi.json). O WebSocket `/events` envia objetos JSON. Ao receber `resync`, consulte `/downloads` de novo.

O Click'n'Load usa outra porta local, 9666. Aceita `/jdcheck.js`, `/flash/add` e `/flash/addcrypted2` com chave hexadecimal literal. O programa pede confirmação e nunca executa o JavaScript recebido. Para desligar, desmarque a opção e reinicie.

## Celular

O cliente móvel é uma página responsiva servida pelo próprio Riverhaul. O serviço remoto fica desligado enquanto `remote_bind` estiver ausente. Para habilitar, coloque um certificado TLS confiável pelo celular em `remote.crt` e a chave privada em `remote.key`, ambos PEM na pasta de dados. Use um certificado válido para o endereço de acesso. Exemplo de campos na raiz de `config.toml`

```toml
remote_bind = "192.168.1.10:9766"
remote_origin = "https://riverhaul.example.org:9766"
```

Use o IP da interface local e um nome que aponte para ela. Reinicie, abra **Contas**, clique em **Parear celular** e leia o QR em até dois minutos. Cada código vale uma vez. A autorização do navegador dura na aba. Reiniciar o desktop invalida as sessões móveis. O botão **Desconectar** limpa a sessão da aba. Não compartilhe capturas do QR.

## Busca e estatísticas

**Estatísticas** mostra bytes de hoje, dos últimos sete dias e do mês, velocidade média por host, conclusões, falhas e economia com duplicados. A estimativa de tempo compara transferências segmentadas com amostras anteriores de uma conexão no mesmo host. Sem base de comparação, a economia não é contabilizada. Falhas e economias começam a ser registradas a partir da migração.

A busca FTS5 usa prefixos de palavras, com até 500 resultados na fila e no histórico. Há filtros de falha, data e tamanho. O histórico registra os downloads concluídos. Um download ainda na fila pode constar também no histórico.

## Registro de atividade

`logs/riverhaul.log`, na pasta de dados, guarda o início e o fim de cada download, os motivos de falha, os avisos e as mensagens dos plugins. O arquivo gira a cada 1 MB e ficam os quatro anteriores. O horário é UTC. Os links entram sem usuário, consulta e fragmento, onde costumam ficar tokens e chaves. Os nomes dos arquivos aparecem, então confira antes de publicar. Abra a pasta em **Configurações → Registro de atividade**.

## Porte e testes

```powershell
.\target\debug\jd-port.exe inventory .\fontes-java > inventario.jsonl
.\target\debug\jd-port.exe convert .\fontes-java\Exemplo.java > rascunho.js
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

O inventário usa tree-sitter-java e identifica candidatos a domínio e expressão regular, classe-base e métodos de limite. A conversão gera um rascunho com marcadores `TODO(port)`. Revise o código e os créditos antes de instalá-lo. O teste externo usa variáveis `RIVERHAUL_LIVE_<ID>` com URLs públicas, para os plugins JavaScript e para as configurações nativas. O workflow semanal cobre GitHub, GitLab, GitLab Inria, Arch Linux, KDE Invent, freedesktop.org, Debian Salsa, Framagit, VideoLAN, WineHQ, Codeberg, Gitea, Forgejo, Bitbucket, Hugging Face, arXiv, Pastebin, Zenodo e Internet Archive. Os demais hosts dependem de links públicos informados na hora (por exemplo `RIVERHAUL_LIVE_MEGA`, `RIVERHAUL_LIVE_PIXELDRAIN`, `RIVERHAUL_LIVE_GOFILE`) porque os arquivos de teste expiram.

```powershell
$env:RIVERHAUL_LIVE_GITHUB = "https://github.com/rust-lang/rust/blob/master/README.md"
cargo test -p vz-plugins builtin::tests::live -- --ignored --nocapture
```

Os testes de extração, mídia e TLS usam, respectivamente, 7-Zip e WinRAR, yt-dlp com FFmpeg e FFprobe, e OpenSSL. Eles retornam sem executar a parte externa quando os utilitários não estão instalados.

Para publicar um catálogo assinado, gere uma chave com `jd-port catalog-key`, guarde a semente exibida e assine os módulos JavaScript com `jd-port catalog REVISAO PASTA_DE_PLUGINS saida.json` usando a variável `RIVERHAUL_CATALOG_KEY`. A chave pública exibida vai para `plugin_public_key`; o JSON assinado deve ser servido em `plugin_feed`.

## Pendências do roadmap

Ainda faltam a validação pública dos hosts restantes e da popularidade dos 50 primeiros e a publicação de um catálogo oficial assinado (a ferramenta de assinatura já existe, mas não há servidor padrão). A consulta de conta existe para o Pixeldrain; os outros hosts precisam de `account` no plugin. O cliente móvel precisa de validação em aparelhos físicos.
