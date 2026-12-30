// Pinterest: a foto no tamanho original, o vídeo ou todas as páginas de um
// pin, pela mesma consulta pública que o site faz. Quando o vídeo só existe
// em partes (HLS), o pin segue para o yt-dlp.

const TLD = "(?:com|ca|de|fr|es|it|pt|jp|nz|se|at|ch|dk|ie|cl|ph|ru|co\\.uk|co\\.kr|com\\.au|com\\.mx|com\\.br)";

export const manifest = {
  id: "pinterest",
  name: "Pinterest",
  version: "1.0.0",
  author: "Riverhaul",
  domains: [
    "pinterest.com", "pin.it", "pinterest.ca", "pinterest.de", "pinterest.fr", "pinterest.es",
    "pinterest.it", "pinterest.pt", "pinterest.jp", "pinterest.co.uk", "pinterest.com.au",
    "pinterest.com.mx", "pinterest.com.br",
  ],
  patterns: [],
  // Sem "#": é assim que o vídeo em partes volta para o yt-dlp.
  listPatterns: [
    `^https?://(?:[a-z]+\\.)?pinterest\\.${TLD}/pin/(?:[^/?#]*--)?\\d+(?:[/?][^#]*)?$`,
    "^https?://pin\\.it/[A-Za-z0-9]+/?(?:\\?[^#]*)?$",
  ],
  maxConnections: { free: 4 },
};

const ID = /pinterest\.[a-z.]+\/pin\/(?:[^/?#]*--)?(\d+)/i;

function pinId(ctx, url) {
  if (/\/\/pin\.it\//i.test(url)) url = ctx.http.get(url.replace(/^http:/, "https:")).url;
  const id = ctx.regex(url, ID);
  if (!id) throw new Error("o link curto do Pinterest não leva a um pin");
  return id;
}

const photo = (images) => {
  const best = images && (images.orig || images.originals || images["736x"]);
  return best && best.url;
};

// O maior arquivo pronto (.mp4). "hls": o vídeo existe, mas só em partes.
function video(videos) {
  const list = Object.values((videos && videos.video_list) || {});
  const files = list.filter((v) => /\.mp4(?:\?|$)/.test(v.url || ""));
  files.sort((a, b) => (b.height || 0) - (a.height || 0));
  return files.length ? files[0].url : list.length ? "hls" : null;
}

function media(pin) {
  const pages = ((pin.story_pin_data || {}).pages || []).flatMap((p) =>
    (p.blocks || []).map((b) => video(b.video) || photo((b.image || {}).images)),
  );
  const slots = ((pin.carousel_data || {}).carousel_slots || []).map(
    (s) => video(s.videos) || photo(s.images),
  );
  for (const found of [pages, slots, [video(pin.videos) || photo(pin.images)]]) {
    const urls = [...new Set(found.filter(Boolean))];
    if (urls.length) return urls;
  }
  return [];
}

export async function expand(link, ctx) {
  const id = pinId(ctx, link.url);
  const data = encodeURIComponent(
    JSON.stringify({ options: { field_set_key: "unauth_react_main_pin", id } }),
  );
  const r = ctx.http.get(`https://www.pinterest.com/resource/PinResource/get/?data=${data}`, {
    headers: { "X-Pinterest-PWS-Handler": "www/[username].js", Accept: "application/json" },
  });
  if (r.status === 404) ctx.offline("pin removido ou privado");
  if (r.status === 429) throw new Error("o Pinterest limitou as consultas; tente de novo mais tarde");
  if (!r.ok) throw new Error("o Pinterest respondeu HTTP " + r.status);
  const pin = (r.json().resource_response || {}).data;
  if (!pin) ctx.offline("pin removido ou privado");
  const urls = media(pin);
  if (!urls.length) throw new Error("este pin não tem foto nem vídeo");
  const title = (pin.title || pin.grid_title || "").trim().slice(0, 80);
  const wide = String(urls.length).length;
  const items = urls.map((url, i) => {
    const order = urls.length > 1 ? String(i + 1).padStart(wide, "0") + " " : "";
    if (url === "hls") {
      return { url: `https://www.pinterest.com/pin/${id}/#video`, name: title || id };
    }
    return { url, name: order + url.split(/[?#]/)[0].split("/").pop() };
  });
  return { package: title || `pinterest ${id}`, items };
}
