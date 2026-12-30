// Datanodes (XFileSharing). O download gratuito é um POST "download2" que
// devolve o link (no Location ou em JSON).
// Se o site pedir o Turnstile ("robot check"), o Riverhaul resolve (navegador
// interno fora da tela, serviço do usuário ou janela manual) e repete o
// pedido com o token; se o navegador interno pegar o download, usa o link.

export const manifest = {
  id: "datanodes",
  name: "DataNodes",
  version: "1.2.0",
  author: "Riverhaul",
  domains: ["datanodes.to"],
  patterns: ["https?://(www\\.)?datanodes\\.to/[A-Za-z0-9]{8,20}(/[^?#]*)?"],
  maxConnections: { free: 1 },
};

const SITE = "https://datanodes.to";

// O desafio com a sitekey da página: os serviços externos (2Captcha etc.)
// precisam dela; o navegador interno só usa a página.
function turnstile(ctx, pageUrl) {
  const challenge = { type: "turnstile", page_url: pageUrl };
  try {
    const html = ctx.http.get(pageUrl, { headers: { Referer: SITE + "/" } }).text;
    const key =
      ctx.regex(html, /data-sitekey=["'](0x[A-Za-z0-9_-]+)["']/) ||
      ctx.regex(html, /sitekey["']?\s*:\s*["'](0x[A-Za-z0-9_-]+)["']/);
    if (key) challenge.site_key = key;
  } catch (_) {
    // sem página: segue só com o endereço
  }
  return challenge;
}

export async function resolve(link, ctx) {
  const code = ctx.regex(link.url, /datanodes\.to\/([A-Za-z0-9]{8,20})/);
  const fromUrl = ctx.regex(link.url, /datanodes\.to\/[A-Za-z0-9]+\/([^?#]+)/);
  let name;
  try {
    name = fromUrl ? decodeURIComponent(fromUrl) : undefined;
  } catch (_) {
    name = fromUrl || undefined;
  }
  const post = (token) => {
    const form = {
      op: "download2",
      id: code,
      rand: "",
      referer: `${SITE}/download`,
      method_free: "Free Download >>",
      method_premium: "",
      adblock_detected: "0",
    };
    if (token) form["cf-turnstile-response"] = token;
    return ctx.http.post(`${SITE}/download`, {
      form,
      headers: { Referer: link.url, "X-Dn-Dl": "1", Accept: "application/json, */*" },
      followRedirects: false,
    });
  };
  let r = post(null);
  for (let attempt = 0; attempt < 2; attempt++) {
    const loc = r.header("location");
    if (loc && /^https?:\/\//.test(loc)) return { url: loc, name, maxConnections: 1 };
    let j = {};
    try {
      j = r.json();
    } catch (_) {
      throw new Error("o DataNodes respondeu HTTP " + r.status);
    }
    if (j.url) return { url: j.url, name, maxConnections: 1 };
    const err = String(j.error || j.msg || "");
    if (/no longer available|not found|deleted|removed|expired/i.test(err)) ctx.offline("removido");
    if (/maintenance/i.test(err)) ctx.retryLater(15 * 60, "servidor do DataNodes em manutenção");
    if (!/robot|captcha|turnstile/i.test(err) || attempt > 0) {
      throw new Error("DataNodes: " + (err || "HTTP " + r.status));
    }
    const token = ctx.captcha.request(turnstile(ctx, link.url));
    if (/^https?:\/\//.test(token)) return { url: token, name, maxConnections: 1 };
    r = post(token);
  }
}
