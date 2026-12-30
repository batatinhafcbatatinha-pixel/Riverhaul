// GoFile: pastas e arquivos (gofile.io/d/ID), com subpastas e senha.
//
// A API pede uma conta de visitante (criada na hora e guardada por 24 h) e um
// "website token" gerado por um script do próprio site (wt.obf.js), que roda
// aqui com o mesmo navegador anunciado nos pedidos. O download precisa do
// cookie accountToken da conta. O MD5 informado é conferido no fim.

export const manifest = {
  id: "gofile",
  name: "GoFile",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["gofile.io"],
  patterns: ["https?://[a-z0-9-]+\\.gofile\\.io/download/.+"],
  listPatterns: ["https?://(www\\.)?gofile\\.io/d/[A-Za-z0-9-]+"],
  maxConnections: { free: 4 },
};

const API = "https://api.gofile.io";
const LANG = "en-US";
const DAY = 24 * 3600 * 1000;

function account(ctx, fresh) {
  const saved = ctx.storage.get("account");
  if (!fresh && saved && Date.now() - saved.at < DAY) return saved.token;
  const r = ctx.http.post(`${API}/accounts`, { json: {}, headers: { Accept: "application/json" } });
  const j = r.ok ? r.json() : {};
  if (j.status !== "ok" || !j.data || !j.data.token) {
    throw new Error("o GoFile não criou a conta de visitante (HTTP " + r.status + ")");
  }
  const token = j.data.token;
  // "Ativa" a conta, como o site faz.
  ctx.http.get(`${API}/accounts/website`, { headers: { Authorization: "Bearer " + token } });
  ctx.storage.set("account", { token, at: Date.now() });
  return token;
}

function websiteToken(ctx, token) {
  const r = ctx.http.get("https://gofile.io/js/wt.obf.js");
  if (!r.ok) throw new Error("não foi possível ler o script de token do GoFile (HTTP " + r.status + ")");
  let gen;
  try {
    gen = new Function("navigator", r.text + "\nreturn typeof generateWT === 'function' ? generateWT : null;")({
      userAgent: ctx.userAgent,
      language: LANG,
    });
  } catch (e) {
    throw new Error("o script de token do GoFile mudou: " + e.message);
  }
  if (!gen) throw new Error("o script de token do GoFile mudou (sem generateWT)");
  return gen(token);
}

function contents(ctx, id, password) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const token = account(ctx, attempt > 0);
    const wt = websiteToken(ctx, token);
    let url =
      `${API}/contents/${encodeURIComponent(id)}?contentFilter=&page=1&pageSize=1000` +
      "&sortField=createTime&sortDirection=-1";
    if (password) url += "&password=" + ctx.hash.sha256(password);
    const r = ctx.http.get(url, {
      headers: { Authorization: "Bearer " + token, "X-Website-Token": wt, "X-BL": LANG, Accept: "application/json" },
    });
    let j = {};
    try {
      j = r.json();
    } catch (_) {
      throw new Error("o GoFile respondeu HTTP " + r.status);
    }
    const status = String(j.status || "");
    if (status === "ok") return { data: j.data, token };
    if (status === "error-notFound") ctx.offline("removido");
    if (status === "error-notPublic") ctx.offline("a pasta não é pública");
    if (status === "error-passwordRequired") {
      ctx.needPassword(password ? "a senha do GoFile está errada" : "a pasta do GoFile pede senha");
    }
    if (status === "error-passwordWrong") ctx.needPassword("a senha do GoFile está errada");
    // Conta expirada: cria outra uma vez.
    if (!/token|unauthorized|invalid/i.test(status) || attempt > 0) {
      throw new Error("GoFile: " + (status || "HTTP " + r.status));
    }
  }
}

function fileItem(f) {
  return {
    url: f.link,
    name: f.name,
    size: f.size,
    hash: f.md5 ? { algo: "md5", hex: f.md5 } : undefined,
  };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/d\/([A-Za-z0-9-]+)/);
  const { data } = contents(ctx, id, link.password);
  if (data.type === "file") return [fileItem(data)];
  const items = [];
  for (const c of Object.values(data.children || {})) {
    if (c.type === "file" && c.link) items.push(fileItem(c));
    // Subpasta: vira outra lista, com o nome dela como pacote.
    else if (c.type === "folder") items.push({ url: `https://gofile.io/d/${c.code || c.id}`, package: c.name });
  }
  if (!items.length) ctx.offline("pasta vazia");
  return { package: data.name || id, items };
}

export async function resolve(link, ctx) {
  const token = account(ctx, false);
  return {
    url: link.url,
    headers: { Cookie: "accountToken=" + token, Referer: "https://gofile.io/" },
  };
}
