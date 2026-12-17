// Pixeldrain: arquivos (/u/ID), listas (/l/ID) e pastas (/d/ID).
//
// O download passa pelo espelho do pixeldrain-bypass (cdn.pixeldrain.eu.cc),
// bem mais rápido que o limite do plano grátis (~24 MB/s contra ~1 MB/s nos
// testes). O espelho não aceita pedaços (Range): baixa numa conexão só e não
// retoma do meio. O SHA-256 vem da API oficial e é conferido no fim, então um
// arquivo adulterado pelo espelho vai para a quarentena. Se o espelho falhar,
// usa o servidor oficial.

export const manifest = {
  id: "pixeldrain",
  name: "Pixeldrain",
  version: "1.1.0",
  author: "Vazão",
  domains: ["pixeldrain.com", "pixeldra.in", "pixeldrain.net", "pixeldrain.dev"],
  patterns: [
    "https?://(www\\.)?(pixeldrain\\.(com|net|dev)|pixeldra\\.in)/(u|api/file)/[A-Za-z0-9]+",
    "https?://(www\\.)?(pixeldrain\\.(com|net|dev)|pixeldra\\.in)/d/[A-Za-z0-9]+/.+",
  ],
  listPatterns: [
    "https?://(www\\.)?(pixeldrain\\.(com|net|dev)|pixeldra\\.in)/l/[A-Za-z0-9]+",
    "https?://(www\\.)?(pixeldrain\\.(com|net|dev)|pixeldra\\.in)/d/[A-Za-z0-9]+/?(\\?.*)?$",
  ],
  maxConnections: { free: 4 },
};

const API = "https://pixeldrain.com/api";
const BYPASS = "https://cdn.pixeldrain.eu.cc";

function apiGet(ctx, url) {
  const r = ctx.http.get(url, { headers: { Accept: "application/json" } });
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

// O espelho responde? (redireciona para um dos servidores dele)
function bypassUp(ctx, url) {
  try {
    const r = ctx.http.head(url, { followRedirects: false });
    return r.status >= 200 && r.status < 400;
  } catch (_) {
    return false;
  }
}

export async function resolve(link, ctx) {
  // Arquivo dentro de uma pasta (/d/ID/caminho): sem hash na API.
  const inDir = ctx.regex(link.url, /\/d\/([A-Za-z0-9]+\/[^?#]+)/, 1);
  if (inDir) {
    const name = decodeURIComponent(inDir.split("/").pop());
    const viaBypass = `${BYPASS}/${inDir}`;
    if (bypassUp(ctx, viaBypass)) return { url: viaBypass, name, maxConnections: 1 };
    return { url: `${API}/filesystem/${inDir}?attach`, name };
  }

  const id = ctx.regex(link.url, /\/(?:u|api\/file)\/([A-Za-z0-9]+)/);
  const info = apiGet(ctx, `${API}/file/${id}/info`);
  const hash = info.hash_sha256 ? { algo: "sha256", hex: info.hash_sha256 } : undefined;
  const viaBypass = `${BYPASS}/${id}`;
  if (bypassUp(ctx, viaBypass)) {
    return { url: viaBypass, name: info.name, hash, maxConnections: 1 };
  }
  ctx.log("pixeldrain: espelho fora do ar, usando o servidor oficial");
  return { url: `${API}/file/${id}?download`, name: info.name, hash };
}

export async function expand(link, ctx) {
  const list = ctx.regex(link.url, /\/l\/([A-Za-z0-9]+)/);
  if (list) {
    const data = apiGet(ctx, `${API}/list/${list}`);
    return {
      package: data.title || undefined,
      items: (data.files || []).map((f) => ({
        url: `https://pixeldrain.com/u/${f.id}`,
        name: f.name,
        size: f.size,
      })),
    };
  }
  // Pasta: a API de sistema de arquivos lista os filhos.
  const dir = ctx.regex(link.url, /\/d\/([A-Za-z0-9]+)/);
  const data = apiGet(ctx, `${BYPASS}/proxy-api/filesystem/${dir}`);
  const node = (data.path && data.path[data.base_index || 0]) || {};
  return {
    package: node.name || undefined,
    items: (data.children || [])
      .filter((c) => c.type === "file" && c.name !== ".search_index.gz")
      .map((c) => ({
        url: `https://pixeldrain.com/d/${dir}/${encodeURIComponent(c.name)}`,
        name: c.name,
        size: c.file_size,
      })),
  };
}
