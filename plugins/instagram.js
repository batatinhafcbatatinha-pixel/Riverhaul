// Instagram: o link de um perfil vira um pacote por seção: o feed, os stories
// no ar, cada destaque (com o nome dele) e as fotos em que a pessoa foi marcada.
//
// Sem conta, a página pública do perfil traz só os 12 posts mais recentes e, em
// alguns perfis, os destaques. O resto do feed, os stories no ar e as fotos marcadas o Instagram
// só entrega a quem entrou: esses links ficam na lista com o motivo, e iniciar
// de novo depois de salvar a conta continua de onde parou.
//
// Um perfil grande não cabe numa chamada: cada seção devolve, no fim, o link
// da própria continuação (#riverhaul=feed&depois=…), marcado com `next`.

const SITE = "https://www.instagram.com";

export const manifest = {
  id: "instagram",
  name: "Instagram",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["instagram.com"],
  patterns: [],
  // Só perfis. Posts e reels (/p/, /reel/) seguem para o yt-dlp.
  listPatterns: [
    "^https?://(?:www\\.)?instagram\\.com/[A-Za-z0-9._]+/?(?:\\?[^#]*)?(?:#.*)?$",
  ],
  maxConnections: { free: 4 },
};

const SECTIONS = {
  feed: "Feed",
  stories: "Stories",
  destaques: "Destaques",
  marcadas: "Fotos marcadas",
};

// Páginas do site que têm o mesmo formato do link de um perfil.
const RESERVED = /^(?:about|accounts|api|challenge|developer|direct|explore|legal|p|press|reel|reels|stories|tv|web)$/i;

// O plugin pode fazer 60 requisições em 90 s por chamada; para antes disso.
const MAX_REQUESTS = 40;
const MAX_MS = 40000;
const PAUSE = 1.5;

// Consultas da página de quem entrou. O Instagram troca os ids de tempos em
// tempos: quando um deixa de valer, `discover` lê o novo nos scripts do site.
const QUERIES = {
  feed: {
    name: "PolarisProfilePostsTabContentQuery_connection",
    root: "xdt_api__v1__feed__user_timeline_graphql_connection",
    path: "/graphql/query",
    id: "30713472481587388",
    flags: [
      "PolarisFeaturesViewCountEnabled", "PolarisIsMobileWeb", "PolarisLinksInMediaEnabled",
      "PolarisMultiCaptionCarouselEnabled", "PolarisProductTagIndicatorEnabled",
      "PolarisReelsRecoDebugOverlayEnabled", "PolarisSEOIsCrawler", "PolarisShortDramaEnabled",
      "PolarisThreadsStyleCommentsEnabled",
    ],
  },
  marcadas: {
    name: "PolarisProfileTaggedTabContentQuery_connection",
    root: "xdt_api__v1__usertags__user_id__feed_connection",
    path: "/graphql/query",
    id: "28474042942277898",
    flags: [],
  },
  destaques: {
    name: "PolarisProfileStoryHighlightsTrayContentQuery",
    root: "highlights",
    path: "/api/graphql",
    id: "29801247896135976",
    flags: [],
  },
  reels: {
    name: "PolarisStoriesV3ReelPageGalleryQuery",
    root: "xdt_api__v1__feed__reels_media__connection",
    path: "/graphql/query",
    id: "29558612610465144",
    flags: ["PolarisCommunityNoteStoriesLabelEnabled", "PolarisLegalReportEnabled"],
  },
  post: {
    name: "PolarisPostActionLoadPostQueryShortcodeQuery",
    root: "xdt_api__v1__media__shortcode__web_info",
    path: "/api/graphql",
    id: "41556507780614350",
    flags: [
      "PolarisAdDebugToolEnabled", "PolarisFeaturesViewCountEnabled", "PolarisLegalReportEnabled",
      "PolarisLinksInMediaEnabled", "PolarisMultiCaptionCarouselEnabled",
      "PolarisProductTagIndicatorEnabled", "PolarisShortDramaEnabled",
      "PolarisThreadsStyleCommentsEnabled",
    ],
  },
};

