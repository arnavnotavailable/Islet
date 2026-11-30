//! Crypto for Quick Share, straight on Windows CNG (bcrypt.dll): no crates.
//!
//! SHA-256/512, HMAC-SHA256, HKDF-SHA256, AES-256-CBC and P-256 ECDH. All
//! of it is hardware-accelerated where the CPU allows (AES-NI, SHA-NI).

use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::NTSTATUS;
use windows::Win32::Security::Cryptography::*;

pub type Res<T> = Result<T, String>;

fn chk(what: &str, s: NTSTATUS) -> Res<()> {
    if s.0 >= 0 {
        Ok(())
    } else {
        Err(format!("{what}: NTSTATUS {:#010x}", s.0 as u32))
    }
}

pub fn random(buf: &mut [u8]) {
    // The system RNG does not fail in practice; a failure here would leave the
    // buffer zeroed, so refuse to go on rather than use a predictable value.
    let s = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(s.0 >= 0, "BCryptGenRandom failed");
}

pub fn random_vec(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    random(&mut v);
    v
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let s = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    assert!(s.0 >= 0, "BCryptHash sha256");
    out
}

pub fn sha512(data: &[u8]) -> [u8; 64] {
    let mut out = [0u8; 64];
    let s = unsafe { BCryptHash(BCRYPT_SHA512_ALG_HANDLE, None, data, &mut out) };
    assert!(s.0 >= 0, "BCryptHash sha512");
    out
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    // An empty HMAC key is legal but CNG rejects a zero-length secret; HMAC
    // pads the key with zeros anyway, so one zero byte is equivalent.
    let zero = [0u8];
    let key = if key.is_empty() { &zero[..] } else { key };
    let s = unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(key), data, &mut out) };
    assert!(s.0 >= 0, "BCryptHash hmac");
    out
}

/// HKDF-SHA256 (RFC 5869).
pub fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let prk = hmac_sha256(salt, ikm);
    let mut okm = Vec::with_capacity(len + 32);
    let mut t: Vec<u8> = Vec::new();
    let mut i = 1u8;
    while okm.len() < len {
        let mut m = Vec::with_capacity(t.len() + info.len() + 1);
        m.extend_from_slice(&t);
        m.extend_from_slice(info);
        m.push(i);
        t = hmac_sha256(&prk, &m).to_vec();
        okm.extend_from_slice(&t);
        i += 1;
    }
    okm.truncate(len);
    okm
}

/// Constant-time comparison.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

// ---------------------------------------------------------------------------
// AES-256-CBC
// ---------------------------------------------------------------------------

fn aes_alg() -> Res<BCRYPT_ALG_HANDLE> {
    static ALG: OnceLock<usize> = OnceLock::new();
    if let Some(h) = ALG.get() {
        return Ok(BCRYPT_ALG_HANDLE(*h as *mut _));
    }
    unsafe {
        let mut h = BCRYPT_ALG_HANDLE::default();
        chk("open AES", BCryptOpenAlgorithmProvider(&mut h, BCRYPT_AES_ALGORITHM, PCWSTR::null(), BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)))?;
        let mode: Vec<u8> = BCRYPT_CHAIN_MODE_CBC.as_wide().iter().chain(std::iter::once(&0u16)).flat_map(|c| c.to_le_bytes()).collect();
        chk("set CBC", BCryptSetProperty(BCRYPT_HANDLE(h.0), BCRYPT_CHAINING_MODE, &mode, 0))?;
        // A race here just opens a second provider handle that is never closed:
        // harmless, and the provider lives for the whole process anyway.
        let _ = ALG.set(h.0 as usize);
        Ok(BCRYPT_ALG_HANDLE(*ALG.get().unwrap() as *mut _))
    }
}

pub struct AesKey(BCRYPT_KEY_HANDLE);

// A CNG key handle may be used from any thread, just not concurrently.
unsafe impl Send for AesKey {}

impl AesKey {
    pub fn new(key: &[u8]) -> Res<Self> {
        let alg = aes_alg()?;
        let mut h = BCRYPT_KEY_HANDLE::default();
        unsafe { chk("AES key", BCryptGenerateSymmetricKey(alg, &mut h, None, key, 0))? };
        Ok(AesKey(h))
    }

    /// CBC with PKCS#7 padding.
    pub fn encrypt(&self, iv: &[u8; 16], data: &[u8]) -> Res<Vec<u8>> {
        let mut iv = *iv;
        let mut out = vec![0u8; data.len() + 16];
        let mut n = 0u32;
        unsafe { chk("AES encrypt", BCryptEncrypt(self.0, Some(data), None, Some(&mut iv), Some(&mut out), &mut n, BCRYPT_FLAGS(BCRYPT_BLOCK_PADDING.0)))? };
        out.truncate(n as usize);
        Ok(out)
    }

    pub fn decrypt(&self, iv: &[u8], data: &[u8]) -> Res<Vec<u8>> {
        let mut iv: [u8; 16] = iv.try_into().map_err(|_| "bad IV length".to_string())?;
        let mut out = vec![0u8; data.len()];
        let mut n = 0u32;
        unsafe { chk("AES decrypt", BCryptDecrypt(self.0, Some(data), None, Some(&mut iv), Some(&mut out), &mut n, BCRYPT_FLAGS(BCRYPT_BLOCK_PADDING.0)))? };
        out.truncate(n as usize);
        Ok(out)
    }
}

