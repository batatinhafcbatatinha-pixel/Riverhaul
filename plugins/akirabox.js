// AkiraBox (akirabox.to / akirabox.com): /<id>/file.
// O download sai de POST /api/files/<id>/download, como o site faz. Se o
// site pedir o Turnstile, o Riverhaul resolve (navegador interno fora da tela,
// serviço do usuário ou, por último, a janela manual) e repete com o token.

const HOST = "https?://(?:www\\.)?akirabox\\.(?:to|com)";

export const manifest = {
  id: "akirabox",
  name: "AkiraBox",
  version: "1.1.0",
  author: "Riverhaul",
  domains: ["akirabox.to", "akirabox.com"],
  patterns: [`${HOST}/[A-Za-z0-9]{8,}(/file)?/?(?:[?#].*)?$`],
  maxConnections: { free: 1 },
};

const SITE = "https://akirabox.to";

export async function resolve(link, ctx) {
  const id = ctx.regex(link.url, /akirabox\.(?:to|com)\/([A-Za-z0-9]{8,})/);
  const pageUrl = `${SITE}/${id}/file`;
  const page = ctx.http.get(pageUrl);
  if (page.status === 404) ctx.offline("removido");
  const name = (ctx.regex(page.text, /<title>([^<]+?)\s*·\s*AkiraBox/i) || "").trim() || undefined;

  // Espera que o site impõe antes do botão (normalmente 3 s).
  try {
    const lim = ctx.http.get(`${SITE}/api/limits`, { headers: { Referer: pageUrl } }).json();
    const wait = Number((lim.current && lim.current.downloadWaitingTime) || 0);
    if (wait > 0) ctx.wait(Math.min(wait, 120));
  } catch (_) {
    // sem limites informados
  }

  const ask = (captcha) => {
    const r = ctx.http.post(`${SITE}/api/files/${id}/download`, {
      json: captcha ? { captcha } : {},
      headers: { Referer: pageUrl, Origin: SITE, Accept: "application/json" },
    });
    if (r.status === 404) ctx.offline("removido");
    let j = {};
    try {
      j = r.json();
    } catch (_) {
      j = {};
    }
    return { r, j };
  };

  // O servidor de arquivos só aceita quem vem do site (Referer).
  const done = (url, headers) => ({
    url,
    name,
    maxConnections: 1,
    headers: Object.assign({ Referer: `${SITE}/` }, headers || {}),
  });
  let { r, j } = ask(null);
  if (j.captcha) {
    // A página gasta o token assim que ele chega: o navegador interno deixa o
    // site seguir e devolve o link final ({url, headers}); os serviços
    // externos devolvem só o token.
    const got = ctx.captcha.request({
      type: "turnstile",
      site_key: "0x4AAAAAAFCEoSHFCWK4n32K",
      page_url: pageUrl,
      link: "^https://akirabox\\.(?:com|to)/download/[^#]+$",
    });
    if (typeof got === "object") return done(got.url, got.headers);
    ({ r, j } = ask(got));
  }
  if (j.url) return done(j.url);
  if (j.captcha) throw new Error("o AkiraBox recusou o captcha resolvido; tente de novo");
  throw new Error("AkiraBox: " + (j.error || "HTTP " + r.status));
}
