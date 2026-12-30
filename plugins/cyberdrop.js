// Cyberdrop: arquivos (/f/, /e/) e álbuns (/a/). O link final vem da API
// (info → auth_url → url com token) e expira; é pedido a cada download.

const HOST = "https?://(?:www\\.)?cyberdrop\\.(?:cr|me|to|cc)";

export const manifest = {
  id: "cyberdrop",
  name: "Cyberdrop",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["cyberdrop.cr", "cyberdrop.me", "cyberdrop.to", "cyberdrop.cc"],
  patterns: [`${HOST}/[fe]/[^/?#]+`],
  listPatterns: [`${HOST}/a/[^/?#]+`],
  maxConnections: { free: 4 },
};

const API = "https://api.cyberdrop.cr/api/file";
const SITE = "https://cyberdrop.cr";
const HEADERS = { Referer: SITE + "/", Origin: SITE, Accept: "application/json" };

function json(ctx, url) {
  const r = ctx.http.get(url, { headers: HEADERS });
  if (r.status === 404) ctx.offline("removido");
  if (!r.ok) throw new Error("o Cyberdrop respondeu HTTP " + r.status);
  return r.json();
}

export async function resolve(link, ctx) {
  const slug = ctx.regex(link.url, /\/[fe]\/([^/?#]+)/);
  const info = json(ctx, `${API}/info/${encodeURIComponent(slug)}`);
  const auth = json(ctx, info.auth_url || `${API}/auth/${encodeURIComponent(slug)}`);
  if (!auth.url) throw new Error("o Cyberdrop não liberou o link");
  return { url: auth.url, name: info.name || undefined, headers: { Referer: SITE + "/" } };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/a\/([^/?#]+)/);
  const r = ctx.http.get(`${SITE}/a/${id}`, { headers: { Referer: SITE + "/" } });
  if (r.status === 404) ctx.offline("álbum removido");
  if (!r.ok) throw new Error("o Cyberdrop respondeu HTTP " + r.status);
  const title = (ctx.html.attr(r.text, 'meta[property="og:title"]', "content") || "")
    .replace(/^Album:\s*/i, "")
    .replace(/\s*\[[^\]]*\]\s*\|\s*CyberDrop\s*$/i, "")
    .replace(/\s*\|\s*CyberDrop\s*$/i, "")
    .trim();
  const seen = new Map();
  for (const a of ctx.html.select(r.text, 'a[href^="/f/"]')) {
    const slug = a.attrs.href.slice(3).split(/[?#]/)[0];
    const name = a.attrs.title || "";
    if (!seen.has(slug) || (name && !seen.get(slug))) seen.set(slug, name);
  }
  if (!seen.size) ctx.offline("álbum vazio ou removido");
  return {
    package: title || id,
    items: [...seen].map(([slug, name]) => ({ url: `${SITE}/f/${slug}`, name: name || undefined })),
  };
}
