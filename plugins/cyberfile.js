// CyberFile (cyberfile.me / cyberfile.su): arquivos e pastas, inclusive
// pastas com senha. O link de download (com token) sai de file_details.

const HOST = "https?://(?:www\\.)?cyberfile\\.(?:me|su)";

export const manifest = {
  id: "cyberfile",
  name: "CyberFile",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["cyberfile.me", "cyberfile.su"],
  patterns: [`${HOST}/[A-Za-z0-9]{3,8}/?(?:[?#].*)?$`],
  listPatterns: [`${HOST}/(folder|shared)/[^?#]+`],
  maxConnections: { free: 2 },
};

const SITE = "https://cyberfile.me";
const AJAX = { "X-Requested-With": "XMLHttpRequest", Accept: "application/json, text/javascript, */*" };

function needsPassword(text) {
  return /albumPasswordModel|This folder requires a password/i.test(text);
}

function unlock(ctx, page, folderId, password, referer) {
  if (!needsPassword(page)) return;
  if (!password) ctx.needPassword("a pasta do CyberFile pede senha");
  const id =
    ctx.regex(page, /value="(\d+)"\s+(?:id|name)="folderId"/) || folderId;
  const r = ctx.http.post(`${SITE}/ajax/folder_password_process`, {
    form: { submitme: "1", folderId: id, folderPassword: password },
    headers: { ...AJAX, Referer: referer },
  });
  let ok = false;
  try {
    ok = r.json().success === true;
  } catch (_) {
    ok = false;
  }
  if (!ok) ctx.needPassword("a senha do CyberFile está errada");
}

export async function resolve(link, ctx) {
  const page = ctx.http.get(link.url.replace(/^https?:\/\/[^/]+/, SITE));
  if (page.status === 404) ctx.offline("removido");
  if (!page.ok) throw new Error("o CyberFile respondeu HTTP " + page.status);
  unlock(ctx, page.text, null, link.password, link.url);
  const id = ctx.regex(page.text, /showFileInformation\((\d+)/);
  if (!id) {
    if (/file has been removed|no longer available|not found/i.test(page.text)) ctx.offline("removido");
    throw new Error("a página do CyberFile não tem o id do arquivo (o site mudou?)");
  }
  const r = ctx.http.post(`${SITE}/account/ajax/file_details`, {
    form: { u: id },
    headers: { ...AJAX, Referer: link.url },
  });
  const html = r.ok ? r.json().html || "" : "";
  const url = ctx.regex(html, /openUrl\('([^']+)'\)/);
  if (!url) {
    if (/password/i.test(html)) ctx.needPassword("o arquivo do CyberFile pede senha");
    throw new Error("o CyberFile não liberou o link (HTTP " + r.status + ")");
  }
  const name = (ctx.regex(page.text, /<title>([^<]+?)\s*-\s*CyberFile/i) || "").trim();
  return { url, name: name || undefined, headers: { Referer: SITE + "/" } };
}

export async function expand(link, ctx) {
  const url = link.url.replace(/^https?:\/\/[^/]+/, SITE);
  const page = ctx.http.get(url);
  if (page.status === 404) ctx.offline("pasta removida");
  if (!page.ok) throw new Error("o CyberFile respondeu HTTP " + page.status);
  const nodeId = ctx.regex(page.text, /loadImages\('(?:folder|shared)',\s*'([^']+)'/);
  const type = ctx.regex(page.text, /loadImages\('(folder|shared)'/) || "folder";
  if (!nodeId) ctx.offline("pasta vazia ou removida");
  unlock(ctx, page.text, nodeId, link.password, url);
  const items = [];
  let title = "";
  for (let p = 1; p <= 200; p++) {
    const r = ctx.http.post(`${SITE}/account/ajax/load_files`, {
      form: { pageType: type, nodeId, pageStart: String(p), perPage: "0", filterOrderBy: "" },
      headers: { ...AJAX, Referer: url },
    });
    if (!r.ok) throw new Error("o CyberFile respondeu HTTP " + r.status);
    const j = r.json();
    const html = j.html || "";
    if (!title) title = String(j.page_title || "").trim();
    if (needsPassword(html)) ctx.needPassword("a pasta do CyberFile pede senha");
    let fresh = 0;
    for (const el of ctx.html.select(html, "[dtfullurl]")) {
      const full = el.attrs.dtfullurl;
      if (!full || items.some((i) => (i.url || i) === full)) continue;
      fresh++;
      if (el.attrs.fileid) {
        items.push({
          url: full,
          name: el.attrs.dtfilename || undefined,
          size: Number(el.attrs.dtsizeraw) || undefined,
        });
      } else if (el.attrs.folderid) {
        items.push({ url: full, package: el.attrs.dtfilename || undefined });
      }
    }
    // Uma página traz tudo quando perPage=0; para se não veio nada novo.
    if (!fresh || !/pageStart|page-link|paginat/i.test(html)) break;
  }
  if (!items.length) ctx.offline("pasta vazia");
  return { package: title || undefined, password: link.password || undefined, items };
}
