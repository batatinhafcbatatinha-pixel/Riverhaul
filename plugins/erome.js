// Erome: álbuns (/a/ID) e perfis (erome.com/usuario, todos os álbuns).
// Os arquivos (v*.erome.com, s*.erome.com) só baixam com o Referer do site:
// sem ele o servidor responde 403.

export const manifest = {
  id: "erome",
  name: "Erome",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["erome.com"],
  patterns: ["https?://[a-z]+\\d*\\.erome\\.com/.+\\.(mp4|m4v|webm|jpe?g|png|gif|webp)(\\?.*)?$"],
  listPatterns: [
    "https?://(www\\.)?erome\\.com/a/[A-Za-z0-9]+",
    "https?://(www\\.)?erome\\.com/[A-Za-z0-9_-]+/?(\\?.*)?$",
  ],
  maxConnections: { free: 4 },
};

const ROOT = "https://www.erome.com";
const NOT_USERS = ["explore", "search", "user", "login", "register", "upload", "faq", "terms", "a"];

// O site às vezes mostra "Please wait a few moments" antes da página.
function get(ctx, url) {
  for (let i = 0; i < 5; i++) {
    const r = ctx.http.get(url, { headers: { Referer: ROOT + "/" } });
    if (r.status === 404 || r.status === 410) {
      ctx.offline(ctx.html.text(r.text, "h1") || "álbum removido");
    }
    if (!/<title>Please wait a few moments<\/title>/i.test(r.text.slice(0, 2000))) {
      if (!r.ok) throw new Error("o Erome respondeu HTTP " + r.status);
      return r;
    }
    ctx.wait(5);
  }
  throw new Error("o Erome pediu para esperar várias vezes seguidas");
}

export async function resolve(link, _ctx) {
  return { url: link.url, headers: { Referer: ROOT + "/" } };
}

function album(ctx, url) {
  const r = get(ctx, url);
  const title = ctx.html.attr(r.text, 'meta[property="og:title"]', "content");
  const items = [];
  for (const group of r.text.split('<div class="media-group"').slice(1)) {
    // Vídeo: a maior resolução entre as fontes; foto: data-src.
    let best = null;
    for (const s of ctx.html.select(group, "source[src]")) {
      const res = Number(s.attrs.res || 0);
      if (!best || res > best.res) best = { url: s.attrs.src, res };
    }
    const src = best ? best.url : ctx.html.attr(group, "[data-src]", "data-src");
    if (src && /^https?:/.test(src)) items.push(src.replace(/\?v=\d+$/, ""));
  }
  if (!items.length) ctx.offline("álbum vazio ou removido");
  const id = ctx.regex(url, /\/a\/([A-Za-z0-9]+)/);
  return {
    package: title ? `${title} (${id})` : id,
    items: [...new Set(items)],
  };
}

function profile(ctx, user) {
  const ids = [];
  for (let page = 1; page <= 200; page++) {
    const r = get(ctx, `${ROOT}/${user}?t=posts&page=${page}`);
    const found = ctx.regexAll(r.text, /href="https:\/\/www\.erome\.com\/a\/([A-Za-z0-9]+)"/g);
    const fresh = found.filter((id) => !ids.includes(id));
    ids.push(...fresh);
    if (fresh.length === 0 || found.length < 36) break;
  }
  if (!ids.length) ctx.offline("perfil sem álbuns ou inexistente");
  return { package: user, items: ids.map((id) => `${ROOT}/a/${id}`) };
}

export async function expand(link, ctx) {
  if (/\/a\//.test(link.url)) return album(ctx, link.url);
  const user = ctx.regex(link.url, /erome\.com\/([A-Za-z0-9_-]+)/);
  if (NOT_USERS.includes(user.toLowerCase())) {
    throw new Error("esta página do Erome não é um álbum nem um perfil");
  }
  return profile(ctx, user);
}