// O site recusou por enquanto: não adianta insistir nesta chamada.
function refused(message) {
  const e = new Error(message);
  e.refused = true;
  return e;
}

const needsAccount = (what) =>
  refused(`o Instagram só mostra ${what} a quem entrou; salve a conta do Instagram em Contas e inicie de novo`);

function target(url) {
  const user = (/instagram\.com\/([A-Za-z0-9._]+)/i.exec(url) || [])[1];
  if (!user || RESERVED.test(user)) throw new Error("este link do Instagram não é de um perfil");
  const args = {};
  for (const part of (url.split("#")[1] || "").split("&")) {
    const [key, value] = part.split("=");
    if (value) args[key] = decodeURIComponent(value);
  }
  return {
    user: user.toLowerCase(),
    section: SECTIONS[args.riverhaul] ? args.riverhaul : null,
    at: { after: args.depois || null, skip: Number(args.pular) || 0 },
  };
}

function sectionLink(s, section, at, next) {
  let url = `${SITE}/${s.user}/#riverhaul=${section}`;
  if (at.after) url += "&depois=" + encodeURIComponent(at.after);
  if (at.skip) url += "&pular=" + at.skip;
  return { url, name: SECTIONS[section], package: pack(s, SECTIONS[section]), next };
}

const pack = (s, name) => `${s.user} - ${name}`;

// --- Requisições -----------------------------------------------------------

function request(s, method, url, options) {
  const started = Date.now();
  s.requests += 1;
  let r;
  try {
    r = s.ctx.http.request(method, url, options);
  } finally {
    s.ms += Date.now() - started;
  }
  if (/\/accounts\/login|\/challenge\//.test(r.url)) {
    throw refused(
      s.ctx.account
        ? "o Instagram não aceitou a sessão salva; entre de novo em Contas"
        : "o Instagram pediu login; tente mais tarde ou salve a conta do Instagram em Contas",
    );
  }
  if (r.status === 429 || /"require_login":\s*true/.test(r.text.slice(0, 500))) {
    throw refused("o Instagram limitou as consultas; tente de novo mais tarde");
  }
  return r;
}

const tired = (s) => s.requests >= MAX_REQUESTS || s.ms >= MAX_MS;

function page(s, path) {
  const r = request(s, "GET", SITE + path, {
    headers: {
      Accept: "text/html",
      "Sec-Fetch-Dest": "document",
      "Sec-Fetch-Mode": "navigate",
      "Sec-Fetch-Site": "none",
    },
  });
  if (!r.ok && r.status !== 404) throw new Error("o Instagram respondeu HTTP " + r.status);
  return r.text;
}

function open(ctx, user, section) {
  const s = { ctx, user, requests: 0, ms: 0 };
  s.path = `/${user}/` + (section === "marcadas" ? "tagged/" : "");
  s.text = page(s, s.path);
  s.id = ctx.regex(s.text, /"profile_id":"(\d+)"/);
  if (!s.id) ctx.offline("perfil do Instagram não encontrado");
  s.logged = !!ctx.account && !s.text.includes('"queryName":"PolarisLoggedOut');
  if (ctx.account && !s.logged) {
    throw refused("o Instagram não aceitou a sessão salva; entre de novo em Contas");
  }
  return s;
}

// --- Dados que vêm dentro da página pública ---------------------------------

// Todos os valores de `key` nos blocos JSON da página.
function embedded(text, key) {
  const found = [];
  const walk = (o) => {
    if (!o || typeof o !== "object") return;
    if (!Array.isArray(o) && o[key]) found.push(o[key]);
    for (const k in o) walk(o[k]);
  };
  let at = 0;
  while ((at = text.indexOf('<script type="application/json"', at)) >= 0) {
    const start = text.indexOf(">", at) + 1;
    const end = text.indexOf("</script>", start);
    if (end < 0) break;
    const json = text.slice(start, end);
    if (json.includes(`"${key}"`)) {
      try {
        walk(JSON.parse(json));
      } catch (_) {}
    }
    at = end;
  }
  return found;
}

