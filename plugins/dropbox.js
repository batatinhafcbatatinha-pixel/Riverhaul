// Dropbox: links compartilhados. Basta pedir o download direto (dl=1);
// pastas chegam como um .zip.

export const manifest = {
  id: "dropbox",
  name: "Dropbox",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["dropbox.com", "dropboxusercontent.com"],
  patterns: ["https?://(www\\.)?dropbox\\.com/(s|sh|scl/fi|scl/fo)/.+"],
  maxConnections: { free: 8 },
};

export async function resolve(link) {
  let url = link.url.replace(/#.*$/, "");
  if (/[?&]dl=\d/.test(url)) url = url.replace(/([?&])dl=\d/, "$1dl=1");
  else url += (url.includes("?") ? "&" : "?") + "dl=1";
  // Último pedaço do caminho é o nome (pastas: sem extensão, vira .zip).
  const last = decodeURIComponent(url.split("?")[0].split("/").pop() || "");
  const isFolder = /\/(sh|scl\/fo)\//.test(url);
  return { url, name: last ? (isFolder ? last + ".zip" : last) : undefined };
}
