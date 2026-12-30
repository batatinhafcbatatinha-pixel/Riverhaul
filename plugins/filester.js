// Filester (filester.me / filester.gg): arquivos (/d/) e pastas (/f/).
// O link final vem da API pública (servidor + token, válido por 30 min).

const HOST = "https?://(?:www\\.)?filester\\.(?:me|gg|cc)";

export const manifest = {
  id: "filester",
  name: "Filester",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["filester.me", "filester.gg", "filester.cc"],
  patterns: [`${HOST}/d/[^/?#]+`],
  listPatterns: [`${HOST}/f/[^/?#]+`],
  maxConnections: { free: 4 },
};

const origin = (url) => url.match(/^https?:\/\/[^/]+/)[0];

function unescapeHtml(t) {
  return (t || "")
    .replace(/&#(\d+);/g, (_, n) => String.fromCharCode(Number(n)))
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

export async function resolve(link, ctx) {
  const base = origin(link.url);
  const slug = ctx.regex(link.url, /\/d\/([^/?#]+)/);
  const r = ctx.http.post(`${base}/v2/api/public/download`, {
    json: { file_slug: slug },
    headers: { Referer: `${base}/d/${slug}`, Origin: base, Accept: "application/json" },
  });
  let j = {};
  try {
    j = r.json();
  } catch (_) {
    throw new Error("o Filester respondeu HTTP " + r.status);
  }
  if (r.status === 404 || /not found/i.test(j.error || j.message || "")) ctx.offline("removido");
  if (!j.success || !j.server || !j.file || !j.token) {
    throw new Error("o Filester não liberou o link: " + (j.error || j.message || "HTTP " + r.status));
  }
  const path = j.file.split("/").map(encodeURIComponent).join("/");
  let name = j.name || undefined;
  try {
    if (name) name = decodeURIComponent(name);
  } catch (_) {
    // nome com "%" solto: fica como veio
  }
  return {
    url: `${j.server}/v2/${path}?token=${encodeURIComponent(j.token)}&download=true`,
    name,
    headers: { Referer: `${base}/d/${slug}` },
  };
}

export async function expand(link, ctx) {
  const base = origin(link.url);
  const id = ctx.regex(link.url, /\/f\/([^/?#]+)/);
  let title = "";
  const items = [];
  const seen = new Set();
  for (let page = 1; page <= 100; page++) {
    const r = ctx.http.get(`${base}/f/${id}${page > 1 ? "?page=" + page : ""}`);
    if (r.status === 404) ctx.offline("pasta removida");
    if (!r.ok) throw new Error("o Filester respondeu HTTP " + r.status);
    if (!title) title = unescapeHtml(ctx.regex(r.text, /<title>([^<]*?)\s*\|\s*filester/i) || "");
    let fresh = 0;
    for (const el of ctx.html.select(r.text, "div.file-item")) {
      const slug = ctx.regex(el.attrs.onclick || "", /\/d\/([^'"]+)/);
      if (!slug || seen.has(slug)) continue;
      seen.add(slug);
      fresh++;
      items.push({
        url: `${base}/d/${slug}`,
        name: el.attrs["data-name"] || undefined,
        size: Number(el.attrs["data-size"]) || undefined,
      });
    }
    if (!fresh || !/[?&]page=\d+/.test(r.text)) break;
  }
  if (!items.length) ctx.offline("pasta vazia ou removida");
  return { package: title || id, items };
}
