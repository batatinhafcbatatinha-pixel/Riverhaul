# Como criar um plugin

Um plugin ensina o Riverhaul a baixar de um site: recebe o link que você colou
(`https://site.com/f/abc`) e devolve o endereço que realmente baixa o arquivo.
Plugins de pasta, galeria ou álbum também podem transformar um link em vários.

Para instalar arquivos JavaScript locais, ative **Configurações → Modo desenvolvedor** e reinicie. Depois disso não precisa compilar nem reiniciar o
programa: salve o arquivo e ele passa a valer na hora.

## Onde ficam

| Sistema | Pasta |
|---|---|
| Windows | `%APPDATA%\Riverhaul\plugins\` |
| Linux | `~/.config/Riverhaul/plugins/` |
| macOS | `~/Library/Application Support/Riverhaul/plugins/` |

O botão **Plugins → Abrir pasta de plugins** abre a pasta certa.
Cada plugin é um arquivo `.js`. Um plugin da pasta com o mesmo `id` de um
plugin embutido substitui o embutido. Para voltar ao embutido, apague o arquivo.

Ao salvar:

- se o plugin estiver certo, aparece "Plugin carregado: Nome 1.0.0";
- se tiver erro, aparece o arquivo, a linha e o motivo, e **a versão anterior
  continua funcionando** até você corrigir;
- downloads em andamento terminam com a versão com que começaram.

## O menor plugin possível

```js
export const manifest = {
  id: "exemplo",                      // letras minúsculas, números, - e _
  name: "Exemplo",
  version: "1.0.0",
  author: "você",
  domains: ["exemplo.com"],
  patterns: ["https?://(www\\.)?exemplo\\.com/f/\\w+"],
};

