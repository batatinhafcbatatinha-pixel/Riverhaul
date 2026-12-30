// Noodlemagazine: vídeos (noodlemagazine.com/watch/ID, com ou sem
// subdomínio). A página traz `playlist = {"sources":[{file, label}]}` com os
// MP4 por qualidade; se não trouxer, o player (og:video) ou o endpoint
// /playlist/ID têm o mesmo JSON. Os links são assinados e expiram; o CDN
// limita a velocidade por conexão, então várias conexões ajudam.

export const manifest = {
  id: "noodlemagazine",
  name: "Noodlemagazine",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["noodlemagazine.com", "nmcorp.video", "pvvstream.pro"],
  patterns: ["https?://(?:[\\w-]+\\.)?noodlemagazine\\.com/watch/-?\\d+_\\d+"],
  maxConnections: { free: 8 },
};

const ROOT = "https://noodlemagazine.com";

// Lê o objeto `playlist = {...};` de um script.
function playlistIn(text) {
  const i = text.search(/playlist\s*=\s*\{/);
  if (i < 0) return null;
  const start = text.indexOf("{", i);
  // Acha o fim do objeto contando chaves fora de strings.
  let depth = 0;
  let inStr = false;
  for (let k = start; k < text.length; k++) {
    const c = text[k];
    if (inStr) {
      if (c === "\\") k++;
      else if (c === '"') inStr = false;
    } else if (c === '"') inStr = true;
    else if (c === "{") depth++;
    else if (c === "}" && --depth === 0) {
      try {
        return JSON.parse(text.slice(start, k + 1));
      } catch (_) {
        return null;
      }
    }
  }
  return null;
}

function bestSource(pl) {
  const list = ((pl && pl.sources) || []).filter((s) => s && s.file);
  const mp4 = list.filter((s) => !/\.m3u8(\?|$)/i.test(s.file) && s.type !== "hls");
  if (!mp4.length) {
    if (list.length) ctx.useYtdlp("só há transmissão HLS");
    return null;
  }
  const q = (s) => parseInt(String(s.label || "").replace(/\D/g, ""), 10) || 0;
  return mp4.sort((a, b) => q(b) - q(a))[0];
}

function cleanTitle(s) {
  return (s || "")
    .replace(/\s*\((?=[^)]*(?:порно|porno|sex))[^)]*\)\s*$/i, "") // sufixo de palavras-chave do site
    .replace(/\s*watch online.*$/i, "")
    .replace(/[\\/:*?"<>|]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /\/watch\/(-?\d+_\d+)/);
  const page = `${ROOT}/watch/${id}`;
  const r = ctx.http.get(page, { headers: { Referer: ROOT + "/" } });
  if (r.status === 404 || r.status === 410) ctx.offline("removido");
  if (!r.ok) throw new Error("o Noodlemagazine respondeu HTTP " + r.status);
  const html = r.text;

  let pl = playlistIn(html);
  // Sem a playlist na página: o player do og:video ou o iframe #iplayer.
  if (!bestSource(pl)) {
    const player =
      ctx.html.attr(html, 'meta[property="og:video"]', "content") || ctx.html.attr(html, "#iplayer", "src");
    if (player) {
      const p = ctx.http.get(ctx.url.join(page, player), { headers: { Referer: page } });
      if (p.ok) pl = playlistIn(p.text);
      // Formato antigo: /player/ID → /playlist/ID devolve o JSON direto.
      if (!bestSource(pl) && /\/player\//.test(player)) {
        const j = ctx.http.get(ctx.url.join(ROOT, player.replace(/^.*\/player\//, "/playlist/")), {
          headers: { Referer: page, Accept: "application/json" },
        });
        try {
          pl = j.json();
        } catch (_) {}
      }
    }
  }
  const src = bestSource(pl);
  if (!src) {
    if (/video (?:not found|has been (?:deleted|removed))/i.test(html)) ctx.offline("removido");
    throw new Error("o Noodlemagazine não mostrou o vídeo (a página mudou?)");
  }

  const title = cleanTitle(
    ctx.html.attr(html, 'meta[property="og:title"]', "content") || ctx.html.text(html, "h1") || "",
  );
  return {
    url: ctx.url.join(page, src.file),
    name: `${title || id}.mp4`,
    headers: { Referer: ROOT + "/" },
  };
}
