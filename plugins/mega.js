// MEGA (mega.nz / mega.co.nz / mega.io): arquivos, pastas e arquivos dentro
// de pastas, nos formatos novo (/file/ID#chave) e antigo (#!ID!chave).
//
// O MEGA guarda tudo cifrado: a chave vem depois do "#" no link e nunca vai
// ao servidor. O plugin pede à API o endereço do arquivo cifrado, decifra o
// nome (AES-CBC) e devolve a chave AES-128-CTR; o Riverhaul baixa o arquivo
// cifrado (com várias conexões e retomada), decifra no fim e confere o MAC do
// MEGA, que garante que o arquivo está íntegro.

const HOST = "^https?://(?:www\\.)?mega\\.(?:co\\.nz|nz|io)";

export const manifest = {
  id: "mega",
  name: "MEGA",
  version: "1.0.0",
  author: "Riverhaul",
  domains: ["mega.nz", "mega.co.nz", "mega.io"],
  patterns: [
    `${HOST}/#F![A-Za-z0-9_-]{8}![A-Za-z0-9_-]{22}[?][A-Za-z0-9_-]{8}$`,
    `${HOST}/file/[A-Za-z0-9_-]{8}#[A-Za-z0-9_-]{43}`,
    `${HOST}/#![A-Za-z0-9_-]{8}![A-Za-z0-9_-]{43}`,
    `${HOST}/folder/[A-Za-z0-9_-]{8}#[A-Za-z0-9_-]{22}/file/[A-Za-z0-9_-]{8}`,
  ],
  listPatterns: [
    `${HOST}/folder/[A-Za-z0-9_-]{8}#[A-Za-z0-9_-]{22}(/folder/[A-Za-z0-9_-]{8})?/?$`,
    `${HOST}/#F![A-Za-z0-9_-]{8}![A-Za-z0-9_-]{22}(![A-Za-z0-9_-]{8})?$`,
  ],
  maxConnections: { free: 4 },
};

const API = "https://g.api.mega.co.nz/cs";
const SITE = "https://mega.nz";

const ERRORS = {
  "-2": "link inválido",
  "-6": "muitas tentativas; tente mais tarde",
  "-8": "link expirado",
  "-9": "removido",
  "-11": "acesso negado",
  "-16": "o MEGA bloqueou este arquivo ou a conta do dono",
  "-17": "limite de transferência do MEGA atingido",
  "-18": "o MEGA está temporariamente indisponível",
};

// ---------- bytes ----------

function b64url(s) {
  let t = s.replace(/-/g, "+").replace(/_/g, "/").replace(/,/g, "");
  while (t.length % 4) t += "=";
  return atob(t);
}

function hex(bin) {
  let out = "";
  for (let i = 0; i < bin.length; i++) out += bin.charCodeAt(i).toString(16).padStart(2, "0");
  return out;
}

function xorBin(a, b) {
  let out = "";
  for (let i = 0; i < a.length; i++) out += String.fromCharCode(a.charCodeAt(i) ^ b.charCodeAt(i));
  return out;
}

// Chave de arquivo (32 bytes) → chave AES, iv do CTR e MAC do MEGA.
function fileKey(k32) {
  return {
    aes: xorBin(k32.slice(0, 16), k32.slice(16, 32)),
    iv: k32.slice(16, 24) + "\0\0\0\0\0\0\0\0",
    mac: k32.slice(24, 32),
  };
}

// Atributos: "MEGA{json}" cifrado com AES-CBC (iv zero), completado com \0.
function attrs(ctx, at, aesKey) {
  let data = b64url(at);
  while (data.length % 16) data += "\0";
  const plain = ctx.crypto.aesDecrypt("cbc", aesKey, data);
  if (!plain.startsWith("MEGA{")) return null;
  const json = plain.slice(4).replace(/\0+$/, "");
  try {
    // Os bytes são UTF-8: converte antes de ler o JSON.
    return JSON.parse(decodeURIComponent(escape(json)));
  } catch (_) {
    try {
      return JSON.parse(json);
    } catch (_e) {
      return null;
    }
  }
}

// ---------- API ----------

function call(ctx, body, folder) {
  for (let attempt = 0; attempt < 6; attempt++) {
    const seq = Math.floor(Math.random() * 0xffffffff);
    const url = `${API}?id=${seq}` + (folder ? `&n=${folder}` : "");
    const r = ctx.http.post(url, { body: JSON.stringify([body]), headers: { "Content-Type": "application/json" } });
    if (r.status === 500 || r.status === 503) {
      ctx.wait(2 + attempt * 2);
      continue;
    }
    if (!r.ok) throw new Error("a API do MEGA respondeu HTTP " + r.status);
    let j = r.json();
    if (typeof j === "number") j = [j];
    const res = j[0]?.e < 0 ? j[0].e : j[0];
    if (res === -3) {
      // EAGAIN: o servidor pede para repetir.
      ctx.wait(2 + attempt * 2);
      continue;
    }
    if (typeof res === "number" && res < 0) {
      const msg = ERRORS[String(res)] || "erro " + res;
      if (res === -9 || res === -8 || res === -2) ctx.offline(msg);
      if (res === -17) ctx.retryLater(30 * 60, msg);
      if (res === -6 || res === -18) ctx.retryLater(5 * 60, msg);
      throw new Error("MEGA: " + msg);
    }
    return res;
  }
  ctx.retryLater(60, "o MEGA está ocupado");
}

