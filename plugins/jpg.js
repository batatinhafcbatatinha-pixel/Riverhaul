// JPG (jpg7.cr e os domínios antigos jpg6.su, jpg5.su…, jpg.church,
// jpg.fish(ing), jpg.pet, jpeg.pet), um site Chevereto. Imagens (/img/…),
// álbuns (/a/…, /album/…, com /sub para subálbuns) e perfis (/<usuário>).
// Os domínios antigos estão à venda ou redirecionam; tudo vai para o atual.
// No CDN (simp*.selti-delivery.ru, simp*.jpg*.su) tirar ".md." / ".th." do
// nome dá o original. O link de download às vezes vem cifrado (base64 de hex
// com XOR por uma chave fixa).

const DOMAINS = "jpe?g\\d?\\.(?:cr|su|pet|fish(?:ing)?|church)";
const HOST = `https?://(?:www\\.)?(?:${DOMAINS}|selti-delivery\\.ru)`;

export const manifest = {
  id: "jpg",
  name: "JPG",
  version: "1.0.0",
  author: "Riverhaul",
  domains: [
    "jpg7.cr", "jpg6.su", "jpg5.su", "jpg4.su", "jpg3.su", "jpg2.su", "jpg1.su",
    "jpg.church", "jpg.fishing", "jpg.fish", "jpg.pet", "jpeg.pet", "selti-delivery.ru",
  ],
  patterns: [
    `${HOST}/(?:img|image|video|i)/[^/?#]+`,
    // CDN: simp3.selti-delivery.ru/images/x.md.jpg, simp6.jpg5.su/images3/x.th.png…
    `https?://[\\w-]+\\.(?:${DOMAINS}|selti-delivery\\.ru)/[^?#]*\\.\\w+(?:[?#]|$)`,
  ],
  listPatterns: [
    `${HOST}/a(?:lbum)?/[^/?#]+`,
    // Perfil: /<usuário> ou /<usuário>/albums
    `${HOST}/[\\w.-]+(?:/albums)?/?(?:[?#]|$)`,
  ],
  maxConnections: { free: 2 },
};

const ROOT = "https://jpg7.cr";
const KEY = "seltilovessimpcity@simpcityhatesscrapers";
const MAX_PAGES = 50;

function clean(url) {
  return url.replace(/\.(?:md|th)\.(\w+)(?=$|[?#])/i, ".$1");
}

// Caminho do link no domínio atual.
function onRoot(url) {
  const path = url.replace(/^https?:\/\/[^/]+/i, "").split("#")[0];
  return ROOT + path;
}

function get(ctx, url) {
  const r = ctx.http.get(url, { headers: { Referer: ROOT + "/" } });
  if (r.status === 404) ctx.offline("removido");
  if (!r.ok) throw new Error("o JPG respondeu HTTP " + r.status);
  if (/This domain is for sale/i.test(r.text)) throw new Error("domínio do JPG desativado");
  return r;
}

// Link cifrado: base64 → texto hex → bytes → XOR com KEY.
function decrypt(ctx, s) {
  let hex;
  try {
    hex = ctx.base64.decode(s);
  } catch (_) {
    hex = s;
  }
  if (!/^[0-9a-f]+$/i.test(hex)) hex = s;
  if (!/^[0-9a-f]+$/i.test(hex) || hex.length % 2) return null;
  let out = "";
  for (let i = 0; i < hex.length / 2; i++) {
    out += String.fromCharCode(parseInt(hex.substr(i * 2, 2), 16) ^ KEY.charCodeAt(i % KEY.length));
  }
  try {
    out = decodeURIComponent(escape(out)); // bytes UTF-8 → texto
  } catch (_) {}
  return /^https?:\/\//.test(out) ? out : null;
}

// Álbum com senha: formulário com auth_token + content-password.
function unlock(ctx, link, r) {
  if (!/name="content-password"/.test(r.text)) return r;
  if (!link.password) ctx.needPassword("o álbum do JPG tem senha");
  const token = ctx.html.attr(r.text, 'input[name="auth_token"]', "value") || "";
  const r2 = ctx.http.post(r.url, {
    form: { auth_token: token, "content-password": link.password },
    headers: { Referer: r.url, Origin: ROOT },
  });
  if (/name="content-password"/.test(r2.text)) throw new Error("senha do álbum errada");
  return r2;
}

export async function resolve(link, ctx) {
  // Já é o CDN: só tira o sufixo de miniatura.
  const isPage = /^https?:\/\/(?:www\.)?(?:jpe?g\d?\.[a-z]+|selti-delivery\.ru)\/(?:img|image|video|i)\//i.test(link.url);
  if (!isPage) return { url: clean(link.url), headers: { Referer: ROOT + "/" } };
  const r = get(ctx, onRoot(link.url));
  const ogType = ctx.html.attr(r.text, 'meta[property="og:type"]', "content");
  let url;
  if (ogType === "video") {
    url = ctx.html.attr(r.text, 'meta[property="og:video"]', "content");
  } else {
    url = ctx.html.attr(r.text, 'meta[property="og:image"]', "content") || ctx.regex(r.text, /url: "([^"]+)"/);
    if (!url || /\/loading\.svg$/.test(url)) {
      const a = ctx.html.first(r.text, "a[download][href]");
      const href = a ? a.attrs.href : "";
      url = /^https?:\/\//.test(href) ? href : decrypt(ctx, href);
    }
  }
  if (!url) throw new Error("a página do JPG não mostra a imagem");
  url = clean(ctx.url.join(r.url, url));
  return { url, headers: { Referer: ROOT + "/" } };
}

// Lista os itens (imagens ou álbuns) de uma página Chevereto e das seguintes.
function listPages(ctx, link, url) {
  let r = unlock(ctx, link, get(ctx, url));
  const first = r;
  const out = [];
  const seen = new Set();
  for (let n = 0; n < MAX_PAGES; n++) {
    for (const a of ctx.html.select(r.text, ".list-item-image a[href]")) {
      const href = ctx.url.join(r.url, a.attrs.href);
      if (seen.has(href)) continue;
      seen.add(href);
      out.push(href);
    }
    const next = ctx.html.attr(r.text, 'a[data-pagination="next"]', "href");
    if (!next) break;
    r = get(ctx, ctx.url.join(r.url, next.replace(/\+/g, " ")));
  }
  return { first, urls: out };
}

export async function expand(link, ctx) {
  const url = onRoot(link.url);
  const { first, urls } = listPages(ctx, link, url);
  const title = (ctx.html.attr(first.text, 'meta[property="og:title"]', "content") || "").trim();
  if (!urls.length) ctx.offline("álbum vazio ou removido");
  // Páginas de imagem vão para resolve; álbuns (de perfis e /sub) são expandidos de novo.
  return { package: title || undefined, items: urls };
}
