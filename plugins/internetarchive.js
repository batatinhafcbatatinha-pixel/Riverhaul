// Internet Archive (archive.org): itens inteiros (/details/ID) e arquivos
// (/download/ID/caminho). Usa a API de metadados: nome, tamanho e SHA-1 de
// cada arquivo, que é conferido depois do download.
//
// Ao abrir um item, vêm só os arquivos originais: as cópias que o próprio
// Archive gera (miniaturas, MP3 de um FLAC, torrents, XML de metadados)
// ficam de fora. Um arquivo derivado colado direto continua baixando.

export const manifest = {
  id: "internetarchive",
  name: "Internet Archive",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["archive.org"],
  patterns: ["https?://(www\\.)?archive\\.org/(download|details)/[^/?#]+/[^?#]+"],
  listPatterns: ["https?://(www\\.)?archive\\.org/(details|download)/[^/?#]+/?(\\?.*|#.*)?$"],
  maxConnections: { free: 4 },
};

const SKIP = /(_meta\.xml|_files\.xml|_reviews\.xml|_meta\.sqlite|\.torrent|__ia_thumb\.jpg)$/i;

// Cada pedaço do caminho é codificado; as barras ficam.
const encodePath = (p) => p.split("/").map(encodeURIComponent).join("/");

function metadata(ctx, id) {
  const r = ctx.http.get(`https://archive.org/metadata/${encodeURIComponent(id)}`, {
    headers: { Accept: "application/json" },
  });
  if (!r.ok) throw new Error("archive.org respondeu HTTP " + r.status);
  const m = r.json();
  // Item inexistente: a API responde {} com 200.
  if (!m || !m.metadata) ctx.offline("item não existe");
  if (m.is_dark) ctx.offline("item retirado do ar");
  return m;
}

const first = (v) => (Array.isArray(v) ? v[0] : v);

function checksum(f) {
  if (f.sha1) return { algo: "sha1", hex: String(f.sha1) };
  if (f.md5) return { algo: "md5", hex: String(f.md5) };
  return undefined;
}

function restricted(m) {
  const r = first(m.metadata["access-restricted-item"]);
  return r === true || r === "true";
}

export async function resolve(link, ctx) {
  const m = link.url.match(/archive\.org\/(?:download|details)\/([^/?#]+)\/([^?#]+)/);
  const id = decodeURIComponent(m[1]);
  const path = decodeURIComponent(m[2]);
  const url = `https://archive.org/download/${encodeURIComponent(id)}/${encodePath(path)}`;
  // Veio da lista do item: nome e hash já são conhecidos.
  if (link.hash) return { url, name: path.split("/").pop() };
  const meta = metadata(ctx, id);
  const f = (meta.files || []).find((x) => x.name === path);
  if (!f) ctx.offline(`${path} não está no item ${id}`);
  if (f.private === "true" || restricted(meta)) {
    throw new Error("este item do Archive só baixa com conta (empréstimo ou acesso restrito)");
  }
  return { url, name: path.split("/").pop(), hash: checksum(f) };
}

export async function expand(link, ctx) {
  const id = decodeURIComponent(ctx.regex(link.url, /archive\.org\/(?:details|download)\/([^/?#]+)/));
  const meta = metadata(ctx, id);
  if (restricted(meta)) {
    throw new Error("este item do Archive só baixa com conta (empréstimo ou acesso restrito)");
  }
  const files = (meta.files || []).filter(
    (f) => f.source !== "metadata" && !SKIP.test(f.name) && f.private !== "true",
  );
  const originals = files.filter((f) => f.source === "original");
  const chosen = originals.length ? originals : files;
  if (!chosen.length) ctx.offline("o item não tem arquivos para baixar");
  return {
    package: String(first(meta.metadata.title) || id),
    items: chosen
      .sort((a, b) => a.name.localeCompare(b.name))
      .map((f) => ({
        url: `https://archive.org/download/${encodeURIComponent(id)}/${encodePath(f.name)}`,
        name: f.name.split("/").pop(),
        size: f.size ? Number(f.size) : undefined,
        hash: checksum(f),
      })),
  };
}
