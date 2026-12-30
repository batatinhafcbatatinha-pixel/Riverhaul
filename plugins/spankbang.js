// SpankBang: vídeos (spankbang.com/ID/video/…, /ID/play/…, /ID/embed/ e
// subdomínios de idioma). A página traz `stream_data = {'1080p': [url], …}`
// (ou variáveis `stream_url_1080p = "…"`); sem isso, a API
// /api/videos/stream devolve o mesmo dicionário a partir do data-streamkey.
// O site fica atrás do Cloudflare, que às vezes barra programas.

export const manifest = {
  id: "spankbang",
  name: "SpankBang",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["spankbang.com"],
  patterns: ["https?://(?:[\\w-]+\\.)?spankbang\\.com/[0-9a-z]+/(?:video|play|embed)\\b"],
  maxConnections: { free: 4 },
};

const ROOT = "https://spankbang.com";
const ORDER = ["4k", "2160p", "1440p", "1080p", "720p", "480p", "320p", "240p"];

function blocked(r) {
  return (
    (r.status === 403 || r.status === 503 || r.status === 429) &&
    /just a moment|cf-chl|challenge-platform|attention required/i.test(r.text)
  );
}

// Lê o objeto literal `stream_data = {...};` (aspas simples ou duplas).
function streamData(html) {
  const i = html.search(/stream_data\s*=\s*\{/);
  if (i < 0) return null;
  const start = html.indexOf("{", i);
  const end = html.indexOf("};", start);
  if (end < 0) return null;
  const src = html.slice(start, end + 1);
  try {
    return JSON.parse(src.replace(/'/g, '"'));
  } catch (_) {}
  try {
    return new Function("return (" + src + ");")();
  } catch (_) {
    return null;
  }
}

function fromVars(html) {
  const out = {};
  for (const m of html.matchAll(/stream_url_([0-9a-z_]+)\s*=\s*(["'])(.+?)\2/gi)) out[m[1]] = [m[3]];
  return Object.keys(out).length ? out : null;
}

function pick(data) {
  if (!data) return null;
  const first = (v) => (Array.isArray(v) ? v.find((x) => typeof x === "string" && x) : typeof v === "string" ? v : null);
  for (const q of ORDER) {
    const u = first(data[q]);
    if (u && !/\.m3u8(\?|$)/i.test(u)) return { url: u, quality: q };
  }
  // Outras chaves com MP4 (nomes novos de qualidade).
  for (const [k, v] of Object.entries(data)) {
    const u = first(v);
    if (u && /\.mp4(\?|$)/i.test(u) && !/^(m3u8|mpd)/i.test(k)) return { url: u, quality: k };
  }
  return null;
}

function hasHls(data) {
  return !!data && Object.entries(data).some(([k, v]) => /^m3u8|^mpd/i.test(k) && (Array.isArray(v) ? v.length : v));
}

function cleanTitle(s) {
  return (s || "")
    .replace(/\s*-\s*SpankBang\s*$/i, "")
    .replace(/[\\/:*?"<>|]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /spankbang\.com\/([0-9a-z]+)\//i);
  const page = `${ROOT}/${id}/video/`;
  const r = ctx.http.get(page, {
    headers: { Referer: ROOT + "/", Cookie: "age_pass=1; country=US; sb_session=1" },
  });
  if (blocked(r)) throw new Error("o SpankBang bloqueou o acesso (verificação do Cloudflare)");
  if (r.status === 404 || r.status === 410) ctx.offline("removido");
  if (!r.ok) throw new Error("o SpankBang respondeu HTTP " + r.status);
  const html = r.text;
  if (/<[^>]+\b(?:id|class)=["']video_removed/i.test(html)) ctx.offline("removido");

  let data = streamData(html) || fromVars(html);
  let best = pick(data);
  if (!best) {
    const key = ctx.regex(html, /data-streamkey\s*=\s*["']([^"']+)["']/);
    if (key) {
      const s = ctx.http.post(`${ROOT}/api/videos/stream`, {
        form: { id: key, data: "0" },
        headers: { Referer: page, "X-Requested-With": "XMLHttpRequest" },
      });
      if (blocked(s)) throw new Error("o SpankBang bloqueou o acesso (verificação do Cloudflare)");
      try {
        data = s.json();
      } catch (_) {}
      best = pick(data);
    }
  }
  if (!best) {
    if (hasHls(data)) ctx.useYtdlp("só há transmissão HLS");
    throw new Error("o SpankBang não mostrou o vídeo (a página mudou?)");
  }

  const title = cleanTitle(
    ctx.regex(html, /<h1[^>]+\btitle=["']([^"']+)["']/) ||
      ctx.html.attr(html, 'meta[property="og:title"]', "content") ||
      ctx.html.text(html, "h1"),
  );
  return {
    url: ctx.url.join(page, best.url.replace(/&amp;/g, "&")),
    name: `${title || id}.mp4`,
    headers: { Referer: page },
  };
}