const nodes = (connection) => ((connection || {}).edges || []).map((e) => e.node).filter(Boolean);
const hasNext = (connection) => !!((connection || {}).page_info || {}).has_next_page;

function publicProfile(s) {
  const all = embedded(s.text, "xig_user_by_username");
  if (all.some((u) => u.is_private)) {
    throw refused("este perfil é privado; salve em Contas uma conta do Instagram que o segue");
  }
  const pick = (key) => (all.find((u) => u[key]) || {})[key];
  const feed = pick("polaris_ordered_timeline_connection");
  if (!feed) throw new Error("o Instagram mudou a página do perfil; atualize o Riverhaul");
  return { feed, highlights: pick("lox_highlights_connection") };
}

// --- Consultas de quem entrou -------------------------------------------------

function discover(s, q) {
  const scripts = new Set(
    s.ctx.regexAll(s.text, /href="(https:\/\/static\.cdninstagram\.com\/rsrc\.php\/[^"]+?\.js[^"]*)"/),
  );
  let id = null;
  let flags = null;
  for (const url of scripts) {
    if (s.requests >= MAX_REQUESTS || (id && flags)) break;
    const js = request(s, "GET", url.replace(/&amp;/g, "&")).text;
    const op = js.indexOf(`__d("${q.name}_instagramRelayOperation"`);
    if (op >= 0) id = s.ctx.regex(js.slice(op, op + 400), /exports="(\d+)"/) || id;
    for (const kind of [".graphql", "$Parameters"]) {
      const head = `__d("${q.name}${kind}",[`;
      const at = js.indexOf(head);
      if (at < 0 || flags) continue;
      const deps = js.slice(at, js.indexOf("]", at + head.length));
      flags = [...new Set(s.ctx.regexAll(deps, /"(\w+)\.relayprovider"/))];
    }
  }
  return id && { id, flags: flags || q.flags };
}

function send(s, q, def, variables) {
  const find = (re) => s.ctx.regex(s.text, re) || "";
  const lsd = find(/"LSD",\[\],\{"token":"([^"]+)"/);
  const dtsg = find(/"dtsg":\{"token":"([^"]+)"/);
  const all = { ...variables };
  for (const flag of def.flags) {
    all[`__relay_internal__pv__${flag}relayprovider`] = !/SEOIsCrawler|IsMobileWeb|Debug/.test(flag);
  }
  const r = request(s, "POST", SITE + q.path, {
    headers: {
      Accept: "*/*",
      Origin: SITE,
      Referer: SITE + s.path,
      "Sec-Fetch-Dest": "empty",
      "Sec-Fetch-Mode": "cors",
      "Sec-Fetch-Site": "same-origin",
      "X-ASBD-ID": "359341",
      "X-CSRFToken": find(/"csrf_token":"([^"]+)"/),
      "X-FB-Friendly-Name": q.name,
      "X-FB-LSD": lsd,
      "X-IG-App-ID": "936619743392459",
      "X-Root-Field-Name": q.root,
    },
    form: {
      av: find(/"actorID":"([1-9]\d*)"/) || "0",
      __a: "1",
      __comet_req: "7",
      __d: "www",
      __user: "0",
      fb_dtsg: dtsg,
      jazoest: "2" + [...dtsg].reduce((sum, c) => sum + c.charCodeAt(0), 0),
      lsd,
      fb_api_caller_class: "RelayModern",
      fb_api_req_friendly_name: q.name,
      server_timestamps: "true",
      variables: JSON.stringify(all),
      doc_id: def.id,
    },
  });
  try {
    // Às vezes a resposta começa com "for (;;);".
    return JSON.parse(r.text.slice(r.text.indexOf("{"))).data[q.root] || null;
  } catch (_) {
    return null;
  }
}

function query(s, key, variables) {
  const q = QUERIES[key];
  let data = send(s, q, s.ctx.storage.get(q.name) || q, variables);
  if (!data) {
    const def = discover(s, q);
    data = def && send(s, q, def, variables);
    if (data) s.ctx.storage.set(q.name, def);
  }
  if (!data) throw new Error("o Instagram não respondeu à consulta; tente de novo ou atualize o Riverhaul");
  return data;
}

