// Yandex Disk (disk.yandex.ru/.com/…, yadi.sk): pastas e arquivos públicos,
// pela API pública oficial (cloud-api.yandex.net). Subpastas viram pacotes
// próprios; cada arquivo traz o SHA-256, conferido no fim. O link direto
// expira, então é pedido de novo a cada download.

const HOST = "https?://(?:disk\\.yandex\\.[a-z.]+|yadi\\.sk)";

export const manifest = {
  id: "yandexdisk",
  name: "Yandex Disk",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["disk.yandex.ru", "disk.yandex.com", "disk.yandex.com.tr", "disk.yandex.kz", "disk.yandex.by", "yadi.sk"],
  patterns: [`${HOST}/[di]/[A-Za-z0-9_-]+/?#vzfile=.+`],
  listPatterns: [`${HOST}/[di]/[A-Za-z0-9_-]+/?(#vzpath=[^#]*)?$`],
  maxConnections: { free: 4 },
};

const API = "https://cloud-api.yandex.net/v1/disk/public/resources";

function parse(url) {
  const m = url.match(/^(https?:\/\/[^/]+\/[di]\/[A-Za-z0-9_-]+)/);
  const frag = url.match(/#vz(file|path)=(.*)$/);
  return { key: m[1], path: frag ? decodeURIComponent(frag[2]) : "" };
}

function api(ctx, url) {
  const r = ctx.http.get(url, { headers: { Accept: "application/json" } });
  let j = {};
  try {
    j = r.json();
  } catch (_) {
    throw new Error("o Yandex Disk respondeu HTTP " + r.status);
  }
  if (j.error === "DiskNotFoundError" || r.status === 404) ctx.offline("removido ou link privado");
  if (j.error) throw new Error("Yandex Disk: " + (j.description || j.error));
  return j;
}

const q = (key, path) =>
  "public_key=" + encodeURIComponent(key) + (path ? "&path=" + encodeURIComponent(path) : "");

function fileItem(key, f) {
  return {
    url: `${key}#vzfile=${encodeURIComponent(f.path)}`,
    name: f.name,
    size: f.size,
    hash: f.sha256 ? { algo: "sha256", hex: f.sha256 } : f.md5 ? { algo: "md5", hex: f.md5 } : undefined,
  };
}

export async function expand(link, ctx) {
  const { key, path } = parse(link.url);
  const items = [];
  let title = "";
  for (let offset = 0; offset < 100000; ) {
    const j = api(ctx, `${API}?${q(key, path)}&limit=200&offset=${offset}`);
    if (!title) title = j.name || "";
    if (j.type === "file") return [fileItem(key, { ...j, path: j.path || "/" })];
    const page = (j._embedded && j._embedded.items) || [];
    for (const it of page) {
      if (it.type === "dir") items.push({ url: `${key}#vzpath=${encodeURIComponent(it.path)}`, package: it.name });
      else items.push(fileItem(key, it));
    }
    offset += page.length;
    if (!page.length || offset >= ((j._embedded && j._embedded.total) || 0)) break;
  }
  if (!items.length) ctx.offline("pasta vazia");
  return { package: title || undefined, items };
}

export async function resolve(link, ctx) {
  const { key, path } = parse(link.url);
  // Arquivo publicado sozinho: o caminho é "/" (a API recusa path=/ nesse caso).
  const j = api(ctx, `${API}/download?${q(key, path === "/" ? "" : path)}`);
  if (!j.href) throw new Error("o Yandex Disk não liberou o link");
  return { url: j.href };
}