function parseLink(url) {
  let m = url.match(/\/folder\/([A-Za-z0-9_-]{8})#([A-Za-z0-9_-]{22})(?:\/(file|folder)\/([A-Za-z0-9_-]{8}))?/);
  if (m) return { folder: m[1], key: m[2], kind: m[3] || null, node: m[4] || null };
  m = url.match(/#F!([A-Za-z0-9_-]{8})!([A-Za-z0-9_-]{22})(?:([!?])([A-Za-z0-9_-]{8}))?/);
  if (m) return { folder: m[1], key: m[2], kind: m[3] === "?" ? "file" : m[3] ? "folder" : null, node: m[4] || null };
  m = url.match(/\/file\/([A-Za-z0-9_-]{8})#([A-Za-z0-9_-]{43})/) || url.match(/#!([A-Za-z0-9_-]{8})!([A-Za-z0-9_-]{43})/);
  return { file: m[1], key: m[2] };
}

// Lista a pasta e decifra as chaves dos nós.
function listFolder(ctx, folder, folderKeyB64) {
  const fkey = b64url(folderKeyB64);
  const res = call(ctx, { a: "f", c: 1, r: 1, ca: 1 }, folder);
  const nodes = [];
  // A chave de cada nó vem como "dono:chave/dono:chave…"; a que a chave do
  // link abre é a da raiz do compartilhamento (nó cujo pai não veio na lista).
  const handles = new Set((res.f || []).map((n) => n.h));
  const roots = new Set((res.f || []).filter((n) => !handles.has(n.p)).map((n) => n.h));
  const pick = (k) => {
    const entries = String(k || "").split("/").map((e) => e.split(":"));
    const hit = entries.find(([owner]) => roots.has(owner)) || entries.find(([owner]) => handles.has(owner)) || entries[0];
    return hit && hit[1];
  };
  for (const n of res.f || []) {
    if (n.t !== 0 && n.t !== 1) continue;
    const enc = pick(n.k);
    if (!enc) continue;
    let k = b64url(enc);
    if (k.length !== (n.t === 0 ? 32 : 16) || !n.a) continue;
    k = ctx.crypto.aesDecrypt("ecb", fkey, k);
    const aesKey = n.t === 0 ? fileKey(k).aes : k.slice(0, 16);
    const a = attrs(ctx, n.a, aesKey);
    if (!a) continue;
    nodes.push({ h: n.h, p: n.p, t: n.t, s: n.s, key: k, name: a.n || n.h });
  }
  return nodes;
}

// ---------- resolve / expand ----------

export async function resolve(link, ctx) {
  const l = parseLink(link.url);
  let k32;
  let res;
  if (l.file) {
    k32 = b64url(l.key);
    if (k32.length !== 32) ctx.offline("a chave do link está incompleta");
    res = call(ctx, { a: "g", g: 1, ssl: 1, p: l.file });
  } else {
    // Arquivo dentro de pasta: a chave vem da lista da pasta.
    const node = listFolder(ctx, l.folder, l.key).find((n) => n.h === l.node && n.t === 0);
    if (!node) ctx.offline("o arquivo não está mais na pasta");
    k32 = node.key;
    res = call(ctx, { a: "g", g: 1, ssl: 1, n: l.node }, l.folder);
  }
  if (!res.g) {
    if (res.e) throw new Error("MEGA: " + (ERRORS[String(res.e)] || "erro " + res.e));
    throw new Error("o MEGA não liberou o link");
  }
  const fk = fileKey(k32);
  const a = attrs(ctx, res.at, fk.aes);
  if (!a) throw new Error("a chave do link do MEGA está errada (não decifra o nome)");
  return {
    url: Array.isArray(res.g) ? res.g[0] : res.g,
    name: a.n || undefined,
    maxConnections: 4,
    decrypt: { algo: "aes-128-ctr", key: hex(fk.aes), iv: hex(fk.iv), megaMac: hex(fk.mac) },
  };
}

export async function expand(link, ctx) {
  const l = parseLink(link.url);
  const nodes = listFolder(ctx, l.folder, l.key);
  if (!nodes.length) ctx.offline("pasta vazia ou chave errada");
  const byHandle = new Map(nodes.map((n) => [n.h, n]));
  // Raiz: a subpasta pedida no link, ou o nó sem pai dentro da lista.
  const root = l.kind === "folder" && l.node ? byHandle.get(l.node) : nodes.find((n) => n.t === 1 && !byHandle.has(n.p));
  if (!root || root.t !== 1) ctx.offline("subpasta não encontrada");
  // Caminho de cada arquivo a partir da raiz (subpastas viram "a/b").
  const pathOf = (n) => {
    const parts = [];
    let p = byHandle.get(n.p);
    while (p && p.h !== root.h) {
      if (parts.length >= nodes.length || p.t !== 1) return null;
      parts.unshift(p.name);
      p = byHandle.get(p.p);
    }
    return p ? parts : null;
  };
  const items = [];
  for (const n of nodes) {
    if (n.t !== 0) continue;
    const parts = pathOf(n);
    if (!parts) continue;
    items.push({
      url: `${SITE}/folder/${l.folder}#${l.key}/file/${n.h}`,
      name: n.name,
      size: n.s,
      package: parts.length ? `${root.name}/${parts.join("/")}` : undefined,
    });
  }
  if (!items.length) ctx.offline("pasta vazia");
  return { package: root.name, items };
}
