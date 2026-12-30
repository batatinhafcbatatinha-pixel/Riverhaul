// ImgBB (ibb.co): imagens (ibb.co/<id>) e álbuns (ibb.co/album/<id>).
// O álbum traz cada imagem num atributo data-object (JSON com o link do
// original, nome e tamanho); as páginas seguintes vêm de data-pagination="next".
// Links diretos do CDN (i.ibb.co) passam sem mudança.

const HOST = "https?://(?:www\\.)?(?:ibb\\.co|imgbb\\.com)";

export const manifest = {
  id: "imgbb",
  name: "ImgBB",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["ibb.co", "imgbb.com"],
  patterns: [`${HOST}/[A-Za-z0-9]+/?(?:[?#]|$)`, "https?://i\\.ibb\\.co/"],
  listPatterns: [`${HOST}/album/[A-Za-z0-9]+`],
  maxConnections: { free: 4 },
};

const ROOT = "https://ibb.co";
const MAX_PAGES = 50;

function page(ctx, url) {
  const r = ctx.http.get(url, { headers: { Referer: ROOT + "/" } });
  if (r.status === 404) ctx.offline("removido");
  if (!r.ok) throw new Error("o ImgBB respondeu HTTP " + r.status);
  return r;
}

// Álbum com senha (Chevereto): formulário com auth_token + content-password.
function unlock(ctx, link, r) {
  if (!/name="content-password"/.test(r.text)) return r;
  if (!link.password) ctx.needPassword("o álbum do ImgBB tem senha");
  const token = ctx.html.attr(r.text, 'input[name="auth_token"]', "value") || "";
  const r2 = ctx.http.post(r.url, {
    form: { auth_token: token, "content-password": link.password },
    headers: { Referer: r.url, Origin: ROOT },
  });
  if (/name="content-password"/.test(r2.text)) throw new Error("senha do álbum errada");
  return r2;
}

export async function resolve(link, ctx) {
  if (/^https?:\/\/i\.ibb\.co\//i.test(link.url)) return link.url;
  const id = ctx.regex(link.url, /(?:ibb\.co|imgbb\.com)\/([A-Za-z0-9]+)/);
  const r = page(ctx, `${ROOT}/${id}`);
  const a = ctx.html.first(r.text, "a.btn-download[href]");
  const url = (a && a.attrs.href) || ctx.html.attr(r.text, 'meta[property="og:image"]', "content");
  if (!url) throw new Error("a página do ImgBB não mostra a imagem");
  return { url, name: (a && a.attrs.download) || undefined };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/album\/([A-Za-z0-9]+)/);
  let r = unlock(ctx, link, page(ctx, `${ROOT}/album/${id}`));
  const title = (ctx.html.attr(r.text, 'meta[property="og:title"]', "content") || "").trim();
  const items = [];
  const seen = new Set();
  for (let n = 0; n < MAX_PAGES; n++) {
    for (const raw of ctx.regexAll(r.text, /data-object='([^']+)'/g)) {
      let o;
      try {
        o = JSON.parse(decodeURIComponent(raw));
      } catch (_) {
        continue;
      }
      const img = o.image || {};
      const url = img.url || o.url;
      if (!url || seen.has(o.id_encoded || url)) continue;
      seen.add(o.id_encoded || url);
      items.push({
        url,
        name: img.filename || o.filename || undefined,
        size: Number(img.size) || undefined,
      });
    }
    const next = ctx.html.attr(r.text, 'a[data-pagination="next"]', "href");
    if (!next) break;
    r = page(ctx, ctx.url.join(r.url, next));
  }
  if (!items.length) ctx.offline("álbum vazio ou removido");
  return { package: title || id, items };
}
