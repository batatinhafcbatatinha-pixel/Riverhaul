// Turbo (turbo.cr, turbovid.cr, antigo saint2.su): vídeos (/v/, /d/, /embed/)
// e álbuns (/a/). O link de download é assinado pela API do site e expira;
// por isso é pedido de novo a cada início de download.

const HOST = "https?://(?:[\\w-]+\\.)?(?:turbo(?:vid)?\\.cr|saint2\\.(?:su|cr))";

export const manifest = {
  id: "turbo",
  name: "Turbo",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["turbo.cr", "turbovid.cr", "turbocdn.st", "saint2.su", "saint2.cr"],
  patterns: [`${HOST}/(v|d|embed)/[^/?#]+`],
  listPatterns: [`${HOST}/a/[^/?#]+`],
  maxConnections: { free: 4 },
};

const ROOT = "https://turbo.cr";

function signed(ctx, id) {
  let last = "";
  for (const path of ["/api/sign", "/sign"]) {
    const r = ctx.http.get(`${ROOT}${path}?v=${encodeURIComponent(id)}`, {
      headers: { Accept: "application/json, text/plain, */*", Referer: `${ROOT}/embed/${id}` },
    });
    if (r.status === 404) ctx.offline("removido");
    let j = {};
    try {
      j = r.json();
    } catch (_) {
      last = "HTTP " + r.status;
      continue;
    }
    if (j.url && j.success !== false) return j;
    last = j.error || "HTTP " + r.status;
    if (/not found|deleted/i.test(last)) ctx.offline(last);
  }
  // Sem a API: o player da página de embed.
  const page = ctx.http.get(`${ROOT}/embed/${id}`, { headers: { Referer: `${ROOT}/` } });
  const src = ctx.html.attr(page.text, "video source[src]", "src") || ctx.html.attr(page.text, "video[src]", "src");
  if (src) return { url: ctx.url.join(page.url, src) };
  throw new Error("o Turbo não liberou o link (" + last + ")");
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /\/(?:v|d|embed)\/([^/?#]+)/);
  const s = signed(ctx, id);
  return {
    url: s.url,
    name: s.original_filename || s.filename || undefined,
    headers: { Referer: `${ROOT}/` },
  };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/a\/([^/?#]+)/);
  const r = ctx.http.get(`${ROOT}/a/${id}`, { headers: { Referer: `${ROOT}/` } });
  if (r.status === 404) ctx.offline("álbum removido");
  if (!r.ok) throw new Error("o Turbo respondeu HTTP " + r.status);
  const title = (ctx.html.text(r.text, "h1") || "").trim();
  const block = (r.text.split("const FILES = [")[1] || "").split("];")[0];
  const items = [];
  for (const m of block.matchAll(/\{\s*id:"([^"]+)",\s*name:("(?:[^"\\]|\\.)*")\s*,\s*size:\s*(\d+)/g)) {
    let name;
    try {
      name = JSON.parse(m[2]);
    } catch (_) {
      name = m[2].slice(1, -1);
    }
    items.push({ url: `${ROOT}/v/${m[1]}`, name, size: Number(m[3]) });
  }
  // Página antiga: links /v/ no HTML.
  if (!items.length) {
    for (const v of new Set(ctx.regexAll(r.text, /href="\/v\/([^"?#]+)"/g))) items.push(`${ROOT}/v/${v}`);
  }
  if (!items.length) ctx.offline("álbum vazio ou removido");
  return { package: title || id, items };
}