export async function resolve(link, ctx) {
  const page = await ctx.http.get(link.url);
  return ctx.html.attr(page.text, "a#download", "href");
}
```

## Manifesto

| Campo | Obrigatório | Para quê |
|---|---|---|
| `id` | sim | Identificador estável. Dois plugins não podem ter o mesmo. |
| `name` | não | Nome mostrado nas Configurações (padrão: o `id`). |
| `version` | sim | Mostrado ao recarregar; use `1.0.0`, `1.0.1`… |
| `author` | não | |
| `domains` | sim | Domínios do site, sem `www.` (subdomínios entram junto). Usados nos limites por site. |
| `patterns` | sim* | Expressões regulares das URLs **de um arquivo**. Vão para `resolve`. |
| `listPatterns` | sim* | URLs **de lista** (pasta, álbum, galeria). Vão para `expand`. |
| `maxConnections` | não | `{ free: 1, premium: 8 }`: conexões por arquivo que o site aceita. |
| `maxDownloads` | não | Downloads ao mesmo tempo no site. |
| `needsAccount` | não | O site só funciona com conta (cadastrada em **Contas**). |

\* Pelo menos um dos dois. Os padrões valem para a URL **inteira** a partir do
começo e não diferenciam maiúsculas. Dentro da string JS, a barra invertida é
dobrada: `\\.` para um ponto literal, `\\w` para letra ou número.

## `resolve(link, ctx)`

Recebe `link` = `{ url, name, host, size }` e devolve **uma URL** (string) ou
um objeto:

```js
return {
  url: "https://cdn.site.com/arquivo.zip?token=…",   // obrigatório
  name: "arquivo.zip",               // nome final do arquivo
  headers: { Referer: page.url },    // cabeçalhos para o download
  maxConnections: 2,                 // só para este arquivo
  hash: { algo: "sha256", hex: "…" } // conferido depois do download (md5, sha1, sha256, crc32)
};
```

Os cookies e o navegador (User-Agent) da sessão do plugin vão junto com o
download. Se o site exige estar "logado" na página antes de baixar, isso já
funciona.

## `expand(link, ctx)`

Para pastas, álbuns e galerias. Devolve a lista dos itens:

```js
export async function expand(link, ctx) {
  const album = ctx.http.get(link.url);
  return {
    package: ctx.html.text(album.text, "h1"),            // nome do pacote (opcional)
    items: ctx.html.select(album.text, "a.arquivo").map((a) => ({
      url: ctx.url.join(album.url, a.attrs.href),
      name: a.text,                                       // opcional
      size: undefined,                                    // opcional, em bytes
    })),
  };
}
```

Também pode devolver só um array de URLs. Os itens vão para o Coletor ou para
a fila, como o link original iria. Itens que também são listas são expandidos
de novo, até 3 níveis. Uma lista paginada que não cabe numa chamada pode
terminar com um item `{ url, next: true }`: é a continuação da mesma lista, e
não conta como nível (até 1000 páginas). Se o usuário escolheu um nome de pacote ao colar, os
itens ficam nele.

## O objeto `ctx`

Tudo é síncrono por baixo: `await` funciona, mas não é obrigatório.

### `ctx.http`

```js
const r = ctx.http.get(url, { headers: { Referer: "…" } });
ctx.http.head(url);
ctx.http.post(url, { form: { op: "download2", id } });    // application/x-www-form-urlencoded
ctx.http.post(url, { json: { id } });                      // application/json
ctx.http.post(url, { body: "texto", headers: { "Content-Type": "text/plain" } });
ctx.http.get(url, { followRedirects: false });             // ver o Location em vez de seguir
```

A resposta tem `status`, `ok` (2xx), `url` (final, depois dos redirecionamentos),
`headers` (nomes em minúsculas), `text`, `header(nome)` e `json()`.

Limites: só `http` e `https`; nada de rede local (`localhost`, `192.168.…`);
até 60 requisições por chamada; corpo lido até 8 MB (o plugin lê páginas, não
baixa arquivos). Cada chamada tem cookies próprios.

### `ctx.html`

Seletores CSS sobre o HTML (como `document.querySelectorAll`):

```js
ctx.html.select(html, "a.btn")      // [{ tag, text, html, attrs: { href, … } }]
ctx.html.first(html, "a.btn")       // o primeiro ou null
ctx.html.attr(html, "a.btn", "href")
ctx.html.text(html, "h1")
ctx.html.form(html, "#download-form") // { action, method, fields: { nome: valor } }
```

Para buscar dentro de um elemento, use o `html` dele: `ctx.html.select(el.html, "img")`.

### `ctx.regex`

```js
ctx.regex(text, /token = "(\w+)"/)        // primeiro grupo, ou null
ctx.regex(text, "id=(\\d+)", 0)            // grupo 0 = o trecho inteiro
ctx.regexAll(text, /data-src="([^"]+)"/)  // todos
```

### Outros

```js
ctx.url.join(base, "/relativo")      // URL absoluta
ctx.url.query(url)                   // { chave: valor }
ctx.url.host(url)                    // "site.com"
ctx.base64.decode(s); ctx.base64.encode(s);
ctx.storage.get("token"); ctx.storage.set("token", valor); ctx.storage.remove("token");
ctx.log("mensagem", objeto);         // aparece no terminal e em logs/riverhaul.log
ctx.wait(30);                        // espera do site ("aguarde 30 segundos"), até 600 s
ctx.offline("removido pelo dono");   // encerra: "arquivo indisponível: removido pelo dono"
```

`ctx.storage` guarda JSON só deste plugin (até 256 KB), entre chamadas e
entre execuções do programa.

## Erros

- `throw new Error("mensagem")` ou `ctx.offline(…)`: o download falha com a sua
  mensagem. Escreva para quem vai ler: "o site pediu captcha", não "erro 3".
- Erros de programação (`TypeError`, variável que não existe…) aparecem como
  "plugin x: linha 12: TypeError: …".
- Cada chamada tem até 90 segundos (sem contar `ctx.wait`) e 64 MB de memória.
  Laço infinito é interrompido.

## Segurança

O plugin roda isolado: não tem `import`, `require`, sistema de arquivos,
processos nem acesso à rede fora do `ctx.http`. Cada chamada começa do zero;
só `ctx.storage` passa de uma para outra. Mesmo assim, só instale plugins de
quem você confia: um plugin vê os links que passam por ele.

## Testando

1. Salve o arquivo na pasta de plugins e veja o aviso de carregado ou de erro.
2. Cole um link do site. Se o manifesto reconhece a URL, a captura da área de
   transferência também passa a pegar links do site.
3. Use `ctx.log(…)` e veja as mensagens em `logs/riverhaul.log`, na pasta de dados (**Configurações → Registro de atividade**).

Os plugins embutidos (`plugins/` no repositório) são bons exemplos:
`dropbox.js` (só reescreve a URL), `pixeldrain.js` (API JSON, hash e listas),
`mediafire.js` (página HTML, link embaralhado em base64 e pastas),
`googledrive.js` (formulário de confirmação) e `wetransfer.js` (POST com token CSRF).

## Downloads cifrados e limites temporários

O plugin `mega.js` aceita links públicos de arquivo, pasta, subpasta e arquivo
dentro de pasta. No formato antigo, o sufixo `!ID` seleciona uma subpasta e
`?ID` seleciona um arquivo. Preserve o fragmento após `#` ao colar o link.
Ele contém a chave. Evite compartilhar registros que incluam a URL completa.

