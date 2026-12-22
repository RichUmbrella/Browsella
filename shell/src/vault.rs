// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved passwords, encrypted at rest.
//!
//! `passwords.vault` = MAGIC, a 12-byte random nonce, then AES-256-GCM (aws-lc-rs) over the JSON
//! of `Contents`, with MAGIC as associated data. The 32-byte random key lives in the desktop's
//! Secret Service keyring (KWallet, GNOME Keyring), reached through `secret-tool`, never on disk.
//! Without a keyring, passwords are kept for this session only: nothing is written in plain text.
//! Protects against a copied disk, backup or profile folder. Does not protect against
//! malware running as the user while the keyring is unlocked. Memory clearing is partial.
use aws_lc_rs::{aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN}, rand::{SecureRandom, SystemRandom}};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Mutex};

use super::session::StoredPassword;

const MAGIC: &[u8] = b"BROWSELLA-VAULT-1\n";
const FILE: &str = "passwords.vault";
const ENTRY: &str = "passwords.vault.entry";
const LEGACY: &str = "passwords.json";

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq, Debug)]
pub struct Contents {
    #[serde(default)]
    pub logins: Vec<StoredPassword>,
    /// Origins where the user chose "Never for this site".
    #[serde(default)]
    pub never: Vec<String>,
}

/// Where saves go.
pub enum Store {
    /// Encrypted in the profile, key in the keyring.
    Sealed { path: PathBuf, key: LessSafeKey },
    /// No keyring (or it refused): kept in memory until Browsella closes.
    SessionOnly { reason: &'static str },
}

impl Store {
    pub fn label(&self) -> &'static str {
        match self { Store::Sealed { .. } => "keyring", Store::SessionOnly { reason } => reason }
    }

    pub fn save(&self, contents: &Contents) -> std::io::Result<()> {
        let Store::Sealed { path, key } = self else { return Ok(()) };
        write_atomic(path, &seal(key, contents)?)
    }
}

fn seal(key: &LessSafeKey, contents: &Contents) -> std::io::Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(|_| std::io::Error::other("no randomness"))?;
    let mut data = serde_json::to_vec(contents)?;
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(MAGIC), &mut data)
        .map_err(|_| std::io::Error::other("encryption failed"))?;
    Ok([MAGIC, &nonce, &data].concat())
}

fn open(key: &LessSafeKey, bytes: &[u8]) -> Option<Contents> {
    let rest = bytes.strip_prefix(MAGIC)?;
    if rest.len() < NONCE_LEN { return None; }
    let (nonce, sealed) = rest.split_at(NONCE_LEN);
    let mut data = sealed.to_vec();
    let plain = key.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::from(MAGIC), &mut data).ok()?;
    let contents = serde_json::from_slice(plain).ok();
    plain.fill(0);
    contents
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() { let _ = std::fs::remove_file(&temporary); }
    result
}

fn key_from(raw: &[u8]) -> Option<LessSafeKey> { Some(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, raw).ok()?)) }

/// The keyring entry's name for this profile (a hash: no folder names in the keyring).
/// A vault started over gets a new name (`ENTRY`), so the old vault's key is never replaced.
fn keyring_id(profile: &Path) -> String { entry_id(profile, &std::fs::read(profile.join(ENTRY)).unwrap_or_default()) }

fn entry_id(profile: &Path, entry: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest([profile.as_os_str().as_encoded_bytes(), entry].concat()).iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// Long enough to answer an unlock prompt. A keyring that never answers (no prompter on the bus)
/// must not leave secret-tool running after Browsella closes.
pub(super) const KEYRING_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// `child`'s output once it exits, or `None` (and the child stopped) after `KEYRING_WAIT`.
pub(super) fn finish(mut child: std::process::Child, wait: std::time::Duration) -> Option<std::process::Output> {
    let until = std::time::Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(100)),
            _ => { let _ = child.kill(); let _ = child.wait(); return None; }
        }
    }
}

/// secret-tool can wait minutes for a keyring prompt: it must not outlive Browsella (seen left behind).
fn keyring_command() -> Command {
    use std::os::unix::process::CommandExt;
    unsafe extern "C" { fn prctl(option: i32, ...) -> i32; } // as in file_picker.rs (kdialog does the same)
    const PR_SET_PDEATHSIG: i32 = 1;
    let mut cmd = crate::command("secret-tool");
    // Safety: one async-signal-safe system call. The spawning thread waits for the child in `finish`,
    // so its exit (which sends the signal) means Browsella is going.
    unsafe { cmd.pre_exec(|| { prctl(PR_SET_PDEATHSIG, 15usize); Ok(()) }); }
    cmd
}

