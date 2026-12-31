//! Protect credentials for the current user. Never fall back to clear text.
use anyhow::Result;
use serde_json::Value;

#[cfg(windows)]
fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI consumes the input during the call and returns a LocalAlloc
    // buffer. Copy the reported bytes before releasing that buffer exactly once.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let result = if output.cbData == 0 {
            vec![]
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        };
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::protect;

#[cfg(not(any(windows, target_os = "macos")))]
fn protect(_: &[u8], _: bool) -> Result<Vec<u8>> {
    anyhow::bail!("Credential storage is not available on this platform")
}

pub fn seal(value: &str) -> Result<Value> {
    Ok(serde_json::to_value(protect(value.as_bytes(), true)?)?)
}
pub fn open(value: &Value) -> Result<String> {
    let bytes: Vec<u8> = serde_json::from_value(value.clone())?;
    Ok(String::from_utf8(protect(&bytes, false)?)?)
}
