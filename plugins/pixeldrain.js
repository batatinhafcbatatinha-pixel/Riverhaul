// Pixeldrain: arquivos (/u/ID) e listas (/l/ID), pela API pública.
// O site informa o SHA-256, conferido depois do download.

export const manifest = {
  id: "pixeldrain",
  name: "Pixeldrain",
  version: "1.0.0",
  author: "Vazão",
  domains: ["pixeldrain.com", "pixeldra.in"],
  patterns: ["https?://(www\\.)?(pixeldrain\\.com|pixeldra\\.in)/(u|api/file)/[A-Za-z0-9]+"],
  listPatterns: ["https?://(www\\.)?(pixeldrain\\.com|pixeldra\\.in)/l/[A-Za-z0-9]+"],
  maxConnections: { free: 4 },
};

const API = "https://pixeldrain.com/api";

function apiGet(ctx, path) {
  const r = ctx.http.get(API + path, { headers: { Accept: "application/json" } });
  if (r.status === 404) ctx.offline("removido ou link errado");
  let data;
  try {
    data = r.json();
  } catch (_) {
    throw new Error("o Pixeldrain respondeu HTTP " + r.status);
  }
  if (!r.ok || data.success === false) {
    throw new Error("Pixeldrain: " + (data.message || data.value || "HTTP " + r.status));
  }
  return data;
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /\/(?:u|api\/file)\/([A-Za-z0-9]+)/);
  const info = apiGet(ctx, `/file/${id}/info`);
  return {
    url: `${API}/file/${id}?download`,
    name: info.name,
    hash: info.hash_sha256 ? { algo: "sha256", hex: info.hash_sha256 } : undefined,
  };
}

export async function expand(link, ctx) {
  const id = ctx.regex(link.url, /\/l\/([A-Za-z0-9]+)/);
  const list = apiGet(ctx, `/list/${id}`);
  return {
    package: list.title || undefined,
    items: (list.files || []).map((f) => ({
      url: `https://pixeldrain.com/u/${f.id}`,
      name: f.name,
      size: f.size,
    })),
  };
}
