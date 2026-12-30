// GitHub: o link do repositório lista os arquivos do último release; o de
// uma página de release (/releases/tag/TAG), os daquele release. Links
// diretos (/releases/download/…) baixam sem plugin, e os de arquivos do
// código (/blob/…) ficam com a configuração nativa "github".

const HOST = "https?://(?:www\\.)?github\\.com";
const REPO = "[A-Za-z0-9-]+/[A-Za-z0-9._-]+";

export const manifest = {
  id: "github-releases",
  name: "GitHub Releases",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["github.com"],
  patterns: [],
  listPatterns: [
    `${HOST}/${REPO}/?(?:[?#].*)?$`,
    `${HOST}/${REPO}/releases(?:/latest|/tag/[^/?#]+)?/?(?:[?#].*)?$`,
  ],
};

// Páginas do próprio site com o mesmo formato de dono/repositório.
const NOT_OWNERS = [
  "about", "apps", "collections", "customer-stories", "enterprise", "events", "explore",
  "features", "issues", "login", "marketplace", "notifications", "orgs", "pricing", "pulls",
  "search", "security", "settings", "site", "solutions", "sponsors", "stars", "topics",
  "trending", "users",
];

function api(ctx, path) {
  const r = ctx.http.get("https://api.github.com/repos/" + path, {
    headers: { Accept: "application/vnd.github+json" },
  });
  if (r.status === 404) return null;
  if (r.status === 403 || r.status === 429) {
    throw new Error("o GitHub limitou as consultas deste endereço; tente de novo em uma hora");
  }
  if (!r.ok) throw new Error("o GitHub respondeu HTTP " + r.status);
  return r.json();
}

export async function expand(link, ctx) {
  const [, owner, rest] = /github\.com\/([^/?#]+)\/([^/?#]+)/i.exec(link.url);
  if (NOT_OWNERS.includes(owner.toLowerCase())) {
    throw new Error("esta página do GitHub não é um repositório");
  }
  const repo = rest.replace(/\.git$/, "");
  const base = `${owner}/${repo}/releases`;
  const tag = ctx.regex(link.url, /\/releases\/tag\/([^/?#]+)/);
  let release;
  if (tag) {
    release = api(ctx, `${base}/tags/${tag}`);
  } else {
    // "latest" ignora pré-lançamentos; sem nenhum estável, vale o mais novo.
    release = api(ctx, `${base}/latest`) || (api(ctx, `${base}?per_page=1`) || [])[0];
  }
  if (!release) ctx.offline(tag ? "release não encontrado" : "o repositório não tem releases");
  const items = (release.assets || []).map((a) => {
    const sha = /^sha256:([0-9a-f]{64})$/i.exec(a.digest || "");
    return {
      url: a.browser_download_url,
      name: a.name,
      size: a.size,
      hash: sha ? { algo: "sha256", hex: sha[1] } : undefined,
    };
  });
  if (!items.length) throw new Error(`o release ${release.tag_name} não tem arquivos`);
  return { package: `${repo} ${release.tag_name}`, items };
}
