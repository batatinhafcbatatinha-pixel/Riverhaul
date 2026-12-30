// ViKiNG FiLE (vikingfile.com / vik1ngfile.site / vik1ngf1le.online): /f/<hash>.
// O Turnstile é resolvido pelo Riverhaul (navegador interno fora da tela,
// serviço do usuário ou, por último, a janela manual).

export const manifest = {
  id: "vikingfile",
  name: "ViKiNG FiLE",
  version: "1.2.0",
  author: "Riverhaul",
  domains: ["vikingfile.com", "vik1ngfile.site", "vik1ngf1le.online"],
  patterns: ["https?://(www\\.)?(vikingfile\\.com|vik1ngfile\\.site|vik1ngf1le\\.online)/f/[A-Za-z0-9_-]+"],
  maxConnections: { free: 1 },
};

const SITE = "https://vikingfile.com";

export async function resolve(link, ctx) {
  const hash = ctx.regex(link.url, /\/f\/([A-Za-z0-9_-]+)/);
  const r = ctx.http.post(`${SITE}/api/check-file`, {
    form: { hash },
    headers: { Accept: "application/json", Referer: `${SITE}/f/${hash}` },
  });
  let info = null;
  try {
    const j = r.json();
    info = Array.isArray(j) ? j[0] : j;
  } catch (_) {
    info = null;
  }
  if (info && info.exist === false) ctx.offline("expirado ou removido");
  const name = (info && info.name) || undefined;

  const page = ctx.http.get(`${SITE}/f/${hash}`);
  if (page.status === 404) ctx.offline("removido");
  const pageUrl = page.url || `${SITE}/f/${hash}`;
  const direct = ctx.html.attr(page.text, "#download-link", "href") ||
    ctx.regex(page.text, /href="(https?:\/\/[^"]*vik(?:i|1)ngfile\.[a-z]+\/d\/[^"]+)"/);
  if (direct && /^https?:/.test(direct)) {
    return { url: direct, name, headers: { Referer: pageUrl }, maxConnections: 1 };
  }

  const sitekey = ctx.regex(page.text, /sitekey:\s*['"]([^'"]+)['"]/) ||
    ctx.html.attr(page.text, "[data-sitekey]", "data-sitekey");
  if (sitekey) {
    // A página gasta o token sozinha (callback do widget): o navegador
    // interno devolve o link que ela gera; os serviços externos, o token.
    const got = ctx.captcha.request({
      type: "turnstile",
      site_key: sitekey,
      page_url: pageUrl,
      link: "^https://[^/]*vik(?:i|1)ngf(?:i|1)le\\.[a-z]+/d/",
    });
    if (typeof got === "object") {
      return {
        url: got.url,
        name,
        headers: Object.assign({ Referer: pageUrl }, got.headers),
        maxConnections: 1,
      };
    }
    const token = got;
    const solved = ctx.http.post(pageUrl, {
      form: { "cf-turnstile-response": token },
      headers: { Accept: "application/json", Referer: pageUrl },
    });
    let j = null;
    try {
      j = solved.json();
    } catch (_) {
      j = null;
    }
    if (j && typeof j.link === "string" && /^https?:/.test(j.link)) {
      return { url: j.link, name, headers: { Referer: pageUrl }, maxConnections: 1 };
    }
    if (j && j.error) throw new Error("VikingFile: " + j.error);
    throw new Error("VikingFile: HTTP " + solved.status);
  }
  ctx.captcha.request();
}
