//! Cofre local. O arquivo contém o envelope da chave e o conteúdo autenticado.
use chacha20poly1305::{
    aead::{rand_core::RngCore, Aead, OsRng},
    KeyInit, XChaCha20Poly1305,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop, Default)]
pub struct Account {
    pub domain: String,
    pub cookie: String,
    pub premium: bool,
    pub expires: i64,
    /// Última consulta ao site (segundos Unix); 0 = nunca.
    #[serde(default)]
    pub checked_at: i64,
    /// Resposta da última consulta: a sessão ainda entra na conta.
    #[serde(default)]
    pub valid: Option<bool>,
    /// Tráfego restante informado pelo site, em bytes.
    #[serde(default)]
    pub traffic_left: Option<u64>,
    /// Observação do site ou o erro da consulta.
    #[serde(default)]
    pub note: Option<String>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Data {
    #[serde(default)]
    pub packages: std::collections::BTreeMap<String, Zeroizing<String>>,
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub passwords: Vec<Zeroizing<String>>,
    /// Chaves de fornecedores de captcha, indexadas por identificador
    /// (`2captcha`, `anticaptcha`, `capsolver`).
    #[serde(default)]
    pub captcha_keys: std::collections::BTreeMap<String, Zeroizing<String>>,
}
#[derive(Serialize, Deserialize)]
struct Envelope {
    salt: [u8; 16],
    wrapped: Vec<u8>,
    nonce: [u8; 24],
    cipher: Vec<u8>,
}
pub struct Vault {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    envelope: Envelope,
    pub data: Data,
}

fn invalid() -> io::Error {
    io::Error::other("Não foi possível abrir o cofre. Confira a senha ou o perfil do Windows.")
}
#[cfg(windows)]
fn dpapi(bytes: &mut [u8], seal: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        pbData: bytes.as_mut_ptr(),
        cbData: bytes.len().try_into().map_err(|_| invalid())?,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input vive até o retorno. A saída pertence ao DPAPI e exige LocalFree.
    unsafe {
        let ok = if seal {
            CryptProtectData(&input, null(), null(), null(), null(), 1, &mut out)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), 1, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(invalid());
        }
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = Zeroizing::new(buf.to_vec());
        buf.zeroize();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
#[cfg(not(windows))]
fn dpapi(_: &mut [u8], _: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    Err(io::Error::other("Informe uma senha mestra."))
}
impl Vault {
    pub fn open(dir: &Path, password: Option<&str>) -> io::Result<Self> {
        let path = dir.join("vault.bin");
        let exists = path.try_exists()?;
        let mut envelope: Envelope = if exists {
            serde_json::from_slice(&fs::read(&path)?).map_err(|_| invalid())?
        } else {
            let mut salt = [0; 16];
            OsRng.fill_bytes(&mut salt);
            Envelope {
                salt,
                wrapped: vec![],
                nonce: [0; 24],
                cipher: vec![],
            }
        };
        let mut key = Zeroizing::new([0; 32]);
        if let Some(pass) = password.filter(|s| !s.is_empty()) {
            if !envelope.wrapped.is_empty() {
                return Err(invalid());
            }
            argon2::Argon2::default()
                .hash_password_into(pass.as_bytes(), &envelope.salt, &mut *key)
                .map_err(|_| invalid())?;
        } else if exists {
            if envelope.wrapped.is_empty() {
                return Err(invalid());
            }
            let raw = dpapi(&mut envelope.wrapped, false)?;
            if raw.len() != 32 {
                return Err(invalid());
            }
            key.copy_from_slice(&raw);
        } else {
            OsRng.fill_bytes(&mut *key);
            envelope.wrapped = dpapi(&mut *key, true)?.to_vec();
        }
        let data = if exists {
            let bytes = Zeroizing::new(
                XChaCha20Poly1305::new((&*key).into())
                    .decrypt((&envelope.nonce).into(), envelope.cipher.as_ref())
                    .map_err(|_| invalid())?,
            );
            serde_json::from_slice(&bytes).map_err(|_| invalid())?
        } else {
            Data::default()
        };
        Ok(Self {
            path,
            key,
            envelope,
            data,
        })
    }
    pub fn save(&mut self) -> io::Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(&self.data)?);
        OsRng.fill_bytes(&mut self.envelope.nonce);
        self.envelope.cipher = XChaCha20Poly1305::new((&*self.key).into())
            .encrypt((&self.envelope.nonce).into(), bytes.as_slice())
            .map_err(|_| invalid())?;
        let mut temp = tempfile::NamedTempFile::new_in(self.path.parent().ok_or_else(invalid)?)?;
        temp.write_all(&serde_json::to_vec(&self.envelope)?)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn roundtrip(pass: Option<&str>) {
        let d = tempfile::tempdir().unwrap();
        let mut v = Vault::open(d.path(), pass).unwrap();
        v.data
            .passwords
            .push(Zeroizing::new("frase-de-teste".into()));
        v.save().unwrap();
        assert!(!fs::read_to_string(&v.path)
            .unwrap()
            .contains("frase-de-teste"));
        assert!(Vault::open(d.path(), Some("outra")).is_err());
        assert_eq!(
            Vault::open(d.path(), pass).unwrap().data.passwords[0].as_str(),
            "frase-de-teste"
        );
        v.envelope.cipher[0] ^= 1;
        fs::write(&v.path, serde_json::to_vec(&v.envelope).unwrap()).unwrap();
        assert!(Vault::open(d.path(), pass).is_err());
    }
    #[test]
    fn master() {
        roundtrip(Some("segredo"))
    }
    #[cfg(windows)]
    #[test]
    fn windows_profile() {
        roundtrip(None)
    }
}