O plugin usa `ctx.crypto.aesDecrypt(modo, chave, dados, iv)` com strings
binárias, como as devolvidas por `atob`. Para arquivos cifrados, o resultado
de `resolve` pode incluir `decrypt` com `algo` igual a `aes-128-ctr`, `key`
e `iv` de 32 dígitos hexadecimais cada e `megaMac` opcional de 16 dígitos
hexadecimais.

O motor retoma o download cifrado e decifra em um arquivo temporário ao lado
do original. Reserve espaço para duas cópias. A conferência do MAC ocorre
antes do hash e do antivírus. Se o MAC falhar, a próxima tentativa baixa o
arquivo novamente. Em caso de erro de leitura ou gravação, o motor conserva
os dados cifrados.

Quando o serviço limita a transferência, `ctx.retryLater(segundos, motivo)`
em `resolve` coloca o link em espera e agenda uma nova tentativa.

Quando o site só oferece o vídeo em streaming (HLS/DASH), `ctx.useYtdlp(motivo)`
encerra o `resolve` e o Riverhaul baixa a URL original pelo yt-dlp (instalado sozinho
no primeiro uso, junto com o FFmpeg).

## Catálogo assinado

Para atualizar pela rede, configure `plugin_feed` com uma URL HTTPS e `plugin_public_key` com a chave pública Ed25519 de 32 bytes em Base64 padrão, ambas na raiz de `config.toml`. Obtenha a chave por um canal confiável. A instalação padrão não define servidor de catálogo.

O servidor entrega um JSON com os campos `payload` e `signature` em Base64. Assine os bytes originais do payload antes de convertê-los em Base64. O conteúdo decodificado é um JSON UTF-8 no formato abaixo, com um módulo JavaScript completo em cada string do vetor.

```json
{"revision":1,"plugins":[]}
```

O limite do envelope é 8 MiB, com até 500 módulos e IDs distintos. A revisão é inteira, positiva e crescente. O Riverhaul confere a assinatura antes de compilar os módulos. Se algum falhar ou se a revisão regredir, o conjunto ativo é preservado. O cache `plugins.signed.json` é validado em cada inicialização. Arquivos locais habilitados têm precedência sobre o catálogo e o catálogo tem precedência sobre os embutidos.

O utilitário `jd-port` gera a chave e monta o envelope:

```powershell
target\debug\jd-port.exe catalog-key
# guarde RIVERHAUL_CATALOG_KEY e copie plugin_public_key para config.toml
$env:RIVERHAUL_CATALOG_KEY = "<semente de 32 bytes em hexadecimal ou Base64>"
target\debug\jd-port.exe catalog 1 .\plugins .\catalogo.json
```

Os módulos `.js` da pasta entram em ordem de nome no vetor `plugins`. Sirva o JSON resultante em `plugin_feed` por HTTPS.

## Contas e captcha

`ctx.account` é nulo quando não existe sessão válida para o domínio. Em plugins JavaScript embutidos pode conter `domain` e `premium`. O cliente HTTP aplica cookies da sessão a HTTPS no domínio cadastrado. Plugins assinados e locais não recebem os cookies do cofre.

