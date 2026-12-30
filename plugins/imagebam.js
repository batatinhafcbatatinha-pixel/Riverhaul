// ImageBam: imagens (/view/M…, /image/<hex>), galerias (/gallery/<id>,
// /view/G…) e links do CDN (thumbs*/images*.imagebam.com). A página pede o
// cookie da tela de aviso (nsfw_inter/sfw_inter) e o CDN, o Referer da página.
// Desde a queda do provedor (dez/2026) as imagens antigas não aparecem na
// página e o CDN devolve uma imagem de aviso; isso é tratado como "indisponível".

const HOST = "https?://(?:www\\.)?imagebam\\.com";
const CDN = "https?://(?:images|thumbs)\\d*\\.imagebam\\.com/";

export const manifest = {
  id: "imagebam",
  name: "ImageBam",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["imagebam.com"],
  patterns: [`${HOST}/(?:image/[0-9a-f]+|view/M[A-Za-z0-9]+)`, CDN],
  listPatterns: [`${HOST}/(?:gallery/[A-Za-z0-9]+|view/G[A-Za-z0-9]+)`],
  maxConnections: { free: 4 },
};

const ROOT = "https://www.imagebam.com";
const COOKIE = "nsfw_inter=1; sfw_inter=1";
// Tamanho da imagem de aviso que o CDN serve no lugar das antigas.
const PLACEHOLDER = "7739";

function get(ctx, url) {
  const r = ctx.http.get(url, { headers: { Cookie: COOKIE, Referer: ROOT + "/" } });
  if (r.status === 404) ctx.offline("removido");
  if (!r.ok) throw new Error("o ImageBam respondeu HTTP " + r.status);
  return r;
}

function checkPlaceholder(ctx, url, referer) {
  const h = ctx.http.head(url, { headers: { Referer: referer } });
  if (h.status === 404) ctx.offline("removida");
  if (h.ok && h.header("content-length") === PLACEHOLDER && /jpeg/i.test(h.header("content-type") || "")) {
    throw new Error("o ImageBam ainda não restaurou esta imagem; tente mais tarde");
  }
}

// Link da página a partir da miniatura: …/xx/xx/xx/MEXXXX_t.png → /view/MEXXXX;
// antigas …/50252/<hex>.jpg → /image/<hex>.
function pageFromThumb(src) {
  let m = src.match(/\/[0-9a-f]{2}\/[0-9a-f]{2}\/[0-9a-f]{2}\/(M[A-Za-z0-9]+)_t\.\w+/i);
  if (m) return `${ROOT}/view/${m[1]}`;
  m = src.match(/\/\d+\/([0-9a-f]+)\.\w+$/i);
  if (m) return `${ROOT}/image/${m[1]}`;
  return null;
}

export async function resolve(link, ctx) {
  let url;
  let name;
  let stem;
  const cdn = link.url.match(/^https?:\/\/(?:images|thumbs)(\d*)\.imagebam\.com\/((?:[0-9a-f]{2}\/){3})([A-Za-z0-9]+?)(?:_[a-z])?\.(\w+)/i);
  if (cdn) {
    // Miniatura ou original no CDN: monta o original sem abrir a página.
    stem = cdn[3];
    const suffix = /^M/i.test(stem) ? "_o" : "";
    url = `https://images${cdn[1] || "3"}.imagebam.com/${cdn[2]}${stem}${suffix}.${cdn[4]}`;
  } else {
    // Miniatura antiga (thumbs*/<n>/<hex>.jpg) aponta para a página /image/<hex>.
    const page = /^https?:\/\/[^/]*imagebam\.com\/(?:image|view)\//i.test(link.url) ? link.url : pageFromThumb(link.url);
    stem = page && ctx.regex(page, /\/(?:image|view)\/([A-Za-z0-9]+)/);
    if (!stem) throw new Error("link do ImageBam não reconhecido");
    const path = /^M/.test(stem) ? `/view/${stem}` : `/image/${stem}`;
    const r = get(ctx, ROOT + path);
    const img =
      ctx.html.first(r.text, "img.main-image") ||
      ctx.html.select(r.text, "img[src]").find((i) => /^https?:\/\/images\d*\.imagebam\.com\//i.test(i.attrs.src));
    if (!img) {
      if (/Service update/i.test(r.text)) {
        throw new Error("o ImageBam está em manutenção e não mostra esta imagem agora");
      }
      ctx.offline("imagem removida");
    }
    url = img.attrs.src;
    name = img.attrs.alt || undefined;
  }
  const referer = `${ROOT}/view/${stem}`;
  checkPlaceholder(ctx, url, referer);
  return { url, name, headers: { Referer: referer } };
}

export async function expand(link, ctx) {
  const path = ctx.regex(link.url, /imagebam\.com(\/(?:gallery|view)\/[A-Za-z0-9]+)/);
  let r = get(ctx, ROOT + path);
  const title = (ctx.html.text(r.text, "#gallery-name") || "").trim();
  const items = [];
  const seen = new Set();
  for (let n = 0; n < 50; n++) {
    for (const a of ctx.html.select(r.text, "a.thumbnail")) {
      const img = ctx.html.first(a.html, "img");
      const url = (img && pageFromThumb(img.attrs.src || "")) || ctx.url.join(r.url, a.attrs.href || "");
      if (!url || seen.has(url)) continue;
      seen.add(url);
      const name = (ctx.html.text(a.html, ".title") || "").trim();
      items.push({ url, name: name || undefined });
    }
    const next = ctx.html.attr(r.text, 'a[rel="next"]', "href");
    if (!next) break;
    r = get(ctx, ctx.url.join(r.url, next));
  }
  if (!items.length) ctx.offline("galeria vazia ou removida");
  return { package: title || path.split("/").pop(), items };
}
