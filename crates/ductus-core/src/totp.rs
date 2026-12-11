//! A second factor for local accounts: time-based one-time codes (TOTP, RFC 6238) from an
//! authenticator app, and one-time recovery codes for when the phone is lost.
//!
//! The app and the engine share a random key; each 30 seconds both derive a 6-digit code from it
//! and the time. The engine must read the key back to check a code, so it can't be hashed like a
//! password: it is sealed with `DUCTUS_SECRET_KEY` (ChaCha20-Poly1305, as `secrets/<env>.json`
//! values are), bound to the account's id, so a sealed key copied to another account's row
//! doesn't open. Recovery codes are only compared, so only their SHA-256 is kept (they are random,
//! 120 bits each: too many to guess, so a slow, salted hash would add nothing).

use crate::secrets::{KEY_VAR, cipher, random};
use anyhow::{Context, Result, anyhow, bail};
use chacha20poly1305::Nonce;
use chacha20poly1305::aead::{Aead, Payload};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// Seconds a code lasts (what every authenticator app uses).
pub const STEP: i64 = 30;
/// Digits in a code.
pub const DIGITS: usize = 6;
/// How many recovery codes a person gets at a time.
pub const RECOVERY_CODES: usize = 10;
/// The name apps list the account under, before the username.
pub const ISSUER: &str = "Ductus";

/// A new random key: 20 bytes, as RFC 4226 recommends for HMAC-SHA1.
pub fn new_key() -> Vec<u8> {
    random::<20>().to_vec()
}

/// The time step `unix_seconds` falls in.
pub fn step_of(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(STEP)
}

/// The code for one time step (RFC 6238 with HMAC-SHA1, 6 digits: what every app does by
/// default; some ignore any other setting).
pub fn code(key: &[u8], step: i64) -> String {
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = (hash[hash.len() - 1] & 0x0f) as usize;
    let number = u32::from_be_bytes([hash[at] & 0x7f, hash[at + 1], hash[at + 2], hash[at + 3]]);
    format!("{:0width$}", number % 10u32.pow(DIGITS as u32), width = DIGITS)
}

/// Whether `typed` looks like an app's code (6 digits, spaces allowed: apps show `123 456`),
/// rather than a recovery code.
pub fn looks_like_code(typed: &str) -> bool {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    digits.len() == DIGITS && digits.bytes().all(|b| b.is_ascii_digit())
}

