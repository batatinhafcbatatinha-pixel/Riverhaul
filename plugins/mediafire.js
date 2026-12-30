// MediaFire: arquivos (página com o botão de download) e pastas (API pública).

export const manifest = {
  id: "mediafire",
  name: "MediaFire",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["mediafire.com"],
  patterns: [
    "https?://(www\\.)?mediafire\\.com/(file|file_premium|download|view)/[A-Za-z0-9]+",
    "https?://(www\\.)?mediafire\\.com/\\?[A-Za-z0-9]+",
  ],
  listPatterns: ["https?://(www\\.)?mediafire\\.com/folder/[A-Za-z0-9]+"],
  maxConnections: { free: 1 },
  maxDownloads: 4,
};

export async function resolve(link, ctx) {
  const page = ctx.http.get(link.url);
  if (/error\.php|errno=/.test(page.url)) ctx.offline("removido, privado ou link errado");
  if (!page.ok) throw new Error("o MediaFire respondeu HTTP " + page.status);
  const btn = ctx.html.first(page.text, "a#downloadButton");
  if (!btn) {
    if (/password|senha/i.test(page.text) && ctx.html.first(page.text, "input[type=password]")) {
      throw new Error("arquivo protegido por senha (ainda não suportado)");
    }
    throw new Error("o MediaFire mudou a página: botão de download não encontrado");
  }
  let url = btn.attrs.href || "";
  // Às vezes o link vem embaralhado em base64.
  if (!/^https?:\/\//.test(url) && btn.attrs["data-scrambled-url"]) {
    url = ctx.base64.decode(btn.attrs["data-scrambled-url"]);
  }
  if (!/^https?:\/\//.test(url)) throw new Error("link de download não encontrado na página");
  const name =
    ctx.html.text(page.text, ".dl-btn-label") ||
    ctx.html.text(page.text, "div.filename") ||
    undefined;
  return { url, name, headers: { Referer: page.url } };
}

export async function expand(link, ctx) {
  const key = ctx.regex(link.url, /\/folder\/([A-Za-z0-9]+)/);
  const api = "https://www.mediafire.com/api/1.5/folder";
  const info = ctx.http.get(`${api}/get_info.php?folder_key=${key}&response_format=json`).json();
  if (info.response?.result !== "Success") ctx.offline("pasta removida ou privada");
  const items = [];
  for (let chunk = 1; chunk <= 50; chunk++) {
    const r = ctx.http
      .get(`${api}/get_content.php?folder_key=${key}&content_type=files&chunk=${chunk}&response_format=json`)
      .json();
    const content = r.response?.folder_content;
    if (!content) break;
    for (const f of content.files || []) {
      items.push({
        url: f.links?.normal_download || `https://www.mediafire.com/file/${f.quickkey}`,
        name: f.filename,
        size: Number(f.size) || undefined,
      });
    }
    if (content.more_chunks !== "yes") break;
  }
  return { package: info.response?.folder_info?.name, items };
}
