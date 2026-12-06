//! Passwords for local user accounts: hashed with argon2id (the library's defaults are OWASP's
//! minimum: 19 MiB, 2 passes, 1 lane), kept as a self-describing string, and checked against a
//! small policy when one is chosen.

use anyhow::{Result, anyhow};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

/// The shortest password the policy can be set to allow.
pub const MIN_LENGTH_FLOOR: usize = 8;

/// A new hash (`$argon2id$...`) with a random 16-byte salt.
pub fn hash(password: &str) -> Result<String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| anyhow!("the operating system has no random numbers: {e}"))?;
    let hash: PasswordHash =
        Argon2::default().hash_password_with_salt(password.as_bytes(), &salt).map_err(|e| anyhow!("hashing: {e}"))?;
    Ok(hash.to_string())
}

/// A random password for an account nobody will type in by hand (a dev database's first admin):
/// 24 letters and digits, about 120 bits.
pub fn generate() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).expect("OS random number generator");
    // 31 symbols: reject the top of the byte range so every symbol is equally likely.
    let limit = 255 - (256 % ALPHABET.len()) as u8;
    let mut out = String::with_capacity(24);
    let mut extra = [0u8; 1];
    for b in bytes {
        let mut b = b;
        while b > limit {
            getrandom::fill(&mut extra).expect("OS random number generator");
            b = extra[0];
        }
        out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
    }
    out
}

/// [`generate`]d for `username`'s account, and passing the policy for it: a random password can
/// contain the username (about 1 in 1,400 contain `dev`), which the policy refuses, so those are
/// drawn again.
pub fn generate_for(username: &str) -> String {
    let policy = crate::settings::PasswordSettings { min_length: MIN_LENGTH_FLOOR, words: Vec::new() };
    loop {
        let password = generate();
        if check_policy(username, &password, &policy).is_ok() {
            return password;
        }
    }
}

/// Does `password` match `stored` (a string made by [`hash`])? A stored value that can't be read
/// matches nothing.
pub fn verify(password: &str, stored: &str) -> bool {
    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok(),
        Err(_) => false,
    }
}

/// Spend the time a real check takes, for a sign-in that names nobody: otherwise a fast refusal
/// tells a stranger which usernames exist.
pub fn waste_time(password: &str) {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let dummy = DUMMY.get_or_init(|| hash("not-a-real-account").unwrap_or_default());
    let _ = verify(password, dummy);
}

/// The most common passwords from public breaches, lower case: for each minimum length from 8
/// to 16, the 5,000 most used at least that long (ASVS 5.0 6.2.4 asks for 3,000 meeting the
/// policy, 6.2.12 for breached ones). Made by `scripts/dev/common-passwords.sh`.
const COMMON_LIST: &str = include_str!("../data/common-passwords.txt");

/// [`COMMON_LIST`] as a set, made at the first password chosen (a few milliseconds, ~1 MB).
fn common() -> &'static std::collections::HashSet<&'static str> {
    static SET: std::sync::OnceLock<std::collections::HashSet<&'static str>> = std::sync::OnceLock::new();
    SET.get_or_init(|| COMMON_LIST.lines().filter(|l| !l.starts_with("# ") && !l.is_empty()).collect())
}

/// Words anyone guessing a password here tries first (ASVS 5.0 6.1.2): the product, the trade,
/// and the words people make passwords of. `auth.password.words` adds a site's own.
pub const CONTEXT_WORDS: &[&str] = &[
    "ductus",
    "hospital",
    "healthcare",
    "health",
    "clinic",
    "medical",
    "nurse",
    "doctor",
    "patient",
    "hl7",
    "mllp",
    "interface",
    "integration",
    "engine",
    "password",
    "passw0rd",
    "admin",
    "administrator",
    "welcome",
    "changeme",
    "letmein",
    "qwerty",
    "secret",
];

/// What's left of a password once the context words, digits, symbols and spaces are taken out:
/// fewer than this many letters and the password is a guessable word with decoration
/// (`Hospital2026!`), not a password of its own.
const OWN_LETTERS: usize = 4;

