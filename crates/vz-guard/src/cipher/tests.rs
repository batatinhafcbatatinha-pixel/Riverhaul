use super::*;
use sha2::{Digest, Sha256};

// Vetor gerado à parte (Python + cryptography, MAC como no mega.py):
// chave 00..0f, nonce a0..a7, 1 300 005 bytes (vários blocos de MAC e um
// pedaço final que não fecha bloco).
const SIZE: usize = 1_300_005;
const CT_SHA256: &str = "ec1f46d80f34a23f5fcbdab0e732290fdc5f5970673baa4d31d29275614ca111";
const META_MAC: [u8; 8] = [0x78, 0xe7, 0x00, 0x3c, 0x2e, 0x20, 0xd6, 0xb1];

fn cipher(mac: Option<[u8; 8]>) -> Cipher {
    let mut key = [0u8; 16];
    for (i, k) in key.iter_mut().enumerate() {
        *k = i as u8;
    }
    let mut iv = [0u8; 16];
    for (i, b) in iv[..8].iter_mut().enumerate() {
        *b = 0xa0 + i as u8;
    }
    Cipher {
        key,
        iv,
        mega_mac: mac,
    }
}

fn plain() -> Vec<u8> {
    (0..SIZE).map(|i| ((i * 31 + 7) % 251) as u8).collect()
}

#[test]
fn ctr_and_mega_mac_match_reference() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("a.bin.vzpart");
    std::fs::write(&f, plain()).unwrap();
    // CTR é simétrico: "decifrar" o texto claro dá o cifrado de referência.
    decrypt_file(&f, &cipher(None)).unwrap();
    let ct = std::fs::read(&f).unwrap();
    let hex: String = Sha256::digest(&ct)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(hex, CT_SHA256);
    // Decifrar de verdade, conferindo o MAC.
    decrypt_file(&f, &cipher(Some(META_MAC))).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), plain());
    assert!(!dir.path().join("a.bin.vzdec").exists());
}

#[test]
fn wrong_mac_keeps_the_encrypted_file() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("b.bin.vzpart");
    std::fs::write(&f, b"conteudo qualquer").unwrap();
    let e = decrypt_file(&f, &cipher(Some([0; 8]))).unwrap_err();
    assert!(matches!(e, DecryptError::BadMac));
    assert_eq!(std::fs::read(&f).unwrap(), b"conteudo qualquer");
    assert!(!dir.path().join("b.bin.vzdec").exists());
}