fn keyring_lookup(id: &str) -> Option<Vec<u8>> {
    let child = keyring_command().args(["lookup", "application", "browsella", "vault", id])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let output = finish(child, KEYRING_WAIT)?;
    if !output.status.success() { return None; }
    let text = String::from_utf8(output.stdout).ok()?;
    let raw = hex_decode(text.trim())?;
    (raw.len() == 32).then_some(raw)
}

fn keyring_store(id: &str, raw: &[u8]) -> bool {
    let Ok(mut child) = keyring_command().args(["store", "--label=Browsella saved passwords", "application", "browsella", "vault", id])
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let written = child.stdin.take().is_some_and(|mut stdin| stdin.write_all(hex.as_bytes()).is_ok());
    finish(child, KEYRING_WAIT).is_some_and(|output| output.status.success()) && written
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 { return None; }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// Moves the vault file to a free `.bad` name beside it and returns that name.
fn set_aside(profile: &Path) -> Option<PathBuf> {
    let kept = (0..100).map(|n| profile.join(format!("passwords.vault.bad{}", if n == 0 { String::new() } else { n.to_string() }))).find(|to| !to.exists())?;
    std::fs::rename(profile.join(FILE), &kept).ok().map(|()| kept)
}

/// A new random key, stored in the keyring under `id` and read back: one that drops entries must not lock passwords away.
fn new_key(id: &str) -> Option<LessSafeKey> {
    let mut raw = [0u8; 32];
    let made = SystemRandom::new().fill(&mut raw).is_ok() && keyring_store(id, &raw) && keyring_lookup(id).is_some_and(|back| back == raw);
    let key = key_from(&raw).filter(|_| made);
    raw.fill(0);
    key
}

/// Starts a new vault under a new keyring entry, keeping the old file and its key.
/// The slow part (the keyring) comes first, and stopping at any later point leaves
/// a vault that the next start sets aside itself.
fn start_over(profile: &Path, new_key: impl Fn(&str) -> Option<LessSafeKey>) -> Option<Store> {
    let mut name = [0u8; 16];
    SystemRandom::new().fill(&mut name).ok()?;
    let key = new_key(&entry_id(profile, &name))?;
    let entry = profile.join(ENTRY);
    let before = std::fs::read(&entry).ok();
    write_atomic(&entry, &name).ok()?;
    let Some(kept) = set_aside(profile) else {
        let _ = match before { Some(name) => write_atomic(&entry, &name), None => std::fs::remove_file(&entry) };
        return None;
    };
    if let Some(name) = before { let _ = write_atomic(&PathBuf::from(format!("{}.entry", kept.display())), &name); }
    Some(Store::Sealed { path: profile.join(FILE), key })
}

/// Opens (or creates) the profile's vault. Can wait on a keyring unlock prompt: run off the UI thread.
pub fn load(profile: &Path) -> (Contents, Store) {
    let path = profile.join(FILE);
    let legacy = profile.join(LEGACY);
    let id = keyring_id(profile);
    let existing = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        // There, but unreadable right now: never start a new one over it.
        Err(_) => return (Contents::default(), Store::SessionOnly { reason: "keyring-locked" }),
    };
    let (mut contents, store) = match (existing, keyring_lookup(&id).and_then(|raw| key_from(&raw))) {
        (Some(bytes), Some(key)) => match open(&key, &bytes) {
            Some(contents) => (contents, Store::Sealed { path: path.clone(), key }),
            None => {
                // Damaged, or a key from elsewhere: keep the file (and any kept before), start again beside it.
                if set_aside(profile).is_some() { (Contents::default(), Store::Sealed { path: path.clone(), key }) }
                else { (Contents::default(), Store::SessionOnly { reason: "keyring-locked" }) }
            }
        },
        // The vault is there but its key isn't reachable (locked or no keyring): never overwrite it.
        (Some(_), None) => (Contents::default(), Store::SessionOnly { reason: "keyring-locked" }),
        (None, Some(key)) => (Contents::default(), Store::Sealed { path: path.clone(), key }),
        (None, None) => {
            (Contents::default(), new_key(&id).map_or(Store::SessionOnly { reason: "no-keyring" }, |key| Store::Sealed { path: path.clone(), key }))
        }
    };
    // Plain-text logins from older versions: move them in, check, then delete the old file.
    let old = super::session::load_passwords(&legacy);
    if !old.is_empty() {
        merge(&mut contents.logins, old);
        if let Store::Sealed { key, .. } = &store {
            let sealed = store.save(&contents).is_ok()
                && std::fs::read(&path).ok().and_then(|bytes| open(key, &bytes)).is_some_and(|back| back == contents);
            if sealed { let _ = std::fs::remove_file(&legacy); }
        }
    }
    (contents, store)
}

