//! VAPID (RFC 8292): the signature by which a push service knows who is sending.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

use crate::Error;

/// How long a signature is good for. The limit is a day, and half of that leaves room for a clock
/// that is wrong.
const LIFETIME: u64 = 12 * 3600;

/// The key of this sender. Every subscription is bound to it, so a new key means that all browsers
/// have to subscribe again.
#[derive(Debug)]
pub struct Vapid {
    key: EcdsaKeyPair,
}

impl Vapid {
    /// A new key, and the one line of text to store for [`Vapid::load`]. The line is the secret.
    pub fn generate() -> Result<(Vapid, String), Error> {
        let random = SystemRandom::new();
        let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
            .map_err(|_| Error::new("no key could be made: the system has no random numbers"))?;
        let stored = BASE64.encode(document);
        Ok((Vapid::load(&stored)?, stored))
    }

    /// The key from the line that [`Vapid::generate`] gave.
    pub fn load(stored: &str) -> Result<Vapid, Error> {
        let unusable = |why| Error::new(format!("the stored Web Push key is not usable: {why}"));
        let document = BASE64
            .decode(stored.trim())
            .map_err(|_| unusable("not base64url".into()))?;
        let random = SystemRandom::new();
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &document, &random)
            .map(|key| Vapid { key })
            .map_err(|e| unusable(e.to_string()))
    }

    /// The public half in the form that `pushManager.subscribe` takes as `applicationServerKey`.
    pub fn public(&self) -> String {
        BASE64.encode(self.key.public_key())
    }

    /// The value of `Authorization` for one push service.
    pub fn authorization(&self, audience: &str, contact: &str) -> Result<String, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::new("the clock of this machine is wrong"))?;
        let token = claims(audience, now.as_secs() + LIFETIME, contact)?;
        let signature = self
            .key
            .sign(&SystemRandom::new(), token.as_bytes())
            .map_err(|_| Error::new("signing for the push service failed"))?;
        let signature = BASE64.encode(signature);
        Ok(format!("vapid t={token}.{signature}, k={}", self.public()))
    }
}

/// The part of the token that is signed.
pub fn claims(audience: &str, expires: u64, contact: &str) -> Result<String, Error> {
    // It is put into JSON as it is, so it must not be able to end the string it stands in.
    let harmless = |b: u8| b.is_ascii_graphic() && b != b'"' && b != b'\\';
    let address = contact
        .strip_prefix("mailto:")
        .filter(|mail| mail.contains('@'))
        .or_else(|| contact.strip_prefix("https://"));
    if address.is_none_or(str::is_empty) || !contact.bytes().all(harmless) {
        return Err(Error::new(
            "the contact for the push services must be a mailto: or https: address",
        ));
    }
    let header = BASE64.encode(r#"{"typ":"JWT","alg":"ES256"}"#);
    let body = format!(r#"{{"aud":"{audience}","exp":{expires},"sub":"{contact}"}}"#);
    Ok(format!("{header}.{}", BASE64.encode(body)))
}