function reels(s, ids) {
  const out = [];
  let after = null;
  for (;;) {
    const found = query(s, "reels", { initial_reel_id: ids[0], reel_ids: ids, first: 3, last: 2, after });
    out.push(...nodes(found));
    const next = hasNext(found) ? found.page_info.end_cursor : null;
    if (!next || next === after) return out;
    after = next;
  }
}

// --- Fotos e vídeos -------------------------------------------------------------

// A maior versão. Sem as medidas, a primeira: o site manda da maior para a menor.
function largest(list) {
  const area = (v) => (v.width || 0) * (v.height || 0);
  return (list || []).reduce((best, v) => (!best || area(v) > area(best) ? v : best), null);
}

const mediaUrl = (m) =>
  (largest(m.video_versions) || largest((m.image_versions2 || {}).candidates) || {}).url || null;

const complete = (post) =>
  (post.carousel_media || []).length > 0 ||
  (post.media_type !== 8 && !!mediaUrl(post) && (post.media_type !== 2 || !!largest(post.video_versions)));

function files(post, packageName, owner) {
  const list = (post.carousel_media || []).length ? post.carousel_media : [post];
  const taken = post.taken_at ? new Date(post.taken_at * 1000).toISOString().slice(0, 10) : "";
  const base = [taken, owner, post.code || post.pk].filter(Boolean).join(" ");
  const wide = String(list.length).length;
  return list.flatMap((m, i) => {
    const url = mediaUrl(m);
    if (!url) return [];
    const ext = largest(m.video_versions) ? "mp4" : (/\.(\w{3,4})(?:\?|$)/.exec(url) || [])[1] || "jpg";
    const order = list.length > 1 ? " " + String(i + 1).padStart(wide, "0") : "";
    return [{ url, name: `${base}${order}.${ext}`, package: packageName }];
  });
}

const reelFiles = (s, reel, name) => (reel.items || []).flatMap((m) => files(m, pack(s, name)));
const highlightName = (reel) => (reel.title || "").trim() || "Destaque " + String(reel.id).replace(/\D/g, "");

// --- Seções -----------------------------------------------------------------------

// Junta os arquivos de `steps` até acabar ou chegar perto do limite. Se o site
// recusar no meio, fica o que já veio e a continuação tenta o resto.
function collect(s, section, at, step) {
  const items = [];
  let here = at;
  while (here) {
    let next;
    try {
      const got = step(here);
      items.push(...got.items);
      next = got.next;
    } catch (e) {
      if (!items.length) throw e;
      s.ctx.log(`${section}: ${e.message}`);
      next = here;
      items.push(sectionLink(s, section, next, true));
      break;
    }
    if (next && (tired(s) || s.single)) {
      items.push(sectionLink(s, section, next, true));
      break;
    }
    if (next) s.ctx.wait(PAUSE);
    here = next;
  }
  return items;
}

// Onde a próxima página começa; nulo no fim (ou se o site repetir a posição).
function following(connection, at, count) {
  const end = hasNext(connection) ? connection.page_info.end_cursor : null;
  return end && end !== at.after ? { after: end, skip: Math.max(0, at.skip - count) } : null;
}

function posts(s, section, at) {
  const variables = {
    feed: {
      data: {
        count: 12,
        include_reel_media_seen_timestamp: true,
        include_relationship_info: true,
        latest_besties_reel_media: true,
        latest_reel_media: true,
      },
      include_multi_captions: true,
      username: s.user,
    },
    marcadas: { count: 12, user_id: s.id },
  }[section];
  return collect(s, section, at, (here) => {
    const found = query(s, section, { ...variables, after: here.after, before: null, first: 12, last: null });
    const list = nodes(found);
    const items = list.slice(here.skip).flatMap((post) => {
      if (!complete(post) && post.code) {
        post = (query(s, "post", { shortcode: post.code }).items || [])[0] || post;
      }
      const owner = section === "marcadas" ? (post.user || {}).username : null;
      return files(post, pack(s, SECTIONS[section]), owner);
    });
    return { items, next: following(found, here, list.length) };
  });
}

