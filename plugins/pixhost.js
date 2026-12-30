// Pixhost: imagens (/show/<dir>/<arquivo>), galerias (/gallery/<id>) e
// miniaturas do CDN (t<N>.pixhost.to/thumbs/… vira img<N>.pixhost.to/images/…).

const HOST = "https?://(?:www\\.)?pixhost\\.(?:to|org)";

export const manifest = {
  id: "pixhost",
  name: "Pixhost",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["pixhost.to", "pixhost.org"],
  patterns: [`${HOST}/show/\\d+/[^/?#]+`, "https?://t\\d+\\.pixhost\\.to/thumbs/\\d+/[^/?#]+"],
  listPatterns: [`${HOST}/gallery/[A-Za-z0-9]+`],
  maxConnections: { free: 4 },
};

const ROOT = "https://pixhost.to";

function get(ctx, url) {
  const r = ctx.http.get(url, { headers: { Referer: ROOT + "/" } });
  if (r.status === 404) ctx.offline("removido");
  if (!r.ok) throw new Error("o Pixhost respondeu HTTP " + r.status);
  return r;
}

export async function resolve(link, ctx) {
  const thumb = link.url.match(/^https?:\/\/t(\d+)\.pixhost\.to\/thumbs\/(\d+\/[^/?#]+)/i);
  if (thumb) return { url: `https://img${thumb[1]}.pixhost.to/images/${thumb[2]}`, headers: { Referer: ROOT + "/" } };
  const path = ctx.regex(link.url, /\/show\/(\d+\/[^/?#]+)/);
  const r = get(ctx, `${ROOT}/show/${path}`);
  const src = ctx.html.attr(r.text, "img#image", "src") || ctx.regex(r.text, /"contentUrl":"([^"]+)"/);
  if (!src) throw new Error("a página do Pixhost não mostra a imagem");
  const name =
    (ctx.html.text(r.text, "h1") || "").trim() ||
    ctx.html.attr(r.text, 'meta[property="og:image:alt"]', "content") ||
    undefined;
  return { url: ctx.url.join(r.url, src), name, headers: { Referer: r.url } };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/gallery\/([A-Za-z0-9]+)/);
  const r = get(ctx, `${ROOT}/gallery/${id}`);
  const title = (ctx.html.text(r.text, "h1") || "").trim();
  const items = [];
  const seen = new Set();
  for (const a of ctx.html.select(r.text, '.images a[href*="/show/"]')) {
    const url = ctx.url.join(r.url, a.attrs.href);
    if (seen.has(url)) continue;
    seen.add(url);
    const img = ctx.html.first(a.html, "img");
    items.push({ url, name: (img && img.attrs.alt) || undefined });
  }
  if (!items.length) ctx.offline("galeria vazia ou removida");
  return { package: title || id, items };
}
