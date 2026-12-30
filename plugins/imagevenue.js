// ImageVenue: imagens (imagevenue.com/<ID>, /view/o?i=…) e links antigos
// (img<N>.imagevenue.com/img.php?image=…), que redirecionam para a página nova.
// Desde a queda do provedor (dez/2026) as imagens antigas não aparecem na
// página; isso é tratado como "indisponível".

export const manifest = {
  id: "imagevenue",
  name: "ImageVenue",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["imagevenue.com"],
  patterns: [
    "https?://(?:www\\.)?imagevenue\\.com/(?:[A-Z0-9]{8,10}/?(?:[?#]|$)|view/)",
    "https?://img\\d+\\.imagevenue\\.com/(?:img\\.php|loc\\d+/)",
  ],
  maxConnections: { free: 4 },
};

// Imagem de aviso (não encontrada) que o CDN antigo serve.
const PLACEHOLDER = "14396";

function pick(ctx, html) {
  const sel = ["#main-image", ".card-body img", ".col-md-12 > a > img"];
  for (const s of sel) {
    for (const img of ctx.html.select(html, s)) {
      const src = img.attrs.src || img.attrs["data-src"] || "";
      if (!src || /\/(?:loader|icons\/)/.test(src) || /\.svg(?:$|\?)/.test(src)) continue;
      return img;
    }
  }
  return null;
}

export async function resolve(link, ctx) {
  const r = ctx.http.get(link.url.replace(/^http:/i, "https:"), { headers: { Referer: "https://www.imagevenue.com/" } });
  if (r.status === 404) ctx.offline("imagem removida");
  if (!r.ok) throw new Error("o ImageVenue respondeu HTTP " + r.status);
  const img = pick(ctx, r.text);
  if (!img) {
    if (/Service update/i.test(r.text)) {
      throw new Error("o ImageVenue está em manutenção e não mostra esta imagem agora");
    }
    ctx.offline("imagem removida");
  }
  const url = ctx.url.join(r.url, img.attrs.src || img.attrs["data-src"]);
  const h = ctx.http.head(url, { headers: { Referer: r.url } });
  if (h.status === 404 || (h.header("content-length") === PLACEHOLDER && /jpeg/i.test(h.header("content-type") || ""))) {
    ctx.offline("imagem removida");
  }
  return { url, name: img.attrs.alt || undefined, headers: { Referer: r.url } };
}