### `account(link, ctx)`: situação da conta

Opcional. Quando existe, o Riverhaul consulta o site ao salvar ou entrar numa conta, ao abrir o cofre, pelo botão **Conferir nos sites** e a cada 6 horas. `link.url` é `https://<domínio>/` e `link.host` é o domínio da conta; a sessão do cofre já vai nos cookies, mesmo que a validade digitada tenha passado (quem decide é o site). A função só roda em plugins embutidos e com uma conta salva para o domínio.

```js
export async function account(link, ctx) {
  const r = ctx.http.get("https://" + link.host + "/api/me");
  if (r.status === 401) return { valid: false, message: "entre de novo" };
  const me = r.json();
  return {
    valid: true,
    premium: me.plan !== "free",
    expires: me.paidUntil,          // segundos Unix; omita se o site não informa
    trafficLeft: me.bytesLeft,      // bytes; omita se não há limite
    message: "plano " + me.plan,    // aparece embaixo da situação
  };
}
```

O que o site informa substitui o que o usuário digitou: `premium` e `expires` vão para o cofre, e `premium: false` sem `expires` apaga a data. Devolver `null` (ou não exportar a função) deixa a conta como está. Se a consulta lançar erro, o motivo aparece na tela Contas e os dados anteriores ficam. O plugin do Pixeldrain é um exemplo real (`/api/user`).

Quando uma página exige intervenção manual, `ctx.captcha.request()` em `resolve` interrompe a resolução e libera o worker. A tela Contas lista os pedidos. O usuário pode concluir o desafio e fornecer uma URL HTTPS direta ou repetir a resolução.

Com um desafio, `ctx.captcha.request(desafio)` tenta, nesta ordem: o OCR local (captchas de imagem), o navegador interno (captchas de site) e o serviço externo escolhido pelo usuário (2Captcha, Anti-Captcha ou CapSolver). Devolve o texto ou token como string. Se nada resolver, lança o mesmo `VzCaptcha` do pedido manual. `ctx.captcha.solve(desafio)` não cai no fluxo manual: devolve o erro do resolvedor para o plugin.

```js
const token = ctx.captcha.request({
  type: "image", image: "data:image/png;base64,...",
  uppercase: true, max_length: 6
});
ctx.captcha.request({ type: "recaptcha_v2", site_key: "chave", page_url: link.url });
```

Formatos aceitos: `image` (`image` em Base64 ou data URL; opcionais `case_sensitive`, `numeric`, `uppercase`, `min_length`, `max_length`), `recaptcha_v2`, `hcaptcha` e `turnstile` (`page_url`; `site_key` é exigida só pelos serviços externos; `link` opcional). As chaves dos fornecedores ficam no cofre, nunca no arquivo do plugin.

### Navegador interno

Captchas de site (Turnstile, reCAPTCHA, hCaptcha) são abertos num WebView2 numa janela fora da tela, sem nada aparecer para o usuário. O próprio widget roda como num navegador comum; na maioria das vezes o Turnstile passa sem clique. Se o widget pedir interação, o prazo de 60 s esgota e o Riverhaul passa para o serviço externo ou para a janela manual. Uma janela abre por vez. O usuário pode desligar isso em Configurações → CAPTCHA.

O token vale uma vez só. Se a própria página usa o token assim que ele chega (um `callback` que já pede o link), informe em `link` uma expressão regular do link final. Nesse modo o navegador deixa o site seguir o próprio fluxo e devolve, em vez do token, um objeto `{ url, headers }`: o primeiro link da página que casar (ou o download que a página iniciar), com o user-agent e os cookies da sessão do navegador. Os serviços externos continuam devolvendo o token, então trate os dois casos:

```js
const got = ctx.captcha.request({
  type: "turnstile", site_key: "0x4AAA...", page_url: pageUrl,
  link: "^https://exemplo\\.com/download/",
});
if (typeof got === "object") return { url: got.url, headers: got.headers };
// senão é o token: envie como o site faz
```
