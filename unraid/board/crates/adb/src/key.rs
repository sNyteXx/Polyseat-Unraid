//! The key this server shows to devices.
//!
//! The private half stays in a file and is only ever touched by openssl, which every server has.
//! What is done here is arithmetic on the public half, because Android wants that in a form of its
//! own.

use std::array;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::broken;

/// What the device keeps next to the key once its user has said yes.
const NAME: &str = "polyseat-board";

const FILE: &str = "adbkey.pem";

/// The modulus of a key of 2048 bits, the only size ADB knows.
const MODULUS: usize = 256;

pub struct Key {
    file: PathBuf,
    public: String,
}

impl Key {
    /// Reads the key in `dir`, or makes one if there is none. A key that cannot be read is an error
    /// and is left alone: with a new one, every device would have to ask its user again.
    pub fn open(dir: &Path) -> io::Result<Key> {
        // Two that find no key at the same time would make one each, and only one of them stays.
        static MAKING: Mutex<()> = Mutex::new(());
        let making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
        let file = dir.join(FILE);
        if !file.try_exists()? {
            create(&file)?;
        }
        drop(making);
        let public = public(&file).map_err(|e| {
            let file = file.display();
            let message = format!(
                "{file}: {e} (if the file is deleted, a new key is made, and every device asks once more)"
            );
            io::Error::new(e.kind(), message)
        })?;
        Ok(Key { file, public })
    }

    /// For a device that lets everybody in.
    #[cfg(test)]
    pub(crate) fn none() -> Key {
        Key {
            file: PathBuf::from("/nowhere"),
            public: String::new(),
        }
    }

    /// The public half as one line, which is also what a device keeps in its list.
    pub fn public(&self) -> &str {
        &self.public
    }

    /// The fingerprint a device shows when it asks its user, for comparing the two.
    pub fn fingerprint(&self) -> io::Result<String> {
        let encoded = self.public.split(' ').next().unwrap_or_default();
        let key = STANDARD
            .decode(encoded)
            .map_err(|e| broken(e.to_string()))?;
        let digest = openssl(
            [OsStr::new("dgst"), "-md5".as_ref(), "-binary".as_ref()],
            &key,
        )?;
        let pairs: Vec<String> = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        Ok(pairs.join(":"))
    }

    /// Proves that this server holds the private half. The token is random and as long as a SHA-1
    /// digest, and is signed as if it were one.
    pub(crate) fn sign(&self, token: &[u8]) -> io::Result<Vec<u8>> {
        let args = [
            OsStr::new("pkeyutl"),
            "-sign".as_ref(),
            "-inkey".as_ref(),
            self.file.as_os_str(),
            "-passin".as_ref(),
            "pass:".as_ref(),
            "-pkeyopt".as_ref(),
            "rsa_padding_mode:pkcs1".as_ref(),
            "-pkeyopt".as_ref(),
            "digest:sha1".as_ref(),
        ];
        openssl(args, token)
    }
}