function highlights(s, at) {
  return collect(s, "destaques", at, (here) => {
    const tray = query(s, "destaques", { user_id: s.id, after: here.after });
    const ids = nodes(tray).map((n) => String(n.id).replace(/^(?=\d)/, "highlight:"));
    const some = ids.slice(here.skip, here.skip + 5);
    const items = some.length ? reels(s, some).flatMap((r) => reelFiles(s, r, highlightName(r))) : [];
    const skip = here.skip + some.length;
    const next = skip < ids.length ? { after: here.after, skip } : following(tray, { ...here, skip: 0 }, 0);
    return { items, next };
  });
}

function publicFeed(s, profile) {
  const list = nodes(profile.feed);
  const items = list.flatMap((node) => {
    const media = embedded(page(s, `/p/${node.code}/`), "xig_polaris_media")[0];
    const post = media && media.if_not_gated_logged_out;
    if (!post) s.ctx.log(`post ${node.code}: o Instagram não mostrou sem conta`);
    return post ? files(post, pack(s, SECTIONS.feed)) : [];
  });
  if (hasNext(profile.feed)) items.push(sectionLink(s, "feed", { skip: list.length }, true));
  return items;
}

function publicHighlights(s, at) {
  const connection = publicProfile(s).highlights;
  const list = nodes(connection);
  if (at.after || (at.skip >= list.length && hasNext(connection))) {
    throw needsAccount("o resto dos destaques");
  }
  return collect(s, "destaques", at, (here) => {
    const found = embedded(
      page(s, `/stories/highlights/${list[here.skip].id}/`),
      "xdt_api__v1__feed__reels_media__connection",
    );
    const items = found.flatMap(nodes).flatMap((r) => reelFiles(s, r, highlightName(r)));
    // Em muitos perfis o site lista os destaques, mas entrega cada um vazio.
    if (!items.length) throw needsAccount("os destaques deste perfil");
    const skip = here.skip + 1;
    return { items, next: skip < list.length || hasNext(connection) ? { skip } : null };
  });
}

function read(s, section, at) {
  if (section === "stories") return reels(s, [s.id]).flatMap((r) => reelFiles(s, r, SECTIONS.stories));
  return section === "destaques" ? highlights(s, at) : posts(s, section, at);
}

function wholeProfile(s) {
  const start = { after: null, skip: 0 };
  const items = [];
  if (!s.logged) {
    const profile = publicProfile(s);
    // O que falhar aqui vira um link próprio, que mostra o motivo na lista.
    try {
      items.push(...publicFeed(s, profile));
    } catch (e) {
      s.ctx.log("feed: " + e.message);
      items.push(sectionLink(s, "feed", start));
    }
    if (nodes(profile.highlights).length) items.push(sectionLink(s, "destaques", start));
    items.push(sectionLink(s, "stories", start), sectionLink(s, "marcadas", start));
    return items;
  }
  // Uma página de cada, para não listar uma seção vazia; o resto vem depois.
  s.single = true;
  for (const section of ["feed", "stories", "destaques", "marcadas"]) {
    try {
      items.push(...read(s, section, start));
    } catch (e) {
      s.ctx.log(`${section}: ${e.message}`);
      items.push(sectionLink(s, section, start));
    }
  }
  if (!items.length) throw new Error("este perfil está vazio, ou é privado e a conta salva não o segue");
  return items;
}

export async function expand(link, ctx) {
  const { user, section, at } = target(link.url);
  if (!ctx.account) {
    if (section === "stories") throw needsAccount("os stories no ar");
    if (section === "marcadas") throw needsAccount("as fotos marcadas");
    if (section === "feed" && (at.after || at.skip)) throw needsAccount("o resto do feed");
  }
  const s = open(ctx, user, section);
  if (!section) return { items: wholeProfile(s) };
  if (s.logged) return { items: read(s, section, at) };
  return { items: section === "feed" ? publicFeed(s, publicProfile(s)) : publicHighlights(s, at) };
}