/// Why `password` isn't acceptable for `username` under `policy`, in words for the person
/// choosing it.
pub fn check_policy(
    username: &str,
    password: &str,
    policy: &crate::settings::PasswordSettings,
) -> std::result::Result<(), String> {
    let min_length = policy.min_length.max(MIN_LENGTH_FLOOR);
    if password.chars().count() < min_length {
        return Err(format!("use at least {min_length} characters (a few ordinary words together work well)"));
    }
    let lower = password.to_lowercase();
    if !username.is_empty() && lower.contains(&username.to_lowercase()) {
        return Err("the password can't contain the username".into());
    }
    let first = password.chars().next();
    if password.chars().skip(1).all(|c| Some(c) == first) {
        return Err("the password can't be one character repeated".into());
    }
    if common().contains(lower.as_str()) {
        return Err(
            "that password is one of the most common ones (it's on lists of breached passwords): pick another".into()
        );
    }
    let words = policy.words.iter().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty());
    let mut rest = lower.clone();
    let mut found = None;
    // Longest first, so `healthcare` goes whole before `health` takes part of it.
    let mut all: Vec<String> = CONTEXT_WORDS.iter().map(|w| w.to_string()).chain(words).collect();
    all.sort_by_key(|w| std::cmp::Reverse(w.len()));
    for word in &all {
        if rest.contains(word.as_str()) {
            rest = rest.replace(word.as_str(), "");
            found.get_or_insert(word.clone());
        }
    }
    if let Some(word) = found
        && rest.chars().filter(|c| c.is_alphabetic()).count() < OWN_LETTERS
    {
        return Err(format!("the password is mostly `{word}`, a word anyone would try here: add words of your own"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_checks_against_its_hash_only() {
        let stored = hash("correct horse battery").unwrap();
        assert!(stored.starts_with("$argon2id$"), "{stored}");
        assert!(verify("correct horse battery", &stored));
        assert!(!verify("correct horse batterx", &stored));
        assert!(!verify("correct horse battery", "not a hash"));
        assert_ne!(stored, hash("correct horse battery").unwrap(), "each hash has its own salt");
    }

    /// Accounts keep the hash they were given: one made by an older argon2 (0.5.3, 0.9.4.3's
    /// upgrade to 0.6) must still verify after the library moves, or everyone is locked out.
    #[test]
    fn a_hash_from_an_older_library_still_verifies() {
        const ARGON2_0_5_3: &str =
            "$argon2id$v=19$m=19456,t=2,p=1$+Og9PxbeovZnMAGbcS0F/Q$qBURIf9NlArsbz8mIPF5zfwt3njhfxPAMoh+9PQlgk4";
        assert!(verify("tulip river lantern", ARGON2_0_5_3));
        assert!(!verify("tulip river lanterns", ARGON2_0_5_3));
        // New hashes keep the same algorithm and cost, so old and new accounts sign in alike.
        let new = hash("tulip river lantern").unwrap();
        assert!(new.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{new}");
    }

    use crate::settings::PasswordSettings;

    fn policy(min_length: usize) -> PasswordSettings {
        PasswordSettings { min_length, words: Vec::new() }
    }

    #[test]
    fn generated_passwords_pass_the_policy_and_differ() {
        let (a, b) = (generate_for("dev"), generate_for("dev"));
        assert_eq!((a.len(), b.len()), (24, 24));
        assert_ne!(a, b);
        assert!(check_policy("dev", &a, &policy(12)).is_ok());
        // A plain `generate()` contains a short username now and then (CI, 2026-12-03: one held
        // `dev`); with a two-letter one about 1 in 40 does, so these draw again often.
        for _ in 0..400 {
            assert!(check_policy("ab", &generate_for("ab"), &policy(12)).is_ok());
        }
    }

    #[test]
    fn the_policy_explains_itself() {
        let ok = |u, p| check_policy(u, p, &policy(12));
        assert!(ok("anna", "tulip river lantern").is_ok());
        assert!(ok("anna", "short").unwrap_err().contains("at least 12"));
        assert!(ok("anna", "xxANNAxxxxxxxxxx").unwrap_err().contains("username"));
        assert!(ok("anna", "aaaaaaaaaaaaaa").unwrap_err().contains("repeated"));
        assert!(ok("anna", "Password12345").unwrap_err().contains("common"));
        assert!(check_policy("anna", "1234567", &policy(4)).unwrap_err().contains("at least 8"), "the floor holds");
    }

    /// ASVS 5.0 6.2.4: at least the 3,000 most common passwords that meet the policy, whatever
    /// minimum a site sets (8 to 16), are refused.
    #[test]
    fn the_common_list_covers_every_minimum_length() {
        for n in 8..=16 {
            let meeting = common().iter().filter(|p| p.chars().count() >= n).count();
            assert!(meeting >= 5000, "{meeting} common passwords of {n} characters or more");
        }
        // Breached ones the old 15-word list didn't have, at the default minimum.
        for p in ["1qaz2wsx3edc4rfv", "qwertyuiopasdfgh", "123qweasdzxc"] {
            assert!(check_policy("anna", p, &policy(12)).unwrap_err().contains("common"), "{p}");
        }
        assert!(!COMMON_LIST.lines().skip(2).any(|l| l.starts_with("# ")), "a password reads as a comment");
    }

    /// ASVS 5.0 6.1.2 and 6.2.11: a guessable word dressed up with digits and symbols is refused;
    /// the same word among words of one's own is not.
    #[test]
    fn a_context_word_with_decoration_is_refused() {
        let site = PasswordSettings { min_length: 12, words: vec!["StMarys".into()] };
        let refused = |p| check_policy("anna", p, &site).unwrap_err();
        assert!(refused("Ductus2026!!").contains("`ductus`"));
        assert!(refused("Healthcare#2026").contains("`healthcare`"), "the longest word is named");
        assert!(refused("stmarys-2026-01").contains("`stmarys`"), "a site's own word, any case");
        assert!(refused("HL7 interface 1").contains("anyone would try"));
        assert!(check_policy("anna", "ductus tulip lantern", &site).is_ok());
        assert!(check_policy("anna", "stmarys river otter", &site).is_ok());
    }
}