/// Adds `incoming`, replacing the password of an existing origin + username. Returns how many changed.
pub fn merge(logins: &mut Vec<StoredPassword>, incoming: Vec<StoredPassword>) -> usize {
    let mut changed = 0;
    for entry in incoming {
        if let Some(existing) = logins.iter_mut().find(|p| p.origin == entry.origin && p.username == entry.username) {
            if existing.password != entry.password { existing.password = entry.password; changed += 1; }
        } else if logins.len() < 2000 {
            logins.push(entry);
            changed += 1;
        }
    }
    changed
}

static LOADED: Mutex<Option<(Contents, Store)>> = Mutex::new(None);

/// Starts opening the vault in the background; `take_loaded` hands it over when ready.
pub fn start(profile: PathBuf) {
    std::thread::spawn(move || {
        let loaded = load(&profile);
        if let Ok(mut slot) = LOADED.lock() { *slot = Some(loaded); }
        super::changed();
    });
}

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
static BUSY: AtomicBool = AtomicBool::new(false);

/// A `reopen` is still waiting for the keyring, or its answer hasn't been taken yet.
pub fn busy() -> bool { BUSY.load(SeqCst) || LOADED.lock().is_ok_and(|slot| slot.is_some()) }

/// Tries the keyring again in the background, once at a time; `fresh` starts over if the vault still can't be opened.
pub fn reopen(profile: PathBuf, fresh: bool) {
    if BUSY.swap(true, SeqCst) { return; }
    std::thread::spawn(move || {
        let mut loaded = load(&profile);
        if fresh && matches!(loaded.1, Store::SessionOnly { .. }) && profile.join(FILE).exists() {
            if let Some(store) = start_over(&profile, new_key) {
                if let Err(error) = store.save(&loaded.0) { eprintln!("Unable to save passwords: {error}"); }
                loaded.1 = store;
            }
        }
        if let Ok(mut slot) = LOADED.lock() { *slot = Some(loaded); }
        BUSY.store(false, SeqCst);
        super::changed();
    });
}

pub fn take_loaded() -> Option<(Contents, Store)> { LOADED.lock().ok()?.take() }

#[cfg(test)]
mod tests {
    #[test]
    fn stops_a_keyring_helper_that_never_answers() {
        let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let started = std::time::Instant::now();
        assert!(super::finish(child, std::time::Duration::from_millis(300)).is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    use super::*;

    fn login(origin: &str, user: &str, password: &str) -> StoredPassword {
        StoredPassword { origin: origin.into(), username: user.into(), password: password.into() }
    }

    #[test]
    fn sealed_vault_round_trips_and_rejects_tampering() {
        let key = key_from(&[7u8; 32]).unwrap();
        let contents = Contents { logins: vec![login("https://a.test", "me", "hunter2")], never: vec!["https://b.test".into()] };
        let mut bytes = seal(&key, &contents).unwrap();
        assert!(!bytes.windows(7).any(|w| w == b"hunter2"), "password must not appear in the file");
        assert_eq!(open(&key, &bytes), Some(contents));
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert_eq!(open(&key, &bytes), None);
        assert_eq!(open(&key_from(&[8u8; 32]).unwrap(), &seal(&key, &Contents::default()).unwrap()), None);
    }

    #[test]
    fn starting_over_keeps_the_old_vault_and_its_key() {
        let dir = std::env::temp_dir().join(format!("browsella-vault-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), b"old").unwrap();
        let id = keyring_id(&dir);
        // The keyring refuses: everything is as it was.
        assert!(start_over(&dir, |_| None).is_none());
        assert_eq!((std::fs::read(dir.join(FILE)).unwrap(), keyring_id(&dir)), (b"old".to_vec(), id.clone()));
        let made = start_over(&dir, |_| key_from(&[1u8; 32]));
        assert!(made.is_some());
        assert_eq!(std::fs::read(dir.join("passwords.vault.bad")).unwrap(), b"old");
        assert_ne!(keyring_id(&dir), id);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn merge_updates_passwords_and_keeps_others() {
        let mut logins = vec![login("https://a.test", "me", "old")];
        assert_eq!(merge(&mut logins, vec![login("https://a.test", "me", "new"), login("https://a.test", "you", "x")]), 2);
        assert_eq!(logins[0].password, "new");
        assert_eq!(logins.len(), 2);
        assert_eq!(merge(&mut logins, vec![login("https://a.test", "me", "new")]), 0);
    }
}