/// The time step `typed` is the code of, if it is the code of the step `now` falls in or the one
/// either side (a phone's clock a little off, or a code typed as it changed). The caller still
/// refuses a step already used: a code works once.
pub fn check(key: &[u8], typed: &str, now_unix: i64) -> Option<i64> {
    let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if typed.len() != DIGITS {
        return None;
    }
    let now = step_of(now_unix);
    // Every candidate is computed and compared in full, so the time taken says nothing.
    let mut found = None;
    for step in [now - 1, now, now + 1] {
        let expected = code(key, step);
        let same = expected.bytes().zip(typed.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        if same && found.is_none() {
            found = Some(step);
        }
    }
    found
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding: how apps take a key typed in by hand.
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for &b in bytes {
        buffer = (buffer << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(BASE32[((buffer >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// The key as people type it into an app: base32 in groups of four.
pub fn grouped(key: &[u8]) -> String {
    let text = base32(key);
    text.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).expect("ASCII")).collect::<Vec<_>>().join(" ")
}

/// The `otpauth://` link a QR code carries: apps read the key, the account and who it's for
/// from it. The issuer goes in the label and as a parameter (older apps read only one).
pub fn uri(environment: &str, username: &str, key: &[u8]) -> String {
    let issuer = format!("{ISSUER} {environment}");
    let label = format!("{}:{}", encode(&issuer), encode(username));
    format!(
        "otpauth://totp/{label}?secret={}&issuer={}&algorithm=SHA1&digits=6&period=30",
        base32(key),
        encode(&issuer)
    )
}

/// Percent-encoding for a URI's label and parameters: everything but unreserved characters.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What a sealed key is bound to: this account only.
fn aad(user_id: i32) -> String {
    format!("ductus/second-factor/{user_id}")
}

/// The engine's key for sealing (`DUCTUS_SECRET_KEY`), or why there's none.
pub fn sealing_key() -> Result<String> {
    std::env::var(KEY_VAR).map_err(|_| {
        anyhow!(
            "the engine has no {KEY_VAR}: a second factor's key is kept encrypted with it. Set it for the engine (`ductus secret init` makes one) and restart"
        )
    })
}

/// `key` sealed for account `user_id` with `sealing_key` (base64, `DUCTUS_SECRET_KEY`'s form):
/// a random nonce, then the ciphertext.
pub fn seal(sealing_key: &str, user_id: i32, key: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<12>();
    let aad = aad(user_id);
    let sealed = cipher(sealing_key)?
        .encrypt(&Nonce::from(nonce), Payload { msg: key, aad: aad.as_bytes() })
        .map_err(|_| anyhow!("encryption failed"))?;
    Ok([nonce.as_slice(), &sealed].concat())
}

/// The key `seal` sealed for account `user_id`.
pub fn open(sealing_key: &str, user_id: i32, sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 12 {
        bail!("the second factor's stored key is corrupt");
    }
    let (nonce, ciphertext) = sealed.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().expect("length checked");
    let aad = aad(user_id);
    cipher(sealing_key)
        .context("DUCTUS_SECRET_KEY")?
        .decrypt(&Nonce::from(nonce), Payload { msg: ciphertext, aad: aad.as_bytes() })
        .map_err(|_| {
            anyhow!(
                "the second factor's key doesn't open with this {KEY_VAR}: it was set up under another one. Use a recovery code, or ask an admin to reset it"
            )
        })
}

/// A new set of recovery codes, as shown (`abcd-efgh-ijkl-mnop-qrst-uvwx`: 24 base32 characters,
/// 120 bits), and what is kept of each. 112 bits or more is what lets a plain SHA-256 keep them
/// (ASVS 6.5.2); shorter ones would need a salted password hash each, checked one by one.
pub fn new_recovery_codes() -> (Vec<String>, Vec<Vec<u8>>) {
    let codes: Vec<String> = (0..RECOVERY_CODES)
        .map(|_| {
            let text = base32(&random::<15>()).to_lowercase();
            text.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).expect("ASCII")).collect::<Vec<_>>().join("-")
        })
        .collect();
    let kept = codes.iter().map(|c| recovery_hash(c)).collect();
    (codes, kept)
}

/// What is kept of a recovery code, and what one typed is compared by: case, spaces and dashes
/// don't matter.
pub fn recovery_hash(typed: &str) -> Vec<u8> {
    let clean: String = typed.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
    Sha256::digest(clean.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238's SHA-1 test vectors (appendix B: 8 digits there, the last 6 here).
    #[test]
    fn codes_are_rfc_6238_s() {
        let key = b"12345678901234567890";
        for (time, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(code(key, step_of(time)), expected, "at {time}");
        }
    }

    /// A code works for its own 30 seconds and the steps either side, no further; spaces are
    /// ignored; anything else isn't a code.
    #[test]
    fn a_code_is_taken_one_step_either_side() {
        let key = b"12345678901234567890";
        let now = 1_111_111_109;
        let step = step_of(now);
        assert_eq!(check(key, "081804", now), Some(step));
        assert_eq!(check(key, "081 804", now), Some(step));
        assert_eq!(check(key, &code(key, step - 1), now), Some(step - 1));
        assert_eq!(check(key, &code(key, step + 1), now), Some(step + 1));
        assert_eq!(check(key, &code(key, step - 2), now), None);
        assert_eq!(check(key, &code(key, step + 2), now), None);
        assert_eq!(check(key, "08180", now), None);
        assert_eq!(check(key, "", now), None);
        assert!(looks_like_code("081 804") && !looks_like_code("abcde-fghij") && !looks_like_code("0818045"));
    }

    #[test]
    fn base32_is_rfc_4648_s() {
        // RFC 4648 section 10, without padding.
        for (bytes, expected) in [
            ("", ""),
            ("f", "MY"),
            ("fo", "MZXQ"),
            ("foo", "MZXW6"),
            ("foob", "MZXW6YQ"),
            ("fooba", "MZXW6YTB"),
            ("foobar", "MZXW6YTBOI"),
        ] {
            assert_eq!(base32(bytes.as_bytes()), expected);
        }
        assert_eq!(grouped(b"foobar"), "MZXW 6YTB OI");
    }

    #[test]
    fn the_link_names_the_account_and_who_it_is_for() {
        assert_eq!(
            uri("prod", "j.smith@x", b"foobar"),
            "otpauth://totp/Ductus%20prod:j.smith%40x?secret=MZXW6YTBOI&issuer=Ductus%20prod&algorithm=SHA1&digits=6&period=30"
        );
    }

    /// A sealed key opens for its account with its key only.
    #[test]
    fn a_sealed_key_opens_for_its_own_account_only() {
        let sealing = crate::secrets::generate_key();
        let key = new_key();
        let sealed = seal(&sealing, 7, &key).unwrap();
        assert_eq!(open(&sealing, 7, &sealed).unwrap(), key);
        assert!(open(&sealing, 8, &sealed).is_err(), "another account's row");
        let other = crate::secrets::generate_key();
        let wrong = open(&other, 7, &sealed).unwrap_err().to_string();
        assert!(wrong.contains("set up under another one"), "{wrong}");
        assert!(open(&sealing, 7, &sealed[..5]).is_err());
    }

    #[test]
    fn recovery_codes_are_compared_without_case_spaces_or_dashes() {
        let (codes, kept) = new_recovery_codes();
        assert_eq!((codes.len(), kept.len()), (RECOVERY_CODES, RECOVERY_CODES));
        let first = &codes[0];
        assert_eq!(first.len(), 29, "{first}");
        assert_eq!(first.matches('-').count(), 5, "{first}");
        assert_eq!(recovery_hash(&first.to_uppercase().replace('-', " ")), kept[0]);
        assert_ne!(recovery_hash("aaaa-aaaa-aaaa-aaaa-aaaa-aaaa"), kept[0]);
        let distinct: std::collections::BTreeSet<_> = codes.iter().collect();
        assert_eq!(distinct.len(), RECOVERY_CODES);
    }
}
