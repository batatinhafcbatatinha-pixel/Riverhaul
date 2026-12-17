//! AES para os plugins (`ctx.crypto`): ECB e CBC sem preenchimento, chaves
//! de 128, 192 ou 256 bits. Usado, por exemplo, para os nomes e chaves de
//! pasta do MEGA.

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};

enum Key {
    A128(aes::Aes128),
    A192(aes::Aes192),
    A256(aes::Aes256),
}

impl Key {
    fn new(k: &[u8]) -> Result<Self, String> {
        Ok(match k.len() {
            16 => Self::A128(aes::Aes128::new(GenericArray::from_slice(k))),
            24 => Self::A192(aes::Aes192::new(GenericArray::from_slice(k))),
            32 => Self::A256(aes::Aes256::new(GenericArray::from_slice(k))),
            n => return Err(format!("chave de {n} bytes (use 16, 24 ou 32)")),
        })
    }

    fn run(&self, decrypt: bool, block: &mut [u8]) {
        let b = GenericArray::from_mut_slice(block);
        match (self, decrypt) {
            (Self::A128(k), true) => k.decrypt_block(b),
            (Self::A128(k), false) => k.encrypt_block(b),
            (Self::A192(k), true) => k.decrypt_block(b),
            (Self::A192(k), false) => k.encrypt_block(b),
            (Self::A256(k), true) => k.decrypt_block(b),
            (Self::A256(k), false) => k.encrypt_block(b),
        }
    }
}

pub fn aes(
    mode: &str,
    decrypt: bool,
    key: &[u8],
    data: &[u8],
    iv: &[u8],
) -> Result<Vec<u8>, String> {
    if !data.len().is_multiple_of(16) {
        return Err("os dados precisam ter múltiplo de 16 bytes".into());
    }
    let k = Key::new(key)?;
    let mut out = data.to_vec();
    match mode.to_ascii_lowercase().as_str() {
        "ecb" => {
            for b in out.as_chunks_mut::<16>().0 {
                k.run(decrypt, b);
            }
        }
        "cbc" => {
            let mut prev = [0u8; 16];
            if !iv.is_empty() {
                if iv.len() != 16 {
                    return Err("o iv precisa de 16 bytes".into());
                }
                prev.copy_from_slice(iv);
            }
            for b in out.as_chunks_mut::<16>().0 {
                if decrypt {
                    let mut cur = [0u8; 16];
                    cur.copy_from_slice(b);
                    k.run(true, b);
                    for (x, p) in b.iter_mut().zip(prev) {
                        *x ^= p;
                    }
                    prev = cur;
                } else {
                    for (x, p) in b.iter_mut().zip(prev) {
                        *x ^= p;
                    }
                    k.run(false, b);
                    prev.copy_from_slice(b);
                }
            }
        }
        m => return Err(format!("modo \"{m}\" desconhecido (use ecb ou cbc)")),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::aes;

    // FIPS-197, apêndice C.1 (AES-128).
    #[test]
    fn fips_vector_and_cbc_roundtrip() {
        let key: Vec<u8> = (0u8..16).collect();
        let pt: Vec<u8> = (0u8..16).map(|i| i * 0x11).collect();
        let ct = aes("ecb", false, &key, &pt, &[]).unwrap();
        let hex: String = ct.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "69c4e0d86a7b0430d8cdb78070b4c55a");
        assert_eq!(aes("ecb", true, &key, &ct, &[]).unwrap(), pt);

        let data: Vec<u8> = (0u8..48).collect();
        let iv = [7u8; 16];
        let enc = aes("cbc", false, &key, &data, &iv).unwrap();
        assert_ne!(enc[16..32], enc[0..16]);
        assert_eq!(aes("cbc", true, &key, &enc, &iv).unwrap(), data);
        assert!(aes("cbc", true, &key, &data[..10], &iv).is_err());
        assert!(aes("xts", true, &key, &data, &iv).is_err());
    }
}
