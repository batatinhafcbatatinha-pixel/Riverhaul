// Sendvid: vídeos (sendvid.com/ID e /embed/ID). O link do MP4 está no
// <source> do player (ou em `var video_source`), assinado e com validade
// curta; por isso é pedido de novo a cada início de download.

export const manifest = {
  id: "sendvid",
  name: "Sendvid",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["sendvid.com"],
  patterns: ["https?://(?:www\\.)?sendvid\\.com/(?:embed/)?[a-z0-9]{5,}"],
  maxConnections: { free: 4 },
};

const ROOT = "https://sendvid.com";

// O Sendvid serve este vídeo de 5 s ("This video is temporarily unavailable")
// no lugar do arquivo quando o vídeo está fora do ar.
const PLACEHOLDER_SIZE = 36789;

function clean(s) {
  return (s || "")
    .replace(/\s*-\s*Sendvid\s*$/i, "")
    .replace(/[\\/:*?"<>|]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /sendvid\.com\/(?:embed\/)?([a-z0-9]+)/i).toLowerCase();
  const r = ctx.http.get(`${ROOT}/${id}`, { headers: { Referer: ROOT + "/" } });
  if (r.status === 404 || r.status === 410) ctx.offline("removido");
  if (!r.ok) throw new Error("o Sendvid respondeu HTTP " + r.status);
  const html = r.text;
  if (/video[_-]?(?:removed|deleted|not[_-]?found)/i.test(html) && !/video_source/.test(html)) ctx.offline("removido");

  let src =
    ctx.html.attr(html, "video source#video_source", "src") ||
    ctx.html.attr(html, "video source[src]", "src") ||
    ctx.regex(html, /var\s+video_source\s*=\s*"([^"]+)"/) ||
    ctx.html.attr(html, 'meta[property="og:video:secure_url"]', "content") ||
    ctx.html.attr(html, 'meta[property="og:video"]', "content");
  if (!src) throw new Error("o Sendvid não mostrou o vídeo (a página mudou?)");
  src = ctx.url.join(r.url, src.replace(/&amp;/g, "&"));
  if (/\.m3u8(\?|$)/i.test(src)) ctx.useYtdlp("só há transmissão HLS");

  // Fora do ar: o servidor entrega o vídeo-aviso em vez do arquivo.
  const h = ctx.http.head(src, { headers: { Referer: `${ROOT}/${id}` } });
  if (Number(h.header("content-length")) === PLACEHOLDER_SIZE) {
    throw new Error("o Sendvid diz que o vídeo está temporariamente indisponível");
  }

  const title = clean(
    ctx.html.attr(html, 'meta[property="og:title"]', "content") ||
      ctx.html.text(html, "p.video-title") ||
      ctx.html.text(html, "title"),
  );
  return {
    url: src,
    name: (title || id) + ".mp4",
    headers: { Referer: `${ROOT}/${id}` },
  };
}