/// Makes a key and puts it in place in one step, so that a crash cannot leave half a key there.
fn create(file: &Path) -> io::Result<()> {
    let key = openssl([OsStr::new("genrsa"), "2048".as_ref()], b"")?;
    let new = file.with_extension("new");
    let place = || {
        // Left behind by a crash. Making the file anew is what gives it its mode.
        match fs::remove_file(&new) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = OpenOptions::new();
        let mut out = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        out.write_all(&key)?;
        out.sync_all()?;
        fs::rename(&new, file)
    };
    place().map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.display())))?;
    // Not every filesystem can do this for a directory. The key is in place either way.
    if let Some(dir) = file.parent() {
        let _ = File::open(dir).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

fn public(file: &Path) -> io::Result<String> {
    let args = [
        OsStr::new("rsa"),
        "-in".as_ref(),
        file.as_os_str(),
        "-passin".as_ref(),
        "pass:".as_ref(),
        "-RSAPublicKey_out".as_ref(),
        "-outform".as_ref(),
        "DER".as_ref(),
    ];
    let der = openssl(args, b"")?;
    let modulus = modulus(&der).ok_or_else(|| broken("this is not an RSA key of 2048 bits"))?;
    Ok(format!("{} {NAME}", STANDARD.encode(android(modulus))))
}

/// The modulus, out of the DER form of a public key: a sequence of two integers, the modulus and the
/// exponent. With 2048 bits and the usual exponent, all that surrounds the modulus is fixed.
fn modulus(der: &[u8]) -> Option<&[u8; MODULUS]> {
    der.strip_prefix(&[0x30, 0x82, 0x01, 0x0a, 0x02, 0x82, 0x01, 0x01, 0x00])?
        .strip_suffix(&[0x02, 0x03, 0x01, 0x00, 0x01])?
        .try_into()
        .ok()
}

/// Android's own form of a public key (`android_pubkey_encode` in its sources): the size of the
/// modulus in words, two numbers that spare the reader a division, and the exponent. All of it is in
/// words of 32 bits, the lowest first, each of them little endian.
fn android(modulus: &[u8; MODULUS]) -> Vec<u8> {
    const WORDS: usize = MODULUS / 4;
    let n: [u32; WORDS] = array::from_fn(|i| {
        let word = &modulus[MODULUS - 4 * (i + 1)..];
        u32::from_be_bytes([word[0], word[1], word[2], word[3]])
    });

    // 1/n modulo 2^32. An odd number is its own inverse modulo 2, and each round of Newton's method
    // doubles the bits that are right.
    let mut inverse = 1u32;
    for _ in 0..5 {
        inverse = inverse.wrapping_mul(2u32.wrapping_sub(n[0].wrapping_mul(inverse)));
    }

    // 2^4096 modulo n, by doubling 1 and taking n off whenever it fits.
    let mut square = [0u32; WORDS];
    square[0] = 1;
    for _ in 0..2 * 8 * MODULUS {
        let mut carry = 0;
        for word in &mut square {
            let high = *word >> 31;
            *word = *word << 1 | carry;
            carry = high;
        }
        if carry == 1 || square.iter().rev().ge(n.iter().rev()) {
            let mut borrow = false;
            for (word, taken) in square.iter_mut().zip(n) {
                let (less, first) = word.overflowing_sub(taken);
                let (less, second) = less.overflowing_sub(u32::from(borrow));
                *word = less;
                borrow = first || second;
            }
        }
    }

    let mut key = Vec::with_capacity(4 * (WORDS + WORDS + 3));
    let mut put = |word: u32| key.extend_from_slice(&word.to_le_bytes());
    put(WORDS as u32);
    put(inverse.wrapping_neg());
    n.into_iter().for_each(&mut put);
    square.into_iter().for_each(&mut put);
    put(65537);
    key
}

/// Runs openssl and returns what it prints. It cannot ask anybody for a password: where it might,
/// it is given an empty one.
fn openssl<'a>(args: impl IntoIterator<Item = &'a OsStr>, input: &[u8]) -> io::Result<Vec<u8>> {
    // By its place and not by its name: on the server, a directory that everybody may write to comes
    // before this one in the search path.
    let usual = Path::new("/usr/bin/openssl");
    let program = if usual.exists() {
        usual
    } else {
        Path::new("openssl")
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot start openssl: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Fails when openssl has already given up, and then it says why itself.
        let _ = stdin.write_all(input);
    }
    let output = child.wait_with_output()?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let first = said.lines().next().unwrap_or("no reason given");
    Err(io::Error::other(format!("openssl: {first}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same key twice, as openssl and as `adb keygen` write its public half.
    const DER: &str = include_str!("tests/public.der.base64");
    const ANDROID: &str = include_str!("tests/public.android.base64");

    #[test]
    fn the_public_half_is_what_the_real_tool_makes_of_it() {
        let der = STANDARD.decode(DER.trim()).expect("base64");
        let modulus = modulus(&der).expect("a key of 2048 bits");
        assert_eq!(STANDARD.encode(android(modulus)), ANDROID.trim());
    }

    /// No random key will ever have a word of zeros that a borrow has to pass through. This number
    /// has one. It is 2^2048 - 2^64 + 1, so 2^2048 is 2^64 - 1 modulo it, and 2^4096 the square of
    /// that.
    #[test]
    fn a_borrow_passes_through_a_zero() {
        let mut modulus = [0xff; MODULUS];
        modulus[MODULUS - 8..].copy_from_slice(&1u64.to_be_bytes());
        let key = android(&modulus);
        let square = u128::from(u64::MAX).pow(2).to_le_bytes();
        assert_eq!(key[8 + MODULUS..][..16], square);
        assert_eq!(key[8 + MODULUS + 16..8 + 2 * MODULUS], [0; MODULUS - 16]);
    }

    #[test]
    fn other_keys_are_not_mistaken_for_one() {
        let der = STANDARD.decode(DER.trim()).expect("base64");
        assert!(modulus(&der[1..]).is_none());
        assert!(modulus(&der[..der.len() - 1]).is_none());
        // Another exponent, and a modulus of another length.
        let mut other = der.clone();
        *other.last_mut().expect("not empty") = 3;
        assert!(modulus(&other).is_none());
        let mut longer = der;
        longer.insert(20, 0);
        assert!(modulus(&longer).is_none());
    }
}
