// RedGifs: vídeos e imagens (/watch/, /ifr/, i.redgifs.com/i/), perfis
// (/users/NOME, com ?type=i para as imagens e ?order=) e coleções
// (/users/NOME/collections/ID e /users/NOME/collections).
//
// A API pede um token temporário, preso ao IP e ao navegador de quem pediu;
// fica guardado por 1 hora e é renovado se a API recusar. Os arquivos em
// media.redgifs.com baixam sem cabeçalho especial.

const HOST = "https?://(?:[\\w-]+\\.)?redgifs\\.com";

export const manifest = {
  id: "redgifs",
  name: "RedGifs",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["redgifs.com"],
  patterns: [`${HOST}/(?:watch|ifr|i)/[A-Za-z0-9]+`],
  listPatterns: [`${HOST}/users/[^/?#]+`],
  maxConnections: { free: 4 },
};

const API = "https://api.redgifs.com";
const SITE = "https://www.redgifs.com";
const HOUR = 3600 * 1000;
const PAGE = 100; // máximo aceito pela API
const BUDGET = 55; // a chamada pode fazer até 60 pedidos

function token(ctx, fresh) {
  const saved = ctx.storage.get("token");
  if (!fresh && saved && saved.ua === ctx.userAgent && Date.now() - saved.at < HOUR) return saved.token;
  const r = ctx.http.get(`${API}/v2/auth/temporary`, {
    headers: { Accept: "application/json", Referer: SITE + "/", Origin: SITE },
  });
  let j = {};
  try {
    j = r.json();
  } catch (_) {}
  if (!j.token) throw new Error("o RedGifs não deu o token de acesso (HTTP " + r.status + ")");
  ctx.storage.set("token", { token: j.token, at: Date.now(), ua: ctx.userAgent });
  return j.token;
}

// GET na API com o token; renova uma vez se ele foi recusado.
function api(ctx, path) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const r = ctx.http.get(API + path, {
      headers: {
        Authorization: "Bearer " + token(ctx, attempt > 0),
        Accept: "application/json",
        Referer: SITE + "/",
        Origin: SITE,
      },
    });
    if ((r.status === 401 || r.status === 403) && attempt === 0) continue;
    let j = null;
    try {
      j = r.json();
    } catch (_) {}
    if (r.status === 404 || r.status === 410) ctx.offline("removido");
    if (r.status === 429) throw new Error("o RedGifs pediu para esperar (muitos pedidos); tente mais tarde");
    if (!r.ok || !j) {
      const msg = j && j.error ? j.error.message || j.error.description || j.error.code : "";
      throw new Error("a API do RedGifs respondeu HTTP " + r.status + (msg ? " (" + msg + ")" : ""));
    }
    return j;
  }
}

function best(gif) {
  const u = gif.urls || {};
  for (const k of ["hd", "sd", "silent"]) if (u[k]) return u[k];
  return null;
}

function fileName(url) {
  return decodeURIComponent((url.split(/[?#]/)[0].split("/").pop() || "").trim()) || undefined;
}

function watch(id) {
  return `${SITE}/watch/${String(id).toLowerCase()}`;
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /redgifs\.com\/(?:watch|ifr|i)\/([A-Za-z0-9]+)/i);
  const j = api(ctx, "/v2/gifs/" + id.toLowerCase());
  const gif = j.gif || {};
  const url = best(gif);
  if (!url) {
    if (gif.hls) ctx.useYtdlp("só há transmissão HLS");
    throw new Error("o RedGifs não informou o arquivo deste item");
  }
  return { url, name: fileName(url) };
}

// Pagina um endpoint da API até acabar ou até o limite de pedidos da chamada.
function paginate(ctx, path, key, state) {
  const out = [];
  const sep = path.includes("?") ? "&" : "?";
  for (let page = 1; ; page++) {
    if (state.used >= BUDGET) {
      state.cut = true;
      break;
    }
    state.used++;
    const j = api(ctx, `${path}${sep}page=${page}&count=${PAGE}`);
    out.push(...(j[key] || []));
    if (!j.pages || page >= j.pages) break;
  }
  return out;
}

// Itens de um gif: um só, ou as imagens da galeria a que ele pertence.
function items(ctx, gifs, state) {
  const seen = new Set();
  const out = [];
  const push = (g) => {
    if (!g || !g.id || seen.has(g.id)) return;
    seen.add(g.id);
    const url = best(g);
    out.push({ url: watch(g.id), name: url ? fileName(url) : undefined });
  };
  const galleries = new Set();
  for (const g of gifs) {
    if (g.gallery && !galleries.has(g.gallery) && state.used < BUDGET) {
      galleries.add(g.gallery);
      state.used++;
      const j = api(ctx, "/v2/gallery/" + encodeURIComponent(g.gallery));
      const inner = j.gifs || [];
      if (inner.length) {
        inner.forEach(push);
        continue;
      }
    }
    push(g);
  }
  return out;
}

export async function expand(link, ctx) {
  const m = link.url.match(/redgifs\.com\/users\/([^/?#]+)(?:\/collections(?:\/([^/?#]+))?)?/i);
  const user = decodeURIComponent(m[1]);
  const isCollections = /\/users\/[^/?#]+\/collections/i.test(link.url);
  const state = { used: 0, cut: false };
  const u = encodeURIComponent(user);

  // Todas as coleções do perfil: uma lista por coleção (expandidas depois).
  if (isCollections && !m[2]) {
    const cols = paginate(ctx, `/v2/users/${u}/collections`, "collections", state);
    if (!cols.length) ctx.offline("o perfil não tem coleções públicas");
    return {
      package: user + " - coleções",
      items: cols.map((c) => ({ url: `${SITE}/users/${u}/collections/${c.folderId}`, name: c.folderName })),
    };
  }

  let pkg;
  let gifs;
  if (m[2]) {
    const id = encodeURIComponent(m[2]);
    state.used++;
    const info = api(ctx, `/v2/users/${u}/collections/${id}`);
    pkg = `${user} - ${info.folderName || m[2]}`;
    gifs = paginate(ctx, `/v2/users/${u}/collections/${id}/gifs`, "gifs", state);
  } else {
    const q = ctx.url.query(link.url) || {};
    const order = q.order || "new";
    let path = `/v2/users/${u.toLowerCase()}/search?order=${encodeURIComponent(order)}`;
    // ?type=i (ou img) mostra as imagens; o padrão são os vídeos.
    if (q.type) path += "&type=" + encodeURIComponent(String(q.type)[0].toLowerCase());
    pkg = user;
    gifs = paginate(ctx, path, "gifs", state);
  }
  const out = items(ctx, gifs, state);
  if (!out.length) ctx.offline("nada público neste perfil ou coleção");
  if (state.cut) ctx.log(`redgifs: lista cortada em ${out.length} itens (limite de pedidos por chamada)`);
  return { package: pkg, items: out };
}