impl Drop for AesKey {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyKey(self.0);
        }
    }
}

// ---------------------------------------------------------------------------
// P-256 ECDH
// ---------------------------------------------------------------------------

pub struct EcKey(BCRYPT_KEY_HANDLE);

unsafe impl Send for EcKey {}

impl EcKey {
    pub fn generate() -> Res<Self> {
        unsafe {
            let mut h = BCRYPT_KEY_HANDLE::default();
            chk("EC generate", BCryptGenerateKeyPair(BCRYPT_ECDH_P256_ALG_HANDLE, &mut h, 256, 0))?;
            chk("EC finalize", BCryptFinalizeKeyPair(h, 0))?;
            Ok(EcKey(h))
        }
    }

    /// Public point as big-endian (x, y), 32 bytes each.
    pub fn public(&self) -> Res<([u8; 32], [u8; 32])> {
        let mut blob = [0u8; 8 + 64];
        let mut n = 0u32;
        unsafe { chk("EC export", BCryptExportKey(self.0, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut n, 0))? };
        if n as usize != blob.len() {
            return Err("unexpected EC blob size".into());
        }
        let mut x = [0u8; 32];
        let mut y = [0u8; 32];
        x.copy_from_slice(&blob[8..40]);
        y.copy_from_slice(&blob[40..72]);
        Ok((x, y))
    }

    /// ECDH with the peer's public point; returns the shared x coordinate,
    /// big-endian. CNG rejects points that are not on the curve.
    pub fn agree(&self, px: &[u8; 32], py: &[u8; 32]) -> Res<[u8; 32]> {
        unsafe {
            let mut blob = Vec::with_capacity(72);
            blob.extend_from_slice(&BCRYPT_ECDH_PUBLIC_P256_MAGIC.to_le_bytes());
            blob.extend_from_slice(&32u32.to_le_bytes());
            blob.extend_from_slice(px);
            blob.extend_from_slice(py);
            let mut peer = BCRYPT_KEY_HANDLE::default();
            chk("EC import", BCryptImportKeyPair(BCRYPT_ECDH_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut peer, &blob, 0))?;
            let mut secret = BCRYPT_SECRET_HANDLE::default();
            let r = chk("EC agree", BCryptSecretAgreement(self.0, peer, &mut secret, 0));
            let _ = BCryptDestroyKey(peer);
            r?;
            let mut raw = [0u8; 32];
            let mut n = 0u32;
            let r = chk("EC derive", BCryptDeriveKey(secret, BCRYPT_KDF_RAW_SECRET, None, Some(&mut raw), &mut n, 0));
            let _ = BCryptDestroySecret(secret);
            r?;
            // CNG hands the raw secret back little-endian.
            raw.reverse();
            Ok(raw)
        }
    }
}

impl Drop for EcKey {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyKey(self.0);
        }
    }
}

#[cfg(test)]
pub fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_abc() {
        assert_eq!(sha256(b"abc").to_vec(), hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    }

    #[test]
    fn sha512_abc() {
        assert_eq!(&sha512(b"abc")[..8], &hex("ddaf35a193617aba")[..]);
    }

    #[test]
    fn hmac_rfc4231_case1() {
        let key = [0x0bu8; 20];
        assert_eq!(hmac_sha256(&key, b"Hi There").to_vec(), hex("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"));
    }

    #[test]
    fn hkdf_rfc5869_case1() {
        let ikm = [0x0bu8; 22];
        let salt = hex("000102030405060708090a0b0c");
        let info = hex("f0f1f2f3f4f5f6f7f8f9");
        assert_eq!(hkdf(&salt, &ikm, &info, 42), hex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"));
    }

    #[test]
    fn aes256_cbc_nist() {
        let key = hex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4");
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let pt = hex("6bc1bee22e409f96e93d7e117393172a");
        let k = AesKey::new(&key).unwrap();
        let ct = k.encrypt(&iv, &pt).unwrap();
        assert_eq!(ct.len(), 32); // one data block plus a padding block
        assert_eq!(&ct[..16], &hex("f58c4c04d6e5f1ba779eabfb5f7bfbd6")[..]);
        assert_eq!(k.decrypt(&iv, &ct).unwrap(), pt);
    }

    #[test]
    fn ecdh_agrees_both_ways() {
        let a = EcKey::generate().unwrap();
        let b = EcKey::generate().unwrap();
        let (ax, ay) = a.public().unwrap();
        let (bx, by) = b.public().unwrap();
        let s1 = a.agree(&bx, &by).unwrap();
        let s2 = b.agree(&ax, &ay).unwrap();
        assert_eq!(s1, s2);
        assert_ne!(s1, [0u8; 32]);
    }

    #[test]
    fn ecdh_rejects_off_curve_point() {
        let a = EcKey::generate().unwrap();
        assert!(a.agree(&[1u8; 32], &[2u8; 32]).is_err());
    }
}
