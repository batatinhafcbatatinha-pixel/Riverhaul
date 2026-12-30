// Rootz (rootz.so): links curtos /d/<id>, /download/<uuid> e pastas
// /folder/<id>. Links curtos precisam do "pageToken" que a página (Next.js)
// traz embutido; com ele a API dá o fileId, e proxy-download redireciona
// para a URL assinada no Cloudflare R2 (válida por 24 h, aceita retomar).

const HOST = "https?://(?:www\\.)?rootz\\.so";

export const manifest = {
  id: "rootz",
  name: "Rootz",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["rootz.so"],
  patterns: [`${HOST}/(d|download|file)/[A-Za-z0-9_-]+`],
  listPatterns: [`${HOST}/folder/[A-Za-z0-9_-]+`],
  maxConnections: { free: 4 },
};

const SITE = "https://www.rootz.so";

function json(ctx, url, headers) {
  const r = ctx.http.get(url, { headers: { Accept: "application/json", Referer: SITE + "/", ...headers } });
  if (r.status === 404) ctx.offline("removido ou expirado");
  if (r.status === 429) ctx.retryLater(120, "o Rootz pediu para ir mais devagar");
  let j = {};
  try {
    j = r.json();
  } catch (_) {
    throw new Error("o Rootz respondeu HTTP " + r.status);
  }
  if (!j.success) {
    const err = String(j.error || j.message || "HTTP " + r.status);
    if (/not found|deleted|expired/i.test(err)) ctx.offline(err);
    throw new Error("Rootz: " + err);
  }
  return j.data || {};
}

function check(ctx, d) {
  if (d.status === "deleted") ctx.offline("removido ou expirado");
  if (d.passwordProtected) throw new Error("arquivo do Rootz com senha: ainda não é suportado");
  if (d.downloadAllowed === false) throw new Error("o dono do arquivo bloqueou downloads no Rootz");
}

export async function resolve(link, ctx) {
  const m = link.url.match(/\/(d|download|file)\/([A-Za-z0-9_-]+)/);
  const kind = m[1];
  const id = m[2];
  let headers = {};
  let meta;
  if (kind === "d") {
    const page = ctx.http.get(`${SITE}/d/${id}`);
    if (page.status === 404) ctx.offline("removido");
    const token = ctx.regex(page.text, /pageToken\\?"\s*:\s*\\?"([^"\\]+)/);
    if (!token) throw new Error("a página do Rootz não trouxe o token (o site mudou?)");
    headers = { "X-Page-Token": token };
    meta = json(ctx, `${SITE}/api/files/download-by-short?shortId=${encodeURIComponent(id)}`, headers);
  } else {
    meta = json(ctx, `${SITE}/api/files/download/${encodeURIComponent(id)}`);
  }
  check(ctx, meta);
  let url = meta.url;
  if (!url) {
    const fileId = meta.fileId || meta.id || id;
    const r = ctx.http.get(`${SITE}/api/files/proxy-download/${encodeURIComponent(fileId)}`, {
      headers: { Referer: SITE + "/", ...headers },
      followRedirects: false,
    });
    if (r.status === 429) ctx.retryLater(120, "o Rootz pediu para ir mais devagar");
    url = r.header("location");
    if (!url) throw new Error("o Rootz não liberou o link (HTTP " + r.status + ")");
  }
  return { url, name: meta.fileName || undefined };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/folder\/([A-Za-z0-9_-]+)/);
  const d = json(ctx, `${SITE}/api/folders/share/${encodeURIComponent(id)}`);
  const files = d.files || [];
  if (!files.length) ctx.offline("pasta vazia");
  return {
    package: d.name || (d.folder && d.folder.name) || `Rootz ${id}`,
    items: files.map((f) => ({
      url: f.short_id || f.shortId ? `${SITE}/d/${f.short_id || f.shortId}` : `${SITE}/download/${f.id || f.fileId}`,
      name: f.name || f.fileName || undefined,
      size: Number(f.size) || undefined,
    })),
  };
}
