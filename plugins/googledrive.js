// Google Drive: arquivos públicos. Arquivos grandes mostram um aviso
// ("não foi possível verificar se há vírus"); o formulário dele leva ao download.

export const manifest = {
  id: "googledrive",
  name: "Google Drive",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["drive.google.com", "docs.google.com", "drive.usercontent.google.com"],
  patterns: [
    "https?://drive\\.google\\.com/file/d/[\\w-]+",
    "https?://(drive|docs)\\.google\\.com/(open|uc)\\?.*\\bid=[\\w-]+",
    "https?://drive\\.usercontent\\.google\\.com/download\\?.*\\bid=[\\w-]+",
  ],
  maxConnections: { free: 4 },
};

function nameFrom(disposition) {
  if (!disposition) return undefined;
  const star = /filename\*=UTF-8''([^;]+)/i.exec(disposition);
  if (star) return decodeURIComponent(star[1]);
  const plain = /filename="?([^";]+)"?/i.exec(disposition);
  return plain ? plain[1] : undefined;
}

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /(?:\/d\/|[?&]id=)([\w-]{10,})/);
  const direct = `https://drive.usercontent.google.com/download?id=${id}&export=download`;
  // Pede 1 byte: se for o arquivo, já sabemos o nome sem baixar nada.
  const r = ctx.http.get(direct, { headers: { Range: "bytes=0-0" } });
  if (r.status === 404) ctx.offline("removido ou link errado");
  const type = r.header("content-type") || "";
  if (r.status === 403 || /accounts\.google\.com/.test(r.url)) {
    throw new Error("arquivo privado: o dono precisa liberar \"qualquer pessoa com o link\"");
  }
  if (!type.includes("text/html")) {
    return { url: direct, name: nameFrom(r.header("content-disposition")) };
  }
  if (/quota|too many users|excedeu/i.test(r.text) && !ctx.html.first(r.text, "form#download-form")) {
    throw new Error("limite de downloads do arquivo atingido no Google Drive; tente mais tarde");
  }
  const form = ctx.html.form(r.text, "form#download-form");
  if (!form) throw new Error("o Google Drive mudou a página de aviso: formulário não encontrado");
  const query = Object.entries(form.fields)
    .map(([k, v]) => encodeURIComponent(k) + "=" + encodeURIComponent(v))
    .join("&");
  const action = ctx.url.join(r.url, form.action || "/download");
  const name = ctx.html.text(r.text, ".uc-name-size a") || undefined;
  return { url: action + (action.includes("?") ? "&" : "?") + query, name };
}
