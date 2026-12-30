// WeTransfer: links de transferência (wetransfer.com/downloads/… e we.tl/…).
// Transferências com vários arquivos chegam como um .zip.

export const manifest = {
  id: "wetransfer",
  name: "WeTransfer",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["wetransfer.com", "we.tl"],
  patterns: [
    "https?://(www\\.)?wetransfer\\.com/downloads/[0-9a-f]+/([0-9a-f]+/)?[0-9a-f]+",
    "https?://(www\\.)?we\\.tl/[\\w-]+",
  ],
  maxConnections: { free: 8 },
};

export async function resolve(link, ctx) {
  let url = link.url;
  const page = ctx.http.get(url);
  url = page.url; // we.tl redireciona para o link completo
  const m = /\/downloads\/([0-9a-f]+)\/(?:([0-9a-f]+)\/)?([0-9a-f]+)/i.exec(url);
  if (!m) ctx.offline("link de transferência inválido ou expirado");
  const [, id, recipient, hash] = m;
  const csrf = ctx.html.attr(page.text, 'meta[name="csrf-token"]', "content");
  const body = { security_hash: hash, intent: "entire_transfer" };
  if (recipient) body.recipient_id = recipient;
  const r = ctx.http.post(`https://wetransfer.com/api/v4/transfers/${id}/download`, {
    json: body,
    headers: {
      Accept: "application/json",
      Referer: url,
      "X-Requested-With": "XMLHttpRequest",
      ...(csrf ? { "X-CSRF-Token": csrf } : {}),
    },
  });
  if (r.status === 404) ctx.offline("transferência expirada ou removida");
  let data = {};
  try {
    data = r.json();
  } catch (_) {
    /* corpo não é JSON */
  }
  if (!data.direct_link) {
    throw new Error("WeTransfer: " + (data.message || "o site não devolveu o link (HTTP " + r.status + ")"));
  }
  return { url: data.direct_link };
}
