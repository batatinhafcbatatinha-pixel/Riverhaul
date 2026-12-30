//! Arquivos compactados protegidos por senha (zip, 7z, rar).
//!
//! Só os cabeçalhos são lidos: nada é extraído nem decifrado. Serve para avisar
//! logo depois do download que o arquivo vai pedir senha para ser aberto.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZip,
    Rar,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "zip",
            Kind::SevenZip => "7z",
            Kind::Rar => "rar",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Pede senha.
    Encrypted(Kind),
    /// Abre sem senha.
    Open(Kind),
    /// Não é compactado, ou não dá para saber só por este arquivo (ex.: parte
    /// do meio de um 7z dividido).
    Unknown,
}

/// Se o arquivo é a primeira parte de um compactado (ou um compactado
/// inteiro). As outras partes não são examinadas, para avisar uma vez só.
pub fn is_first_volume(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if let Some(stem) = n.strip_suffix(".rar") {
        // nome.part1.rar / nome.part01.rar são a primeira; partN, N > 1, não.
        if let Some(pos) = stem.rfind(".part") {
            let digits = &stem[pos + 5..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return digits.trim_start_matches('0') == "1";
            }
        }
        return true;
    }
    if n.ends_with(".zip") || n.ends_with(".7z") {
        return true;
    }
    // nome.7z.001 / nome.zip.001
    n.ends_with(".7z.001") || n.ends_with(".zip.001")
}

/// Examina o arquivo. Erros de leitura viram `Unknown`: o aviso é opcional,
/// nunca deve atrapalhar o download.
pub fn protection(path: &Path) -> Protection {
    detect(path).unwrap_or(Protection::Unknown)
}

fn detect(path: &Path) -> io::Result<Protection> {
    let mut f = File::open(path)?;
    let mut sig = [0u8; 8];
    let n = read_up_to(&mut f, &mut sig)?;
    let sig = &sig[..n];
    if sig.starts_with(b"Rar!\x1a\x07\x01\x00") {
        rar5(&mut f)
    } else if sig.starts_with(b"Rar!\x1a\x07\x00") {
        rar4(&mut f)
    } else if sig.starts_with(b"7z\xbc\xaf\x27\x1c") {
        seven_zip(&mut f)
    } else if sig.starts_with(b"PK\x03\x04") || sig.starts_with(b"PK\x07\x08") {
        zip(&mut f)
    } else {
        Ok(Protection::Unknown)
    }
}

