// Reddit: fotos e galerias de um post (/comments/ID, /gallery/ID, redd.it/ID
// e os links /s/ do botão compartilhar). Vídeos seguem para o yt-dlp.
//
// Com a conta salva, usa o JSON do site. Sem conta, o Reddit recusa o JSON;
// a página de incorporar (embed) é pública e traz as mesmas fotos.

const HOST = "https?://(?:(?:www|old|new|np|sh|m)\\.)?reddit\\.com";

export const manifest = {
  id: "reddit",
  name: "Reddit",
  version: "1.0.1",
  author: "Riverhaul",
  domains: ["reddit.com", "redd.it"],
  patterns: [],
  // Sem "#": é assim que o vídeo achado aqui volta para o yt-dlp.
  listPatterns: [
    `${HOST}/(?:(?:r|u|user)/[^/?#]+/)?(?:comments|gallery)/[a-z0-9]+(?:[/?][^#]*)?$`,
    `${HOST}/(?:r|u|user)/[^/?#]+/s/[A-Za-z0-9]+/?(?:\\?[^#]*)?$`,
    "https?://redd\\.it/[a-z0-9]+/?(?:\\?[^#]*)?$",
  ],
  maxConnections: { free: 4 },
};

const ID = /(?:\/(?:comments|gallery)\/|redd\.it\/)([a-z0-9]+)/i;

function postId(ctx, url) {
  if (/\/s\/[A-Za-z0-9]+/.test(url)) {
    const r = ctx.http.get(url.replace(/^http:/, "https:"), { followRedirects: false });
    url = r.header("location") || r.url;
  }
  const id = ctx.regex(url, ID);
  if (!id) throw new Error("o Reddit não informou o post deste link; copie o endereço da página do post");
  return id.toLowerCase();
}

function photos(files) {
  const wide = String(files.length).length;
  return files.map(([id, ext], i) => ({
    url: `https://i.redd.it/${id}.${ext}`,
    name: (files.length > 1 ? String(i + 1).padStart(wide, "0") + " " : "") + `${id}.${ext}`,
  }));
}

function video(id, title) {
  return [{ url: `https://www.reddit.com/comments/${id}#video`, name: title }];
}

const EXT = { "image/jpg": "jpg", "image/jpeg": "jpg", "image/png": "png", "image/gif": "gif", "image/webp": "webp" };

function fromJson(ctx, id) {
  const r = ctx.http.get(`https://www.reddit.com/comments/${id}/.json?raw_json=1`);
  if (r.status === 404) ctx.offline("post removido");
  if (!r.ok) return null;
  let post;
  try {
    post = r.json()[0].data.children[0].data;
  } catch (_) {
    return null;
  }
  const title = post.title;
  const src = (post.crosspost_parent_list || [])[0] || post;
  const meta = src.media_metadata || {};
  const files = ((src.gallery_data || {}).items || [])
    .filter((g) => meta[g.media_id] && EXT[meta[g.media_id].m])
    .map((g) => [g.media_id, EXT[meta[g.media_id].m]]);
  if (files.length) return { title, items: photos(files) };
  if (src.is_video) return { title, items: video(id, title) };
  const single = /^https:\/\/i\.redd\.it\/([a-z0-9]+)\.(\w+)/i.exec(src.url || "");
  return { title, items: single ? photos([[single[1], single[2]]]) : [] };
}

function fromEmbed(ctx, id) {
  // O nome da comunidade não importa: o Reddit acha o post pelo ID.
  // De vez em quando ele responde 200 com uma página sem o post: tenta outra vez.
  let r, title;
  for (let i = 0; i < 2 && !title; i++) {
    r = ctx.http.get(`https://embed.reddit.com/r/reddit/comments/${id}/?embed=true`);
    if (r.status === 404) ctx.offline("post removido");
    if (!r.ok) throw new Error("o Reddit respondeu HTTP " + r.status);
    title = ctx.html.text(r.text, "#embed-title");
  }
  if (!title) throw new Error("o Reddit não entregou o post; tente de novo em alguns minutos");
  // preview.redd.it/titulo-do-post-v0-ID.png é a miniatura de i.redd.it/ID.png
  const re = /https:\/\/(?:preview|i)\.redd\.it\/(?:[^"'\s?&]*-v0-)?([a-z0-9]+)\.(png|jpe?g|gif|webp)/gi;
  const files = new Map();
  for (const m of r.text.matchAll(re)) if (!files.has(m[1])) files.set(m[1], m[2]);
  if (files.size) return { title, items: photos([...files]) };
  return { title, items: /\/\/v\.redd\.it\//.test(r.text) ? video(id, title) : [] };
}

export async function expand(link, ctx) {
  const id = postId(ctx, link.url);
  const post = (ctx.account && fromJson(ctx, id)) || fromEmbed(ctx, id);
  if (!post.items.length) {
    throw new Error(
      ctx.account
        ? "este post do Reddit não tem foto nem vídeo"
        : "não achei foto nem vídeo neste post; se ele for restrito, salve a conta do Reddit em Contas",
    );
  }
  return { package: post.title ? post.title.trim().slice(0, 80) : `reddit ${id}`, items: post.items };
}
