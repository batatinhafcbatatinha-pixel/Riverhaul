// Pornhub: vídeos (view_video.php?viewkey=…, /embed/…, subdomínios de idioma
// e domínios .org/.net). A página traz `flashvars_N.mediaDefinitions`; a
// entrada "mp4" aponta para get_media, que (com os cookies da própria
// página) lista os MP4 por qualidade. Pega o de maior altura. O link é
// amarrado ao IP e expira em ~2 h; é pedido de novo a cada download.

const HOST = "https?://(?:[\\w-]+\\.)?pornhub\\.(?:com|org|net)";

export const manifest = {
  id: "pornhub",
  name: "Pornhub",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["pornhub.com", "pornhub.org", "pornhub.net"],
  patterns: [`${HOST}/(?:view_video\\.php\\?(?:.*&)?viewkey=|embed/)[0-9a-z]+`],
  maxConnections: { free: 4 },
};

const ROOT = "https://www.pornhub.com";
const COOKIES = "accessAgeDisclaimerPH=1; accessAgeDisclaimerUK=1; age_verified=1; platform=pc";

// Lê o array JSON que começa depois de `"mediaDefinitions":`.
function mediaDefinitions(html) {
  const i = html.indexOf('"mediaDefinitions":');
  if (i < 0) return [];
  const start = html.indexOf("[", i);
  let depth = 0;
  for (let k = start; k < html.length; k++) {
    const c = html[k];
    if (c === "[") depth++;
    else if (c === "]" && --depth === 0) {
      try {
        return JSON.parse(html.slice(start, k + 1));
      } catch (_) {
        return [];
      }
    }
  }
  return [];
}

function cleanTitle(s) {
  return (s || "").replace(/[\\/:*?"<>|]+/g, " ").replace(/\s+/g, " ").trim();
}

export async function resolve(link, ctx) {
  const key = ctx.regex(link.url, /(?:viewkey=|\/embed\/)([0-9a-z]+)/i);
  const page = `${ROOT}/view_video.php?viewkey=${key}`;
  const r = ctx.http.get(page, { headers: { Cookie: COOKIES, Referer: ROOT + "/" } });
  if (r.status === 404 || r.status === 410) ctx.offline("removido");
  if (!r.ok) throw new Error("o Pornhub respondeu HTTP " + r.status);
  const html = r.text;
  if (/class="removed"|video has been (?:removed|disabled)|This video is unavailable/i.test(html)) {
    ctx.offline("removido");
  }
  if (/geo-?blocked|not available in your country/i.test(html)) {
    throw new Error("o Pornhub bloqueou este vídeo no seu país");
  }
  const defs = mediaDefinitions(html);
  if (!defs.length) {
    if (/premium/i.test(ctx.regex(html, /<title>([^<]*)/) || "")) {
      throw new Error("vídeo só para assinantes do Pornhub Premium");
    }
    throw new Error("o Pornhub não mostrou o vídeo (a página mudou?)");
  }

  let mp4 = defs.filter((d) => d.format === "mp4" && typeof d.videoUrl === "string" && !/get_media/.test(d.videoUrl));
  const media = defs.find((d) => d.format === "mp4" && /get_media/.test(d.videoUrl || ""));
  if (media) {
    const g = ctx.http.get(media.videoUrl, { headers: { Cookie: COOKIES, Referer: page } });
    try {
      const list = g.json();
      if (Array.isArray(list)) mp4 = mp4.concat(list.filter((d) => d.format === "mp4" && d.videoUrl));
    } catch (_) {
      // Sem a lista: fica com o que a página trouxe.
    }
  }
  if (!mp4.length) {
    if (defs.some((d) => d.format === "hls")) {
      ctx.useYtdlp("só há transmissão HLS");
    }
    throw new Error("o Pornhub não liberou o MP4");
  }
  const height = (d) => Number(d.height || d.quality) || 0;
  const best = mp4.sort((a, b) => height(b) - height(a))[0];

  const title = cleanTitle(
    ctx.regex(html, /"video_title":"((?:[^"\\]|\\.)*)"/)
      ? JSON.parse('"' + ctx.regex(html, /"video_title":"((?:[^"\\]|\\.)*)"/) + '"')
      : ctx.html.attr(html, 'meta[property="og:title"]', "content"),
  );
  return {
    url: best.videoUrl,
    name: `${title || key}${height(best) ? " " + height(best) + "p" : ""}.mp4`,
    headers: { Referer: page },
  };
}
