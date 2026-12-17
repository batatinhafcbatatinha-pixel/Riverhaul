//! Decifragem de arquivos que chegam criptografados (MEGA: AES-128-CTR),
//! conferindo o MAC do MEGA no caminho.
//!
//! O arquivo cifrado (`.vzpart`) é decifrado para um temporário ao lado e só
//! então substitui o original: um programa fechado no meio não deixa um
//! arquivo meio decifrado com cara de completo.

use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use aes::Aes128;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use vz_core::model::Cipher;

#[derive(Debug, thiserror::Error)]
pub enum DecryptError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("o arquivo não confere com o MAC do MEGA (chave errada ou download corrompido)")]
    BadMac,
}

const KIB: u64 = 1024;

/// Limites dos blocos de MAC do MEGA: 128 K, 256 K, … 1 M, depois 1 M cada.
fn chunk_len(index: u64) -> u64 {
    if index < 8 {
        (index + 1) * 128 * KIB
    } else {
        1024 * KIB
    }
}

fn enc(aes: &Aes128, block: &mut [u8; 16]) {
    let b = GenericArray::from_mut_slice(block);
    aes.encrypt_block(b);
}

fn xor16(a: &mut [u8; 16], b: &[u8]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x ^= y;
    }
}

struct Mac<'a> {
    aes: &'a Aes128,
    nonce: [u8; 8],
    file: [u8; 16],
    chunk: [u8; 16],
    chunk_index: u64,
    chunk_left: u64,
    pending: Vec<u8>,
}

impl<'a> Mac<'a> {
    fn new(aes: &'a Aes128, iv: &[u8; 16]) -> Self {
        let mut nonce = [0u8; 8];
        nonce.copy_from_slice(&iv[..8]);
        Self {
            aes,
            nonce,
            file: [0; 16],
            chunk: Self::start(&nonce),
            chunk_index: 0,
            chunk_left: chunk_len(0),
            pending: Vec::with_capacity(16),
        }
    }

    fn start(nonce: &[u8; 8]) -> [u8; 16] {
        let mut c = [0u8; 16];
        c[..8].copy_from_slice(nonce);
        c[8..].copy_from_slice(nonce);
        c
    }

    fn block(&mut self, b: &[u8]) {
        xor16(&mut self.chunk, b);
        enc(self.aes, &mut self.chunk);
    }

    fn close_chunk(&mut self) {
        if !self.pending.is_empty() {
            let mut b = [0u8; 16];
            b[..self.pending.len()].copy_from_slice(&self.pending);
            self.pending.clear();
            self.block(&b);
        }
        let chunk = self.chunk;
        xor16(&mut self.file, &chunk);
        enc(self.aes, &mut self.file);
        self.chunk_index += 1;
        self.chunk_left = chunk_len(self.chunk_index);
        self.chunk = Self::start(&self.nonce);
    }

    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let take = (self.chunk_left as usize).min(data.len());
            let (part, rest) = data.split_at(take);
            let mut p = part;
            if !self.pending.is_empty() {
                let need = 16 - self.pending.len();
                let n = need.min(p.len());
                self.pending.extend_from_slice(&p[..n]);
                p = &p[n..];
                if self.pending.len() == 16 {
                    let b = std::mem::take(&mut self.pending);
                    self.block(&b);
                    self.pending = b;
                    self.pending.clear();
                }
            }
            let full = p.len() / 16 * 16;
            for b in p.as_chunks::<16>().0 {
                self.block(b);
            }
            self.pending.extend_from_slice(&p[full..]);
            self.chunk_left -= take as u64;
            if self.chunk_left == 0 {
                self.close_chunk();
            }
            data = rest;
        }
    }

    fn finish(mut self) -> [u8; 8] {
        // Bloco de MAC parcial no fim (o arquivo raramente fecha um bloco certo).
        if self.chunk_left != chunk_len(self.chunk_index) {
            self.close_chunk();
        }
        let f = self.file;
        let mut out = [0u8; 8];
        for i in 0..4 {
            out[i] = f[i] ^ f[i + 4];
            out[i + 4] = f[i + 8] ^ f[i + 12];
        }
        out
    }
}

/// Decifra `path` no lugar (via temporário), conferindo o MAC se houver.
pub fn decrypt_file(path: &Path, c: &Cipher) -> Result<(), DecryptError> {
    let aes = Aes128::new(GenericArray::from_slice(&c.key));
    let tmp = path.with_extension("vzdec");
    let result = (|| -> Result<(), DecryptError> {
        let mut input = BufReader::with_capacity(1 << 20, File::open(path)?);
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&tmp)?);
        let mut counter = u128::from_be_bytes(c.iv);
        let mut mac = c.mega_mac.map(|_| Mac::new(&aes, &c.iv));
        let mut buf = vec![0u8; 1 << 20];
        let mut stream = [0u8; 16];
        let mut used = 16usize; // posição dentro do bloco de chave atual
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for byte in &mut buf[..n] {
                if used == 16 {
                    stream = counter.to_be_bytes();
                    enc(&aes, &mut stream);
                    counter = counter.wrapping_add(1);
                    used = 0;
                }
                *byte ^= stream[used];
                used += 1;
            }
            if let Some(m) = mac.as_mut() {
                m.update(&buf[..n]);
            }
            out.write_all(&buf[..n])?;
        }
        out.flush()?;
        drop(out);
        if let (Some(m), Some(expected)) = (mac, c.mega_mac) {
            if m.finish() != expected {
                return Err(DecryptError::BadMac);
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&tmp, path)?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests;
