// imgbox: imagens (imgbox.com/<id>), galerias (/g/<id>) e links do CDN
// (thumbs*.imgbox.com/…_t.ext vira images*.imgbox.com/…_o.ext, o original).
// Desde a queda do provedor (dez/2026) o CDN devolve uma imagem de aviso de
// 8091 bytes para as imagens antigas; isso é tratado como "indisponível".

const CDN = "https?://(?:thumbs|images)\\d*\\.imgbox\\.com/[0-9a-f]{2}/[0-9a-f]{2}/[A-Za-z0-9]{8}_\\w+\\.\\w+";

export const manifest = {
  id: "imgbox",
  name: "imgbox",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["imgbox.com"],
  patterns: [`https?://(?:www\\.|i\\.)?imgbox\\.com/[A-Za-z0-9]{8}(?:[./?#]|$)`, CDN],
  listPatterns: [`https?://(?:www\\.)?imgbox\\.com/g/[A-Za-z0-9]+`],
  maxConnections: { free: 4 },
};

const ROOT = "https://imgbox.com";
// Tamanho da imagem "Thumbnail Temporarily Unavailable" que o CDN serve.
const PLACEHOLDER = "8091";

// Original a partir de qualquer link do CDN (miniatura ou não).
function original(url) {
  const m = url.match(/^https?:\/\/(?:thumbs|images)(\d*)\.imgbox\.com\/([0-9a-f]{2}\/[0-9a-f]{2}\/[A-Za-z0-9]{8})_\w+\.(\w+)/i);
  return m ? `https://images${m[1]}.imgbox.com/${m[2]}_o.${m[3]}` : url;
}

// O site responde 503 "under heavy load (queue full)" quando está cheio:
// espera um pouco e tenta de novo.
function get(ctx, url) {
  let r;
  for (let i = 0; i < 3; i++) {
    r = ctx.http.get(url, { headers: { Referer: ROOT + "/" } });
    if (r.status !== 503) return r;
    ctx.wait(5);
  }
  if (/heavy load/i.test(r.text)) throw new Error("o imgbox está sobrecarregado; tente mais tarde");
  return r;
}

function checkPlaceholder(ctx, url) {
  const h = ctx.http.head(url, { headers: { Referer: ROOT + "/" } });
  if (h.status === 404) ctx.offline("removida");
  if (h.ok && h.header("content-length") === PLACEHOLDER && /jpeg/i.test(h.header("content-type") || "")) {
    throw new Error("o imgbox ainda não restaurou esta imagem; tente mais tarde");
  }
}

export async function resolve(link, ctx) {
  let url;
  let name;
  if (/^https?:\/\/(?:thumbs|images)\d*\.imgbox\.com\//i.test(link.url)) {
    url = original(link.url);
  } else {
    const id = ctx.regex(link.url, /imgbox\.com\/([A-Za-z0-9]{8})/);
    const r = get(ctx, `${ROOT}/${id}`);
    if (r.status === 404 || r.text.includes("does not exist")) ctx.offline("imagem removida");
    if (!r.ok) throw new Error("o imgbox respondeu HTTP " + r.status);
    url =
      ctx.html.attr(r.text, 'meta[property="og:image"]', "content") ||
      ctx.html.attr(r.text, 'a[href*="?download=true"]', "href");
    if (!url) throw new Error("a página do imgbox não mostra a imagem");
    url = original(url.replace(/\?download=true$/, ""));
    // Nome original, quando a página o mostra (img dentro de .image-container).
    name = ctx.regex(r.text, /class="image-container"[^>]*>\s*<img[^>]*\stitle="([^"]+)"/) || undefined;
  }
  checkPlaceholder(ctx, url);
  return { url, name, headers: { Referer: ROOT + "/" } };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/g\/([A-Za-z0-9]+)/);
  const r = get(ctx, `${ROOT}/g/${id}`);
  if (r.status === 404 || r.text.includes("could not be found")) ctx.offline("galeria removida");
  if (!r.ok) throw new Error("o imgbox respondeu HTTP " + r.status);
  // <h1>Título - 2 images</h1>
  const title = (ctx.html.text(r.text, "h1") || "").replace(/\s+-\s+\d+\s+images?\s*$/i, "").trim();
  const items = [];
  const seen = new Set();
  for (const a of ctx.html.select(r.text, "#gallery-view-content a")) {
    const key = ctx.regex(a.attrs.href || "", /^\/([A-Za-z0-9]{8})$/);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    items.push(`${ROOT}/${key}`);
  }
  if (!items.length) ctx.offline("galeria vazia ou removida");
  return { package: title || id, items };
}
