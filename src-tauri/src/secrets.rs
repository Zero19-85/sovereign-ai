//! API keys at rest, encrypted with Windows DPAPI (`CryptProtectData`).
//!
//! DPAPI ties the ciphertext to the signed-in Windows user: another account on the machine,
//! or a copy of `providers.json` taken to another PC, cannot decrypt it. Values are stored as
//! base64 of the DPAPI blob. A fixed application entropy means other programs running as the
//! same user cannot decrypt the blob with a plain `CryptUnprotectData` call either.

use base64::Engine as _;

const ENTROPY: &[u8] = b"SovereignAI/providers/v1";

/// Encrypts `plaintext` for the current Windows user; returns base64.
pub fn protect(plaintext: &str) -> Result<String, String> {
    let blob = dpapi::protect(plaintext.as_bytes())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(blob))
}

/// Decrypts a value produced by [`protect`].
pub fn unprotect(encoded: &str) -> Result<String, String> {
    let blob = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("stored key is not valid base64: {e}"))?;
    let plain = dpapi::unprotect(&blob)?;
    String::from_utf8(plain).map_err(|_| "decrypted key is not valid UTF-8".to_string())
}

#[cfg(windows)]
mod dpapi {
    use super::ENTROPY;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    /// Copies a DPAPI output blob into a Vec and frees the system allocation.
    ///
    /// SAFETY: `out` must have been filled by a successful CryptProtectData /
    /// CryptUnprotectData call, which allocates `pbData` with LocalAlloc.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData.cast()) };
        v
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: input and entropy point into live slices for the duration of the call;
        // DPAPI only reads them. `out` is written by the call and freed in `take`.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!("CryptProtectData failed: {}", std::io::Error::last_os_error()));
        }
        Ok(unsafe { take(out) })
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `protect`.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!(
                "could not decrypt the saved key (saved by another Windows user or PC?): {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(unsafe { take(out) })
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn protect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("DPAPI is only available on Windows".into())
    }
    pub fn unprotect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("DPAPI is only available on Windows".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_ciphertext_hides_the_key() {
        let key = "sk-test-1234567890-é✓";
        let sealed = protect(key).unwrap();
        assert!(!sealed.contains("sk-test"));
        assert_ne!(sealed, protect(key).unwrap(), "DPAPI output is salted");
        assert_eq!(unprotect(&sealed).unwrap(), key);
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let mut bytes = base64::engine::general_purpose::STANDARD.decode(protect("secret").unwrap()).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        let tampered = base64::engine::general_purpose::STANDARD.encode(bytes);
        assert!(unprotect(&tampered).is_err());
    }
}
