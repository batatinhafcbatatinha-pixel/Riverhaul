// Bunkr: arquivos (/f/, /v/, /i/, /d/) e álbuns (/a/), em todos os
// domínios espelho (bunkr.cr, .si, .pk, bunkrr.su…).
//
// O endereço do arquivo vem da API do Bunkr, cifrado com XOR (chave
// "SECRET_KEY_" + hora do servidor). Arquivos no CDN *.cdn.cr precisam de
// uma assinatura (token + validade) pedida a glb-apisign.cdn.cr; sem ela o
// CDN responde 403. Fluxo conferido com o ForumPostDownloader e o gallery-dl.

const TLDS = "lu|lv|bi|cm|at|by|cx|sx|ac|ax|black|cat|ci|cr|fi|is|la|media|nu|pk|ph|ps|red|ru|se|si|site|sk|ws|su|to|org";
const HOST = `https?://(?:www\\.|app\\.)?bunkr+\\.(?:${TLDS})`;

export const manifest = {
  id: "bunkr",
  name: "Bunkr",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["bunkr.cr", "bunkr.si", "bunkr.pk", "bunkr.ph", "bunkr.ru", "bunkrr.su", "bunkr.fi", "bunkr.ws", "cdn.cr"],
  patterns: [`${HOST}/[fvid]/[^/?#]+`],
  listPatterns: [`${HOST}/a/[^/?#]+`],
  maxConnections: { free: 4 },
};

const API = "https://apidl.bunkr.ru/api/_001_v2";
const DL_ROOT = "https://get.bunkrr.su";
// Domínios tentados quando o do link pede o desafio do Cloudflare.
const MIRRORS = ["https://bunkr.cr", "https://bunkr.pk", "https://bunkr.si"];

const origin = (url) => url.match(/^https?:\/\/[^/]+/)[0];

function isChallenge(r) {
  return (
    r.status === 403 ||
    r.status === 503 ||
    /<title>\s*(Just a moment|Attention Required)/i.test(r.text) ||
    r.text.includes("challenges.cloudflare.com")
  );
}

// Página de um espelho que não esteja atrás do desafio do Cloudflare.
function getPage(ctx, url, path) {
  const bases = [origin(url), ...MIRRORS.filter((m) => m !== origin(url))];
  let last = null;
  for (const base of bases) {
    const r = ctx.http.get(base + path);
    if (r.status === 404) ctx.offline("removido ou link errado");
    if (r.ok && !isChallenge(r)) return { base, page: r };
    last = r;
  }
  throw new Error(
    "todos os espelhos do Bunkr pediram verificação do Cloudflare (HTTP " + (last && last.status) + ")",
  );
}

// XOR byte a byte com a chave; o resultado são bytes UTF-8, levados para
// %XX para formar uma URL válida.
function decrypt(data) {
  if (!data.encrypted) return data.url;
  const key = "SECRET_KEY_" + Math.floor(data.timestamp / 3600);
  const bin = atob(data.url);
  let out = "";
  for (let i = 0; i < bin.length; i++) {
    const b = bin.charCodeAt(i) ^ key.charCodeAt(i % key.length);
    out += b < 0x80 ? String.fromCharCode(b) : "%" + b.toString(16).toUpperCase().padStart(2, "0");
  }
  return out;
}

