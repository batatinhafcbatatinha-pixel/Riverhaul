// Tumblr: fotos, GIFs e vídeos de um post, pela API pública do blog
// (/api/read/json), que responde sem login. Blogs visíveis só para quem
// entrou no Tumblr não aparecem nela.

const BLOG = "[a-z0-9][a-z0-9-]*";

export const manifest = {
  id: "tumblr",
  name: "Tumblr",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["tumblr.com"],
  patterns: [],
  listPatterns: [
    `(?i)^https?://${BLOG}\\.tumblr\\.com/(?:post|image)/\\d+(?:[/?#].*)?$`,
    `(?i)^https?://(?:www\\.)?tumblr\\.com/(?:blog/view/)?${BLOG}/\\d+(?:[/?#].*)?$`,
  ],
  maxConnections: { free: 4 },
};

function target(url) {
  const m =
    /^https?:\/\/(?:www\.)?tumblr\.com\/(?:blog\/view\/)?([a-z0-9-]+)\/(\d+)/i.exec(url) ||
    /^https?:\/\/([a-z0-9-]+)\.tumblr\.com\/(?:post|image)\/(\d+)/i.exec(url);
  if (!m) throw new Error("link do Tumblr sem o número do post");
  return [m[1].toLowerCase(), m[2]];
}

const attr = (tag, name) => {
  const m = new RegExp(`\\s${name}=["']([^"']+)["']`, "i").exec(tag);
  return m && m[1].replace(/&amp;/g, "&");
};

// O srcset traz todos os tamanhos ("url 640w, url 1280w"): vale o maior.
function largest(tag) {
  let best = attr(tag, "src");
  let width = 0;
  for (const [, url, w] of (attr(tag, "srcset") || "").matchAll(/(https:\S+)\s+(\d+)w/g)) {
    if (Number(w) > width) [best, width] = [url, Number(w)];
  }
  return best;
}

function media(post) {
  const urls = [];
  const photos = (post.photos || []).map((p) => p["photo-url-1280"]);
  urls.push(...(photos.length ? photos : [post["photo-url-1280"]]));
  const html = ["regular-body", "photo-caption", "video-source", "video-player", "video-caption", "answer"]
    .map((k) => (typeof post[k] === "string" ? post[k] : ""))
    .join("\n");
  for (const [tag] of html.matchAll(/<(?:img|source)\s[^>]*>/gi)) {
    urls.push(/^<img/i.test(tag) ? largest(tag) : attr(tag, "src"));
  }
  // Só o que está no próprio Tumblr: o texto pode citar imagens de fora.
  const own = /^https:\/\/(?:[a-z0-9-]+\.)*tumblr\.com\/.+/i;
  return [...new Set(urls.filter((u) => u && own.test(u)))];
}

export async function expand(link, ctx) {
  const [blog, id] = target(link.url);
  const r = ctx.http.get(`https://${blog}.tumblr.com/api/read/json?id=${id}`);
  if (r.status === 404) ctx.offline("post removido ou blog visível só para quem entra no Tumblr");
  if (r.status === 429) throw new Error("o Tumblr limitou as consultas; tente de novo mais tarde");
  if (!r.ok) throw new Error("o Tumblr respondeu HTTP " + r.status);
  let post;
  try {
    // A resposta é um script: var tumblr_api_read = {…};
    post = JSON.parse(r.text.slice(r.text.indexOf("{"), r.text.lastIndexOf("}") + 1)).posts[0];
  } catch (_) {
    throw new Error("o Tumblr não devolveu os dados deste post");
  }
  if (!post) ctx.offline("post não encontrado");
  const urls = media(post);
  if (!urls.length) throw new Error("este post do Tumblr não tem foto nem vídeo do próprio site");
  const wide = String(urls.length).length;
  const items = urls.map((url, i) => {
    let name = url.split(/[?#]/)[0].split("/").pop();
    if (!/\.\w{2,5}$/.test(name)) name += ".mp4";
    return {
      url,
      name: (urls.length > 1 ? String(i + 1).padStart(wide, "0") + " " : "") + name,
    };
  });
  return { package: `${blog} ${id}`, items };
}
