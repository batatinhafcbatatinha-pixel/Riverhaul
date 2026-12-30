// 1fichier (e domínios irmãos): download gratuito, com senha quando o
// arquivo tem. Fluxo do site: página → espera (var ct = N) → POST do
// formulário → link "Start your download" (c-N.1fichier.com), que aceita
// retomar. Sem conta só uma conexão por arquivo.

const DOMAINS = [
  "1fichier.com", "alterupload.com", "cjoint.net", "desfichiers.com", "dfichiers.com",
  "megadl.fr", "mesfichiers.org", "piecejointe.net", "pjointe.com", "tenvoi.com", "dl4free.com",
];
const HOST = "https?://(?:[a-z0-9]+\\.)?(?:" + DOMAINS.map((d) => d.replace(/\./g, "\\.")).join("|") + ")";

export const manifest = {
  id: "1fichier",
  name: "1fichier",
  version: "1.0.0",
  author: "Riverhaul",
  domains: DOMAINS,
  patterns: [`${HOST}/\\?[a-z0-9]{5,}`, "https?://[a-z0-9]+\\.1fichier\\.com/?(?:$|[?#])"],
  listPatterns: [`${HOST}/dir/[A-Za-z0-9]+`],
  maxConnections: { free: 1, premium: 8 },
  maxDownloads: 2,
};

// Formas antigas: id.1fichier.com → 1fichier.com/?id
function canonical(url) {
  const sub = url.match(/^https?:\/\/([a-z0-9]+)\.1fichier\.com\/?(?:$|[?#])/i);
  if (sub && sub[1].toLowerCase() !== "www") return `https://1fichier.com/?${sub[1].toLowerCase()}`;
  const id = url.match(/\/\?([a-z0-9]+)/i);
  return id ? `https://1fichier.com/?${id[1].toLowerCase()}` : url;
}

function text(html) {
  return html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
}

function checkPage(ctx, r) {
  const t = text(r.text);
  if (r.status === 404 || /requested file (does not exist|has been deleted)|file not found/i.test(t)) {
    ctx.offline("removido");
  }
  if (/Access to this file is protected|only.*premium/i.test(t) && !/name="pass"/.test(r.text)) {
    throw new Error("o dono limitou este arquivo do 1fichier a contas premium");
  }
  // Limite do plano gratuito: o link volta para a fila sozinho.
  const m = t.match(/you must wait (?:at least )?(\d+) minutes?/i);
  if (m) ctx.retryLater(Number(m[1]) * 60 + 30, "limite de downloads gratuitos do 1fichier");
  if (/IP address .* (?:locked|blocked)|downloads? (?:in progress|en cours)/i.test(t)) {
    ctx.retryLater(15 * 60, "o 1fichier só deixa um download gratuito por vez");
  }
}

function finalLink(r) {
  const loc = r.header("location");
  if (loc && /^https?:\/\/[a-z0-9-]+\.1fichier\.com\/c/i.test(loc)) return loc;
  const m = r.text.match(/<a[^>]+href="(https?:\/\/[a-z0-9-]+\.1fichier\.com\/[^"]+)"[^>]*class="ok[^"]*"/i) ||
    r.text.match(/<a[^>]+href="(https?:\/\/[a-z0-9-]+\.1fichier\.com\/c[^"]+)"/i);
  return m ? m[1] : null;
}

export async function resolve(link, ctx) {
  const url = canonical(link.url);
  const page = ctx.http.get(url);
  checkPage(ctx, page);
  const name = (ctx.html.text(page.text, ".tier-name") || "").trim() || undefined;
  const form = { did: "0" };
  if (/name="pass"/.test(page.text)) {
    if (!link.password) ctx.needPassword("o arquivo do 1fichier pede senha");
    form.pass = link.password;
  } else {
    // Contagem antes do botão liberar.
    const wait = Number(ctx.regex(page.text, /var\s+ct\s*=\s*(\d+)/) || 0);
    if (wait > 0) ctx.wait(Math.min(wait + 1, 600));
  }
  const r = ctx.http.post(url, { form, headers: { Referer: url }, followRedirects: false });
  const dl = finalLink(r);
  if (dl) return { url: dl, name, maxConnections: ctx.account?.premium ? 8 : 1 };
  checkPage(ctx, r);
  if (form.pass && /name="pass"/.test(r.text)) ctx.needPassword("a senha do 1fichier está errada");
  throw new Error("o 1fichier não liberou o link (HTTP " + r.status + "; o site mudou?)");
}

// Pastas públicas: lista em texto puro com ?txt.
export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/dir\/([A-Za-z0-9]+)/);
  const r = ctx.http.get(`https://1fichier.com/dir/${id}?e=1`);
  if (r.status === 404) ctx.offline("pasta removida");
  if (!r.ok) throw new Error("o 1fichier respondeu HTTP " + r.status);
  const items = [];
  for (const line of r.text.split(/\r?\n/)) {
    const [url, name, size] = line.split(";");
    if (!url || !/^https?:\/\//.test(url)) continue;
    items.push({ url: url.trim(), name: name ? name.trim() : undefined, size: Number(size) || undefined });
  }
  if (!items.length) ctx.offline("pasta vazia ou privada");
  return { package: `1fichier ${id}`, password: link.password || undefined, items };
}
