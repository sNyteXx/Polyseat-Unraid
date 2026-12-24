//! The message as only one browser can read it (RFC 8291, aes128gcm).

use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::error::Unspecified;
use ring::hkdf::{HKDF_SHA256, KeyType, Prk, Salt};
use ring::rand::{SecureRandom, SystemRandom};

use crate::{Error, Subscription};

/// What every push service has to take (RFC 8030, 7.2). The message is one record of that size.
const RECORD: usize = 4096;

/// The salt, the size of a record, the length of our key and the key itself.
const HEADER: usize = 16 + 4 + 1 + 65;

/// Behind the payload stand the mark of the last record and the tag of the encryption.
pub const MAX_PAYLOAD: usize = RECORD - HEADER - 1 - 16;

/// Browsers leave the padding out, and some libraries around them do not.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub fn message(sub: &Subscription, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if payload.len() > MAX_PAYLOAD {
        return Err(Error::new(format!(
            "a push message has room for {MAX_PAYLOAD} bytes, and this one has {}",
            payload.len()
        )));
    }
    let browser: [u8; 65] = key(&sub.p256dh, "p256dh")?;
    let auth: [u8; 16] = key(&sub.auth, "auth")?;

    let failed = |_: Unspecified| Error::new("the push message could not be encrypted");
    let random = SystemRandom::new();
    let mut salt = [0; 16];
    random.fill(&mut salt).map_err(failed)?;
    // A key for this message only.
    let ours = EphemeralPrivateKey::generate(&ECDH_P256, &random).map_err(failed)?;
    let public = ours.compute_public_key().map_err(failed)?;
    let theirs = UnparsedPublicKey::new(&ECDH_P256, browser);
    agree_ephemeral(ours, &theirs, |shared| {
        let keys = derive(shared, &browser, public.as_ref(), &auth, &salt)?;
        seal(&keys, public.as_ref(), &salt, payload)
    })
    .map_err(|_| Error::new("p256dh of the subscription is not a public key"))?
    .map_err(failed)
}

fn key<const N: usize>(text: &str, name: &str) -> Result<[u8; N], Error> {
    let bytes = BASE64.decode(text).ok();
    bytes.and_then(|b| b.try_into().ok()).ok_or_else(|| {
        Error::new(format!(
            "{name} of the subscription is not {N} bytes in base64url"
        ))
    })
}

/// The key and the nonce for the one record.
pub struct Keys {
    pub key: [u8; 16],
    pub nonce: [u8; NONCE_LEN],
}

/// From the shared secret on nothing is random any more, so the example of the RFC is a test for all
/// of it.
pub fn derive(
    shared: &[u8],
    browser: &[u8],
    ours: &[u8],
    auth: &[u8],
    salt: &[u8],
) -> Result<Keys, Unspecified> {
    let combined = Salt::new(HKDF_SHA256, auth).extract(shared);
    let secret: [u8; 32] = expand(&combined, &[b"WebPush: info\0", browser, ours])?;
    let prk = Salt::new(HKDF_SHA256, salt).extract(&secret);
    Ok(Keys {
        key: expand(&prk, &[b"Content-Encoding: aes128gcm\0"])?,
        nonce: expand(&prk, &[b"Content-Encoding: nonce\0"])?,
    })
}

pub fn seal(keys: &Keys, ours: &[u8], salt: &[u8], payload: &[u8]) -> Result<Vec<u8>, Unspecified> {
    let mut out = Vec::with_capacity(RECORD);
    out.extend_from_slice(salt);
    out.extend_from_slice(&(RECORD as u32).to_be_bytes());
    out.push(ours.len() as u8);
    out.extend_from_slice(ours);
    let record = out.len();
    out.extend_from_slice(payload);
    // Two marks the last record, and nothing follows it.
    out.push(2);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &keys.key)?);
    let nonce = Nonce::assume_unique_for_key(keys.nonce);
    let tag = key.seal_in_place_separate_tag(nonce, Aad::empty(), &mut out[record..])?;
    out.extend_from_slice(tag.as_ref());
    Ok(out)
}

fn expand<const N: usize>(prk: &Prk, info: &[&[u8]]) -> Result<[u8; N], Unspecified> {
    struct Length(usize);
    impl KeyType for Length {
        fn len(&self) -> usize {
            self.0
        }
    }
    let mut out = [0; N];
    prk.expand(info, Length(N))?.fill(&mut out)?;
    Ok(out)
}