// Caminho da URL já decodificado (para a assinatura) e reescrito em %XX.
function splitUrl(url) {
  const m = url.match(/^(https?:\/\/[^/]+)(\/[^?#]*)?(\?[^#]*)?/);
  const raw = m[2] || "/";
  let decoded = raw;
  try {
    decoded = decodeURIComponent(raw);
  } catch (_) {
    // "%" solto no nome: usa como veio.
  }
  const path = decoded.split("/").map(encodeURIComponent).join("/");
  return { origin: m[1], decoded, path, query: m[3] || "" };
}

function sign(ctx, url) {
  const u = splitUrl(url);
  const host = u.origin.replace(/^https?:\/\//, "");
  if (!/\.cdn\.cr$/i.test(host)) return u.origin + u.path + u.query;
  const r = ctx.http.get(
    "https://glb-apisign.cdn.cr/sign?path=" + encodeURIComponent(u.decoded),
    { headers: { Accept: "application/json" } },
  );
  const s = r.ok ? r.json() : {};
  if (!s.token || !s.ex) throw new Error("o Bunkr não assinou o link (HTTP " + r.status + ")");
  const sep = u.query ? "&" : "?";
  return `${u.origin}${u.path}${u.query}${sep}token=${encodeURIComponent(s.token)}&ex=${encodeURIComponent(s.ex)}`;
}

function fileUrl(ctx, dataId) {
  const r = ctx.http.post(API, {
    json: { id: String(dataId) },
    headers: { Referer: `${DL_ROOT}/file/${dataId}`, Origin: DL_ROOT, Accept: "application/json" },
  });
  if (r.status === 400 || r.status === 404) ctx.offline("removido");
  if (!r.ok) throw new Error("a API do Bunkr respondeu HTTP " + r.status);
  let url = decrypt(r.json()).trim();
  if (url.startsWith("//")) url = "https:" + url;
  if (/\/maint(enance)?(-vid)?\.mp4/i.test(url)) {
    throw new Error("o servidor do Bunkr está em manutenção; tente mais tarde");
  }
  return sign(ctx, url);
}

function unescapeHtml(t) {
  return t
    .replace(/&#(\d+);/g, (_, n) => String.fromCharCode(Number(n)))
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

// O título vem escapado duas vezes no og:title.
function cleanTitle(t) {
  return unescapeHtml(unescapeHtml(t || ""))
    .replace(/\s*\|\s*Bunkr\s*$/i, "")
    .replace(/\s+/g, " ")
    .trim();
}

export async function resolve(link, ctx) {
  // Veio de um álbum: o id interno vem no fim da URL (#vzid=…).
  let dataId = ctx.regex(link.url, /#vzid=(\d+)/);
  let name = null;
  if (!dataId) {
    const slug = ctx.regex(link.url, /\/[fvid]\/([^/?#]+)/);
    const { page } = getPage(ctx, link.url, `/f/${slug}`);
    dataId = ctx.html.attr(page.text, "[data-file-id]", "data-file-id");
    if (!dataId) {
      if (/file (was )?(deleted|removed|not found)/i.test(page.text)) ctx.offline("removido");
      throw new Error("a página do Bunkr não tem o id do arquivo (o site mudou?)");
    }
    name =
      cleanTitle(ctx.html.attr(page.text, 'meta[property="og:title"]', "content")) ||
      cleanTitle(ctx.html.text(page.text, "h1"));
  }
  return {
    url: fileUrl(ctx, dataId),
    name: name || undefined,
    headers: { Referer: "https://bunkr.si/" },
  };
}

// Campo do objeto JS `window.albumFiles` (strings vêm escapadas como em JSON).
function field(block, key) {
  const s = block.match(new RegExp(`\\b${key}:\\s*("(?:[^"\\\\]|\\\\.)*")`));
  if (s) {
    try {
      return JSON.parse(s[1]);
    } catch (_) {
      return s[1].slice(1, -1);
    }
  }
  const n = block.match(new RegExp(`\\b${key}:\\s*(\\d+)`));
  return n ? Number(n[1]) : null;
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/a\/([^/?#]+)/);
  const { base, page } = getPage(ctx, link.url, `/a/${id}?advanced=1`);
  const title = cleanTitle(ctx.html.attr(page.text, 'meta[property="og:title"]', "content"));
  const list = page.text.split("window.albumFiles = [")[1];
  if (list) {
    const blocks = list.split("</script>")[0].split(/\n\},?\s*\n/);
    const items = [];
    for (const b of blocks) {
      const fid = field(b, "id");
      const slug = field(b, "slug");
      if (!fid || !slug) continue;
      items.push({
        url: `${base}/f/${encodeURIComponent(slug)}#vzid=${fid}`,
        name: field(b, "original") || undefined,
        size: field(b, "size") || undefined,
      });
    }
    if (items.length) return { package: title || undefined, items };
  }
  // Página sem a lista embutida: links dos cartões.
  const slugs = ctx.regexAll(page.text, /href="(?:https?:\/\/[^"/]+)?\/[fvi]\/([^"?#/]+)"/g);
  if (!slugs.length) ctx.offline("álbum vazio ou removido");
  return {
    package: title || undefined,
    items: [...new Set(slugs)].map((s) => `${base}/f/${s}`),
  };
}