fn read_up_to(f: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn u16_le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_le(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

// ---------- zip ----------

/// Bit 0 das flags = entrada cifrada (ZipCrypto ou AES). Olha o diretório
/// central; se não houver (zip dividido, sem a última parte), olha as
/// entradas locais do começo.
fn zip(f: &mut File) -> io::Result<Protection> {
    if let Some(p) = zip_central(f)? {
        return Ok(p);
    }
    zip_local(f)
}

fn zip_central(f: &mut File) -> io::Result<Option<Protection>> {
    let len = f.seek(SeekFrom::End(0))?;
    let tail_len = len.min(22 + 65_535);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    let Some(eocd) = tail.windows(4).rposition(|w| w == b"PK\x05\x06") else {
        return Ok(None);
    };
    let (Some(entries), Some(cd_size), Some(cd_off)) = (
        u16_le(&tail, eocd + 10),
        u32_le(&tail, eocd + 12),
        u32_le(&tail, eocd + 16),
    ) else {
        return Ok(None);
    };
    // Zip64 ou valores fora do arquivo: deixa para as entradas locais.
    if cd_off == u32::MAX || u64::from(cd_off) + u64::from(cd_size) > len || cd_size > 64 << 20 {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(cd_off.into()))?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd)?;
    let mut at = 0;
    let mut any_file = false;
    for _ in 0..entries {
        if cd.get(at..at + 4) != Some(b"PK\x01\x02") {
            break;
        }
        let (Some(flags), Some(name_len), Some(extra_len), Some(comment_len)) = (
            u16_le(&cd, at + 8),
            u16_le(&cd, at + 28),
            u16_le(&cd, at + 30),
            u16_le(&cd, at + 32),
        ) else {
            break;
        };
        let name = cd.get(at + 46..at + 46 + name_len as usize).unwrap_or(&[]);
        if !name.ends_with(b"/") {
            any_file = true;
            if flags & 1 != 0 {
                return Ok(Some(Protection::Encrypted(Kind::Zip)));
            }
        }
        at += 46 + name_len as usize + extra_len as usize + comment_len as usize;
    }
    Ok(any_file.then_some(Protection::Open(Kind::Zip)))
}

fn zip_local(f: &mut File) -> io::Result<Protection> {
    f.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; 1 << 20];
    let n = read_up_to(f, &mut buf)?;
    let buf = &buf[..n];
    let mut at = if buf.starts_with(b"PK\x07\x08") { 4 } else { 0 };
    for _ in 0..64 {
        if buf.get(at..at + 4) != Some(b"PK\x03\x04") {
            break;
        }
        let (Some(flags), Some(csize), Some(name_len), Some(extra_len)) = (
            u16_le(buf, at + 6),
            u32_le(buf, at + 18),
            u16_le(buf, at + 26),
            u16_le(buf, at + 28),
        ) else {
            break;
        };
        let name = buf.get(at + 30..at + 30 + name_len as usize).unwrap_or(&[]);
        if !name.ends_with(b"/") {
            return Ok(if flags & 1 != 0 {
                Protection::Encrypted(Kind::Zip)
            } else {
                Protection::Open(Kind::Zip)
            });
        }
        // Tamanho só no descritor depois dos dados: não dá para pular.
        if flags & 8 != 0 {
            break;
        }
        at += 30 + name_len as usize + extra_len as usize + csize as usize;
    }
    Ok(Protection::Unknown)
}

// ---------- 7z ----------

/// Id do método AES-256 + SHA-256 do 7-Zip.
const AES_7Z: [u8; 4] = [0x06, 0xf1, 0x07, 0x01];

/// O cabeçalho do 7z fica no fim do arquivo. Se ele (ou o bloco que o
/// descreve, quando comprimido) usa o método AES, o arquivo tem senha. Com
/// `-mhe`, os próprios nomes ficam cifrados, e o AES aparece do mesmo jeito.
fn seven_zip(f: &mut File) -> io::Result<Protection> {
    let mut start = [0u8; 32];
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut start)?;
    let (Some(next_off), Some(next_size)) = (u64_le(&start, 12), u64_le(&start, 20)) else {
        return Ok(Protection::Unknown);
    };
    let len = f.seek(SeekFrom::End(0))?;
    let header_at = 32u64.saturating_add(next_off);
    if next_size == 0 || next_size > 64 << 20 || header_at.saturating_add(next_size) > len {
        // Parte de um 7z dividido: o cabeçalho está na última parte.
        return Ok(Protection::Unknown);
    }
    f.seek(SeekFrom::Start(header_at))?;
    let mut header = vec![0u8; next_size as usize];
    f.read_exact(&mut header)?;
    if has_aes(&header) {
        return Ok(Protection::Encrypted(Kind::SevenZip));
    }
    // Cabeçalho comprimido (o normal do 7-Zip): os métodos dos arquivos estão
    // dentro dele. Descomprime e procura o AES de novo.
    if header.first() == Some(&0x17) {
        return Ok(match encoded_header(f, &header[1..]) {
            Some(h) if has_aes(&h) => Protection::Encrypted(Kind::SevenZip),
            Some(_) => Protection::Open(Kind::SevenZip),
            None => Protection::Unknown,
        });
    }
    Ok(Protection::Open(Kind::SevenZip))
}

fn has_aes(b: &[u8]) -> bool {
    b.windows(4).any(|w| w == AES_7Z)
}

