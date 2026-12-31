//! Keep only a per-user key in Keychain. The encrypted values travel with
//! library migrations and are removed by the usual settings and purge flows.
use anyhow::{Context, Result, anyhow};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};

const FORMAT: &[u8] = b"Mocubie Keychain v1";

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("Cannot generate secure random bytes"))?;
    Ok(bytes)
}

#[cfg(not(test))]
fn user_key(create: bool) -> Result<[u8; 32]> {
    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework_sys::base::{errSecDuplicateItem, errSecItemNotFound};

    const SERVICE: &str = "Mocubie";
    const ACCOUNT: &str = "Library encryption key v1";
    let keychain = SecKeychain::default()?;
    let read = || keychain.find_generic_password(SERVICE, ACCOUNT);
    let (key, _) = match read() {
        Ok(item) => item,
        Err(err) if create && err.code() == errSecItemNotFound => {
            let candidate = random()?;
            // The desktop and CLI may initialize simultaneously. Never update
            // an existing key, even when another process wins this race.
            match keychain.add_generic_password(SERVICE, ACCOUNT, &candidate) {
                Ok(()) => return Ok(candidate),
                Err(err) if err.code() == errSecDuplicateItem => read()?,
                Err(err) => return Err(err.into()),
            }
        }
        Err(err) => return Err(err.into()),
    };
    key.as_ref()
        .try_into()
        .context("Invalid Mocubie key length")
}

// Unit tests must never access or change the user's Keychain.
#[cfg(test)]
fn user_key(_: bool) -> Result<[u8; 32]> {
    static KEY: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(|| random().unwrap());
    Ok(*KEY)
}

pub(super) fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let key = user_key(encrypt).context("Cannot access the Mocubie key in macOS Keychain")?;
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &key).map_err(|_| anyhow!("Invalid Mocubie key"))?,
    );
    let aad = Aad::from(FORMAT);
    if encrypt {
        let nonce = random()?;
        let mut data = bytes.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut data)
            .map_err(|_| anyhow!("Cannot protect credential"))?;
        Ok([FORMAT, &nonce, &data].concat())
    } else {
        let (nonce, data) = bytes
            .strip_prefix(FORMAT)
            .and_then(|value| value.split_first_chunk::<NONCE_LEN>())
            .context("Invalid protected credential")?;
        let mut data = data.to_vec();
        let plaintext = key
            .open_in_place(Nonce::assume_unique_for_key(*nonce), aad, &mut data)
            .map_err(|_| anyhow!("Cannot open protected credential"))?;
        Ok(plaintext.to_vec())
    }
}

#[test]
fn credentials_round_trip_with_fresh_nonces_and_reject_modified_data() -> Result<()> {
    let secret = "test-密钥".as_bytes();
    let mut sealed = protect(secret, true)?;
    assert_ne!(sealed, protect(secret, true)?);
    assert_eq!(protect(&sealed, false)?, secret);
    assert!(protect(&sealed[..3], false).is_err());
    *sealed.last_mut().unwrap() ^= 1;
    assert!(protect(&sealed, false).is_err());
    Ok(())
}
