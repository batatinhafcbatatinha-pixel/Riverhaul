// Postimages (postimg.cc, postimages.org, pixxxels.cc): imagens
// (/<id>, /image/<id>) e galerias (/gallery/<id>). Tudo vai para postimg.cc,
// o único domínio que ainda abre as páginas. A galeria vem de /json?action=list
// e traz o link direto (i.postimg.cc) de cada imagem.

const HOST = "https?://(?:www\\.)?(?:postimg|postimages|pixxxels)\\.(?:cc|org)";

export const manifest = {
  id: "postimg",
  name: "Postimages",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["postimg.cc", "postimages.org", "pixxxels.cc", "postimg.org"],
  patterns: [`${HOST}/(?:image/)?[A-Za-z0-9]+/?(?:[?#]|$)`, "https?://i\\.(?:postimg|pixxxels)\\.cc/"],
  listPatterns: [`${HOST}/gallery/[A-Za-z0-9]+`],
  maxConnections: { free: 4 },
};

const ROOT = "https://postimg.cc";
const MAX_PAGES = 50;

export async function resolve(link, ctx) {
  // Link direto do CDN: já é o arquivo.
  if (/^https?:\/\/i\.(?:postimg|pixxxels)\.cc\//i.test(link.url)) return link.url;
  const path = ctx.regex(link.url, /\.(?:cc|org)\/((?:image\/)?[A-Za-z0-9]+)/);
  const r = ctx.http.get(`${ROOT}/${path}`, { headers: { Referer: ROOT + "/" } });
  if (r.status === 404) ctx.offline("imagem removida");
  if (!r.ok) throw new Error("o Postimages respondeu HTTP " + r.status);
  const url =
    ctx.html.attr(r.text, "a#download", "href") ||
    ctx.html.attr(r.text, ".controls > nobr > a", "href") ||
    ctx.html.attr(r.text, 'meta[property="og:image"]', "content");
  if (!url) throw new Error("a página do Postimages não mostra a imagem");
  let name;
  try {
    name = decodeURIComponent(url.split("?")[0].split("/").pop());
  } catch (_) {}
  return { url, name: name || undefined };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/gallery\/([A-Za-z0-9]+)/);
  const page = ctx.http.get(`${ROOT}/gallery/${id}`, { headers: { Referer: ROOT + "/" } });
  if (page.status === 404) ctx.offline("galeria removida");
  const title = (ctx.html.attr(page.text, 'meta[property="og:title"]', "content") || "")
    .replace(/\s*—\s*Postimages\s*$/, "")
    .trim();
  const items = [];
  for (let n = 1; n <= MAX_PAGES; n++) {
    const r = ctx.http.get(`${ROOT}/json?action=list&page=${n}&album=${encodeURIComponent(id)}`, {
      headers: { Referer: `${ROOT}/gallery/${id}`, Accept: "application/json" },
    });
    let j;
    try {
      j = r.json();
    } catch (_) {
      throw new Error("o Postimages respondeu HTTP " + r.status);
    }
    if (j.error) {
      if (j.error.code === 404) ctx.offline("galeria removida");
      throw new Error("o Postimages recusou: " + (j.error.message || "erro"));
    }
    // [token, id da página, nome, extensão, largura, altura, link direto, …]
    for (const e of j.images || []) {
      const name = e[3] ? `${e[2]}.${e[3]}` : e[2];
      const direct = typeof e[6] === "string" && /^https?:\/\//.test(e[6]) ? e[6] : null;
      items.push(direct ? { url: direct + "?dl=1", name } : { url: `${ROOT}/${e[1]}`, name });
    }
    if (!j.has_page_next) break;
  }
  if (!items.length) ctx.offline("galeria vazia ou removida");
  return { package: title || id, items };
}