/// Número do 7z: os bits 1 à esquerda do primeiro byte dizem quantos bytes
/// seguem.
fn number(b: &[u8], at: &mut usize) -> Option<u64> {
    let first = *b.get(*at)?;
    *at += 1;
    let mut mask = 0x80u8;
    let mut value = 0u64;
    for i in 0..8 {
        if first & mask == 0 {
            let high = u64::from(first & mask.wrapping_sub(1));
            return Some(value | (high << (8 * i)));
        }
        value |= u64::from(*b.get(*at)?) << (8 * i);
        *at += 1;
        mask >>= 1;
    }
    Some(value)
}

/// Lê o StreamsInfo do cabeçalho codificado (uma pasta, um método LZMA) e
/// devolve o cabeçalho descomprimido.
fn encoded_header(f: &mut File, b: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    let mut pack_pos = None;
    let mut pack_size = None;
    let mut props: Option<Vec<u8>> = None;
    let mut method: Option<Vec<u8>> = None;
    let mut unpack_size = None;
    loop {
        match *b.get(at)? {
            0x00 => break,
            // PackInfo
            0x06 => {
                at += 1;
                pack_pos = Some(number(b, &mut at)?);
                let streams = number(b, &mut at)?;
                loop {
                    match *b.get(at)? {
                        0x00 => {
                            at += 1;
                            break;
                        }
                        0x09 => {
                            at += 1;
                            pack_size = Some(number(b, &mut at)?);
                            for _ in 1..streams {
                                number(b, &mut at)?;
                            }
                        }
                        _ => return None,
                    }
                }
            }
            // UnpackInfo
            0x07 => {
                at += 1;
                if *b.get(at)? != 0x0b {
                    return None;
                }
                at += 1;
                let folders = number(b, &mut at)?;
                if folders != 1 || *b.get(at)? != 0 {
                    return None;
                }
                at += 1;
                let coders = number(b, &mut at)?;
                if coders != 1 {
                    return None;
                }
                let flag = *b.get(at)?;
                at += 1;
                let id_len = (flag & 0x0f) as usize;
                method = Some(b.get(at..at + id_len)?.to_vec());
                at += id_len;
                if flag & 0x10 != 0 {
                    number(b, &mut at)?;
                    number(b, &mut at)?;
                }
                if flag & 0x20 != 0 {
                    let n = number(b, &mut at)? as usize;
                    props = Some(b.get(at..at + n)?.to_vec());
                    at += n;
                }
                if *b.get(at)? != 0x0c {
                    return None;
                }
                at += 1;
                unpack_size = Some(number(b, &mut at)?);
                loop {
                    match *b.get(at)? {
                        0x00 => {
                            at += 1;
                            break;
                        }
                        // CRC: todos definidos (1) + 4 bytes.
                        0x0a => {
                            at += 1;
                            if *b.get(at)? != 1 {
                                return None;
                            }
                            at += 5;
                        }
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    // Só LZMA (03 01 01), que é o que o 7-Zip usa no cabeçalho.
    if method.as_deref() != Some(&[0x03, 0x01, 0x01]) {
        return None;
    }
    let (props, pos, size, unpack) = (props?, pack_pos?, pack_size?, unpack_size?);
    if props.len() != 5 || size > 64 << 20 || unpack > 256 << 20 {
        return None;
    }
    f.seek(SeekFrom::Start(32 + pos)).ok()?;
    let mut packed = props;
    packed.reserve(size as usize);
    f.take(size).read_to_end(&mut packed).ok()?;
    let mut out = Vec::with_capacity(unpack as usize);
    let opts = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(unpack)),
        memlimit: Some(256 << 20),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut packed.as_slice(), &mut out, &opts).ok()?;
    Some(out)
}

// ---------- rar 5 ----------

/// Inteiro de tamanho variável do RAR 5 (7 bits por byte).
fn vint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at)?;
        *at += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn rar5(f: &mut File) -> io::Result<Protection> {
    f.seek(SeekFrom::Start(8))?;
    for _ in 0..64 {
        // CRC32 (4) + tamanho do cabeçalho (vint, até 3 bytes).
        let mut head = [0u8; 7];
        let n = read_up_to(f, &mut head)?;
        let mut at = 4;
        let Some(size) = vint(&head[..n], &mut at) else {
            break;
        };
        if size == 0 || size > 2 << 20 {
            break;
        }
        let block_start = f.stream_position()? - (n - at) as u64;
        f.seek(SeekFrom::Start(block_start))?;
        let mut h = vec![0u8; size as usize];
        f.read_exact(&mut h)?;
        let mut p = 0;
        let (Some(kind), Some(flags)) = (vint(&h, &mut p), vint(&h, &mut p)) else {
            break;
        };
        let extra = if flags & 1 != 0 {
            vint(&h, &mut p)
        } else {
            Some(0)
        };
        let data = if flags & 2 != 0 {
            vint(&h, &mut p)
        } else {
            Some(0)
        };
        let (Some(extra), Some(data)) = (extra, data) else {
            break;
        };
        match kind {
            // Cabeçalho de cifragem do arquivo: tudo cifrado, até os nomes.
            4 => return Ok(Protection::Encrypted(Kind::Rar)),
            // Arquivo: registro extra do tipo 1 = cifrado.
            2 => {
                let extra_from = (size - extra) as usize;
                let mut e = extra_from;
                while e < h.len() {
                    let rec_start = e;
                    let (Some(rec_size), Some(rec_type)) = (vint(&h, &mut e), vint(&h, &mut e))
                    else {
                        break;
                    };
                    if rec_type == 1 {
                        return Ok(Protection::Encrypted(Kind::Rar));
                    }
                    let size_len = {
                        let mut q = rec_start;
                        vint(&h, &mut q);
                        q - rec_start
                    };
                    e = rec_start + size_len + rec_size as usize;
                }
                return Ok(Protection::Open(Kind::Rar));
            }
            // Fim do arquivo.
            5 => break,
            _ => {}
        }
        f.seek(SeekFrom::Current(data as i64))?;
    }
    Ok(Protection::Unknown)
}

// ---------- rar 4 ----------

fn rar4(f: &mut File) -> io::Result<Protection> {
    let mut at = 7u64;
    let len = f.seek(SeekFrom::End(0))?;
    for _ in 0..64 {
        if at + 7 > len {
            break;
        }
        f.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 11];
        let n = read_up_to(f, &mut h)?;
        let h = &h[..n];
        let (Some(&kind), Some(flags), Some(size)) = (h.get(2), u16_le(h, 3), u16_le(h, 5)) else {
            break;
        };
        if size < 7 {
            break;
        }
        match kind {
            // Cabeçalho principal: MHD_PASSWORD = nomes cifrados.
            0x73 if flags & 0x0080 != 0 => return Ok(Protection::Encrypted(Kind::Rar)),
            // Arquivo: LHD_PASSWORD.
            0x74 => {
                return Ok(if flags & 0x0004 != 0 {
                    Protection::Encrypted(Kind::Rar)
                } else {
                    Protection::Open(Kind::Rar)
                });
            }
            0x7b => break,
            _ => {}
        }
        let add = if flags & 0x8000 != 0 {
            u32_le(h, 7).unwrap_or(0)
        } else {
            0
        };
        at += u64::from(size) + u64::from(add);
    }
    Ok(Protection::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a");
        std::fs::write(&p, bytes).unwrap();
        (d, p)
    }

    /// Zip mínimo com uma entrada `a.txt` (conteúdo "oi", guardado sem compressão).
    fn zip_bytes(encrypted: bool, with_cd: bool) -> Vec<u8> {
        let flags: u16 = if encrypted { 1 } else { 0 };
        let name = b"a.txt";
        let data = b"oi";
        let mut z = Vec::new();
        z.extend(b"PK\x03\x04");
        z.extend(20u16.to_le_bytes());
        z.extend(flags.to_le_bytes());
        z.extend(0u16.to_le_bytes()); // método
        z.extend([0u8; 8]); // hora, data, crc
        z.extend((data.len() as u32).to_le_bytes());
        z.extend((data.len() as u32).to_le_bytes());
        z.extend((name.len() as u16).to_le_bytes());
        z.extend(0u16.to_le_bytes());
        z.extend(name);
        z.extend(data);
        if !with_cd {
            return z;
        }
        let cd_off = z.len() as u32;
        let mut cd = Vec::new();
        cd.extend(b"PK\x01\x02");
        cd.extend(20u16.to_le_bytes());
        cd.extend(20u16.to_le_bytes());
        cd.extend(flags.to_le_bytes());
        cd.extend(0u16.to_le_bytes());
        cd.extend([0u8; 8]);
        cd.extend((data.len() as u32).to_le_bytes());
        cd.extend((data.len() as u32).to_le_bytes());
        cd.extend((name.len() as u16).to_le_bytes());
        cd.extend([0u8; 12]); // extra, comentário, disco, atributos internos/externos
        cd.extend(0u32.to_le_bytes()); // offset local
        cd.extend(name);
        z.extend(&cd);
        z.extend(b"PK\x05\x06");
        z.extend([0u8; 4]);
        z.extend(1u16.to_le_bytes());
        z.extend(1u16.to_le_bytes());
        z.extend((cd.len() as u32).to_le_bytes());
        z.extend(cd_off.to_le_bytes());
        z.extend(0u16.to_le_bytes());
        z
    }

    #[test]
    fn zip_central_and_local() {
        for (enc, cd) in [(true, true), (false, true), (true, false), (false, false)] {
            let (_d, p) = write(&zip_bytes(enc, cd));
            let want = if enc {
                Protection::Encrypted(Kind::Zip)
            } else {
                Protection::Open(Kind::Zip)
            };
            assert_eq!(protection(&p), want, "enc={enc} cd={cd}");
        }
    }

    fn seven_zip_bytes(header: &[u8]) -> Vec<u8> {
        let mut z = Vec::new();
        z.extend(b"7z\xbc\xaf\x27\x1c\x00\x04");
        z.extend([0u8; 4]); // crc do start header
        z.extend(0u64.to_le_bytes()); // próximo cabeçalho logo depois
        z.extend((header.len() as u64).to_le_bytes());
        z.extend([0u8; 4]);
        z.extend(header);
        z
    }

    #[test]
    fn seven_zip_aes() {
        // Cabeçalho comprimido cujo bloco usa AES (como em `7z a -p -mhe`).
        let enc = [0x17, 0x06, 0x00, 0x01, 0x24, 0x06, 0xf1, 0x07, 0x01, 0x0a];
        let (_d, p) = write(&seven_zip_bytes(&enc));
        assert_eq!(protection(&p), Protection::Encrypted(Kind::SevenZip));
        let plain = [
            0x01, 0x04, 0x06, 0x00, 0x01, 0x09, 0x0a, 0x07, 0x0b, 0x01, 0x00,
        ];
        let (_d, p) = write(&seven_zip_bytes(&plain));
        assert_eq!(protection(&p), Protection::Open(Kind::SevenZip));
        // Primeira parte de um 7z dividido: o cabeçalho não está aqui.
        let mut part = seven_zip_bytes(&plain);
        part[20..28].copy_from_slice(&1_000_000u64.to_le_bytes());
        let (_d, p) = write(&part);
        assert_eq!(protection(&p), Protection::Unknown);
    }

    fn rar5_block(kind: u8, flags: u8, rest: &[u8]) -> Vec<u8> {
        let mut body = vec![kind, flags];
        body.extend(rest);
        let mut b = vec![0u8; 4]; // crc (não conferido)
        b.push(body.len() as u8);
        b.extend(body);
        b
    }

    #[test]
    fn rar5_file_and_archive_encryption() {
        let main = rar5_block(1, 0, &[0]);
        // Arquivo com área extra de 3 bytes: registro tamanho 2, tipo 1 (cifragem), 1 byte de dado.
        let file_enc = rar5_block(2, 1, &[3, 0, 0, 0, 0, 0, 1, b'a', 2, 1, 0]);
        let file_open = rar5_block(2, 0, &[0, 0, 0, 0, 0, 1, b'a']);
        let sig = b"Rar!\x1a\x07\x01\x00";
        let (_d, p) = write(&[&sig[..], &main, &file_enc].concat());
        assert_eq!(protection(&p), Protection::Encrypted(Kind::Rar));
        let (_d, p) = write(&[&sig[..], &main, &file_open].concat());
        assert_eq!(protection(&p), Protection::Open(Kind::Rar));
        let crypt = rar5_block(4, 0, &[0, 0]);
        let (_d, p) = write(&[&sig[..], &crypt].concat());
        assert_eq!(protection(&p), Protection::Encrypted(Kind::Rar));
    }

    fn rar4_block(kind: u8, flags: u16, extra: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8, 0, kind];
        b.extend(flags.to_le_bytes());
        b.extend((7 + extra.len() as u16).to_le_bytes());
        b.extend(extra);
        b
    }

    #[test]
    fn rar4_flags() {
        let sig = b"Rar!\x1a\x07\x00";
        let main = rar4_block(0x73, 0, &[0; 6]);
        let file = |flags: u16| rar4_block(0x74, 0x8000 | flags, &[0; 25]);
        let (_d, p) = write(&[&sig[..], &main, &file(0x0004)].concat());
        assert_eq!(protection(&p), Protection::Encrypted(Kind::Rar));
        let (_d, p) = write(&[&sig[..], &main, &file(0)].concat());
        assert_eq!(protection(&p), Protection::Open(Kind::Rar));
        let main_enc = rar4_block(0x73, 0x0080, &[0; 6]);
        let (_d, p) = write(&[&sig[..], &main_enc].concat());
        assert_eq!(protection(&p), Protection::Encrypted(Kind::Rar));
    }

    #[test]
    fn not_archives_and_volumes() {
        let (_d, p) = write(b"texto qualquer");
        assert_eq!(protection(&p), Protection::Unknown);
        assert!(is_first_volume("Jogo.part1.rar"));
        assert!(is_first_volume("Jogo.part01.rar"));
        assert!(!is_first_volume("Jogo.part2.rar"));
        assert!(!is_first_volume("Jogo.part10.rar"));
        assert!(is_first_volume("jogo.rar"));
        assert!(is_first_volume("a.ZIP"));
        assert!(is_first_volume("a.7z.001"));
        assert!(!is_first_volume("a.7z.002"));
        assert!(!is_first_volume("a.r00"));
        assert!(!is_first_volume("filme.mkv"));
    }

    /// Compactados de verdade: `RIVERHAUL_ARCHIVES=<pasta>`, com nomes começando
    /// por `enc` (com senha) ou `open` (sem). Partes que não são a primeira
    /// são ignoradas.
    #[test]
    #[ignore]
    fn real_archives() {
        let dir = std::env::var("RIVERHAUL_ARCHIVES").expect("RIVERHAUL_ARCHIVES");
        let mut checked = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if !is_first_volume(&name) {
                continue;
            }
            let got = protection(&p);
            println!("{name}: {got:?}");
            if name.ends_with(".7z.001") {
                // O cabeçalho de um 7z dividido está na última parte.
                assert_eq!(got, Protection::Unknown, "{name}");
            } else if name.starts_with("enc") {
                assert!(matches!(got, Protection::Encrypted(_)), "{name}: {got:?}");
            } else {
                assert!(matches!(got, Protection::Open(_)), "{name}: {got:?}");
            }
            checked += 1;
        }
        assert!(checked > 0);
    }
}
