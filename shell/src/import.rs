// SPDX-License-Identifier: GPL-3.0-or-later
//! Bringing bookmarks, history, logins and cookies over from other browsers.
use super::*;

#[derive(Clone)]
pub(super) struct ImportSource {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) dir: PathBuf,
    pub(super) firefox: bool,
    pub(super) bookmarks: bool,
    pub(super) history: bool,
}

/// Locally installed browsers whose bookmarks/history can be imported.
/// Detected by profile directories under the config home that contain a
/// `Bookmarks`/`History` file (Chromium family) or `places.sqlite`
/// (Firefox). Recomputed per state build; paths are never sent to the UI.
pub(super) fn import_sources() -> Vec<ImportSource> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let mut sources = Vec::new();
    for (id, label, rel) in [
        ("google-chrome", "Google Chrome", "google-chrome"),
        ("google-chrome-beta", "Google Chrome Beta", "google-chrome-beta"),
        ("chromium", "Chromium", "chromium"),
        ("brave", "Brave", "BraveSoftware/Brave-Browser"),
        ("edge", "Microsoft Edge", "microsoft-edge"),
        ("vivaldi", "Vivaldi", "vivaldi"),
        ("helium", "Helium", "net.imput.helium"),
        ("opera", "Opera", "opera"),
        ("google-chrome-flatpak", "Google Chrome (Flatpak)", "../.var/app/com.google.Chrome/config/google-chrome"),
        ("chromium-flatpak", "Chromium (Flatpak)", "../.var/app/org.chromium.Chromium/config/chromium"),
        ("brave-flatpak", "Brave (Flatpak)", "../.var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser"),
        ("edge-flatpak", "Microsoft Edge (Flatpak)", "../.var/app/com.microsoft.Edge/config/microsoft-edge"),
        ("vivaldi-flatpak", "Vivaldi (Flatpak)", "../.var/app/com.vivaldi.Vivaldi/config/vivaldi"),
    ] {
        let root = match rel.strip_prefix("../") { Some(rel) => home.join(rel), None => config.join(rel) };
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() { continue; }
            let bookmarks = path.join("Bookmarks").is_file();
            let history = path.join("History").is_file();
            if !bookmarks && !history { continue; }
            let name = entry.file_name().to_string_lossy().into_owned();
            sources.push(ImportSource {
                id: format!("{id}:{name}"),
                label: format!("{label} — {name}"),
                dir: path, firefox: false, bookmarks, history,
            });
        }
    }
    for (id, label, root) in [
        ("firefox", "Firefox", home.join(".mozilla/firefox")),
        ("firefox-config", "Firefox", config.join("mozilla/firefox")), // newer installs
        ("firefox-flatpak", "Firefox (Flatpak)", home.join(".var/app/org.mozilla.firefox/.mozilla/firefox")),
        ("firefox-snap", "Firefox (Snap)", home.join("snap/firefox/common/.mozilla/firefox")),
    ] {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("places.sqlite").is_file() {
                let name = entry.file_name().to_string_lossy().into_owned();
                sources.push(ImportSource {
                    id: format!("{id}:{name}"),
                    label: format!("{label} — {name}"),
                    dir: path, firefox: true, bookmarks: true, history: true,
                });
            }
        }
    }
    sources.sort_by(|a, b| a.label.cmp(&b.label));
    sources
}

pub(super) fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst.join(entry.file_name()))?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), dst.join(entry.file_name()))?;
        }
    }
    Ok(())
}

pub(super) fn imported_cookie_domain(host: &str) -> &str {
    if host.starts_with('.') { host } else { "" }
}

pub(super) fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.len() % 2 != 0 { return None; }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        out.push((val(pair[0])? << 4) | val(pair[1])?);
    }
    Some(out)
}

/// Chromium-family os_crypt key on Linux: PBKDF2-HMAC-SHA1(password,
/// "saltysalt", 1) -> AES-128 key; the password comes from the desktop
/// keyring (libsecret/kwallet) or the "peanuts" fallback.
pub(super) fn chromium_os_crypt_key(password: &str) -> [u8; 16] {
    use sha1::Digest;
    fn hmac_sha1(key: &[u8], parts: &[&[u8]]) -> [u8; 20] {
        let mut k = [0u8; 64];
        if key.len() > 64 {
            k[..20].copy_from_slice(&sha1::Sha1::digest(key));
        } else {
            k[..key.len()].copy_from_slice(key);
        }
        let mut inner = sha1::Sha1::new();
        inner.update(k.iter().map(|b| b ^ 0x36).collect::<Vec<u8>>());
        for part in parts { inner.update(part); }
        let inner_hash = inner.finalize();
        let mut outer = sha1::Sha1::new();
        outer.update(k.iter().map(|b| b ^ 0x5c).collect::<Vec<u8>>());
        outer.update(inner_hash);
        outer.finalize().into()
    }
    // PBKDF2-HMAC-SHA1, 1 iteration, dklen 16: one block suffices.
    let block = hmac_sha1(password.as_bytes(), &[b"saltysalt", &1u32.to_be_bytes()]);
    let mut key = [0u8; 16];
    key.copy_from_slice(&block[..16]);
    key
}

pub(super) fn chromium_decrypt_blob(key: &[u8; 16], blob: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let data = if blob.starts_with(b"v10") || blob.starts_with(b"v11") { &blob[3..] } else { blob };
    if data.is_empty() || data.len() % 16 != 0 { return None; }
    let mut buf = data.to_vec();
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), &[b' '; 16].into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf).ok()?;
    Some(plain.to_vec())
}

pub(super) fn chromium_decrypt_bytes(keys: &[[u8; 16]], hex_blob: &str) -> Option<Vec<u8>> {
    let blob = hex_decode(hex_blob)?;
    if blob.starts_with(b"v10") || blob.starts_with(b"v11") {
        for key in keys {
            if let Some(bytes) = chromium_decrypt_blob(key, &blob) {
                return Some(bytes);
            }
        }
        None
    } else {
        Some(blob)
    }
}

pub(super) fn chromium_decrypt_to_string(keys: &[[u8; 16]], hex_blob: &str) -> Option<String> {
    let bytes = chromium_decrypt_bytes(keys, hex_blob)?;
    String::from_utf8(bytes).ok().filter(|s| !s.is_empty() && !s.contains('\0'))
}

/// Cookie values carry a SHA256(host_key) integrity prefix before the
/// value (modern Chromium); legacy rows are the raw value.
pub(super) fn chromium_decrypt_cookie_value(keys: &[[u8; 16]], hex_blob: &str, host: &str) -> Option<String> {
    use sha2::Digest;
    let blob = hex_decode(hex_blob)?;
    let prefixed = blob.starts_with(b"v10") || blob.starts_with(b"v11");
    if !prefixed {
        return String::from_utf8(blob).ok().filter(|s| !s.is_empty() && !s.contains('\0'));
    }
    let expect = sha2::Sha256::digest(host.as_bytes());
    for key in keys {
        if let Some(bytes) = chromium_decrypt_blob(key, &blob) {
            let value_bytes: &[u8] = if bytes.len() > 32 && bytes[..32] == expect[..] {
                &bytes[32..]
            } else {
                &bytes[..]
            };
            if let Ok(s) = String::from_utf8(value_bytes.to_vec()) {
                if !s.contains('\0') { return Some(s); }
            }
        }
    }
    None
}

/// Candidate os_crypt keys: Secret Service (per-browser application names),
/// KWallet Safe Storage folders, then the "peanuts" fallback.
/// Waits for the keyring, which may ask for its password first: never on the UI thread.
fn chromium_secret_keys() -> Vec<[u8; 16]> {
    let mut passwords: Vec<String> = Vec::new();
    // None: it never answered, so the next question would hang as well.
    let mut ask = |program: &str, args: &[&str]| -> Option<()> {
        let Ok(child) = crate::command(program).args(args).stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn() else { return Some(()) };
        let out = vault::finish(child, vault::KEYRING_WAIT)?;
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout);
            let raw = raw.trim();
            let s = raw.strip_prefix("Password:").map_or(raw, str::trim).to_owned();
            if !s.is_empty() && !passwords.contains(&s) { passwords.push(s); }
        }
        Some(())
    };
    let _ = ["chrome", "chromium", "brave", "Brave", "google-chrome"].iter().try_for_each(|app| ask("secret-tool", &["lookup", "application", app]));
    // KWallet layout used by Chromium-family builds: folder "<App> Keys",
    // entry "<App> Safe Storage" (kwallet-query may prompt to unlock).
    let _ = ["Chrome", "Chromium", "Brave"].iter()
        .try_for_each(|app| ask("kwallet-query", &["-r", &format!("{app} Safe Storage"), "-f", &format!("{app} Keys"), "kdewallet"]));
    if !passwords.iter().any(|p| p == "peanuts") { passwords.push("peanuts".to_owned()); }
    passwords.iter().map(|p| chromium_os_crypt_key(p)).collect()
}

wrap_task! {
    // The keys are known (or not needed): the import itself, on the UI thread.
    struct ImportNow { source: ImportSource, cookies: bool, passwords: bool, keys: Vec<[u8; 16]> }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow_mut(|slot| {
                let Some(shell) = slot.as_mut() else { return };
                if shell.import_browser(&self.source, self.cookies, self.passwords, &self.keys).is_none() {
                    shell.import_result = Some(format!("Couldn't import from {}.", self.source.label));
                }
            });
            changed();
        }
    }
}

pub(super) fn sqlite_json(db: &std::path::Path, sql: &str) -> Vec<serde_json::Value> {
    let Ok(output) = crate::command("sqlite3").args(["-json", &db.to_string_lossy(), sql]).output() else { return Vec::new() };
    serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).unwrap_or_default()
}

/// Copy a (possibly WAL-mode) sqlite db + sidecars into tmpdir as `to`.
pub(super) fn copy_sqlite(src_file: &std::path::Path, tmpdir: &std::path::Path, to: &str) -> Option<PathBuf> {
    if !src_file.is_file() { return None; }
    let _ = std::fs::copy(src_file, tmpdir.join(to)).ok()?;
    if let Some(name) = src_file.file_name().and_then(|n| n.to_str()) {
        for suffix in ["-wal", "-shm"] {
            let side = src_file.with_file_name(format!("{name}{suffix}"));
            if side.is_file() { let _ = std::fs::copy(&side, tmpdir.join(format!("{to}{suffix}"))); }
        }
    }
    Some(tmpdir.join(to))
}

pub(super) fn normalize_origin(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok().or_else(|| Url::parse(&format!("https://{raw}")).ok())?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() { return None; }
    Some(url.origin().ascii_serialization())
}

impl Shell {
    /// Import bookmarks + history from another locally installed browser.
    /// Chromium-family profiles contribute their `Bookmarks` JSON and
    /// `History` sqlite; Firefox profiles their `places.sqlite`. Databases
    /// are copied to a temp dir first (the originals may be locked by the
    /// running browser) and read with the system sqlite3 CLI. Passwords and
    /// cookies are never read.
    pub(super) fn merge_passwords(&mut self, incoming: Vec<session::StoredPassword>) -> usize {
        if !passwords::on() { return 0; }
        let added = vault::merge(&mut self.passwords, incoming);
        if added > 0 { self.save_vault(); }
        added
    }

    pub(super) fn import_chromium_passwords(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path, keys: &[[u8; 16]]) -> usize {
        let Some(db) = copy_sqlite(&dir.join("Login Data"), tmpdir, "logins-db") else { return 0 };
        let rows = sqlite_json(&db, "SELECT origin_url, username_value, hex(password_value) AS pw FROM logins WHERE username_value != '' AND password_value IS NOT NULL LIMIT 2000");
        let mut incoming = Vec::new();
        for row in rows {
            let (Some(origin_raw), Some(username), Some(pw_hex)) = (
                row.get("origin_url").and_then(|v| v.as_str()),
                row.get("username_value").and_then(|v| v.as_str()),
                row.get("pw").and_then(|v| v.as_str()),
            ) else { continue };
            let Some(origin) = normalize_origin(origin_raw) else { continue };
            let Some(password) = chromium_decrypt_to_string(keys, pw_hex) else { continue };
            if username.is_empty() || password.is_empty() { continue; }
            incoming.push(session::StoredPassword {
                origin,
                username: username.chars().take(512).collect(),
                password: password.chars().take(1024).collect(),
            });
        }
        self.merge_passwords(incoming)
    }

    /// `same_site` uses Chromium's column values (-1 unspecified, 0 none, 1 lax, 2 strict).
    pub(super) fn set_imported_cookie(&self, manager: &CookieManager, host: &str, name: &str, value: &str, path: &str, secure: bool, httponly: bool, expires_basetime: i64, same_site: i64) -> bool {
        let url = format!("{}://{}{}", if secure { "https" } else { "http" }, host.trim_start_matches('.'), if path.is_empty() { "/" } else { path });
        let cookie = Cookie {
            size: std::mem::size_of::<Cookie>(),
            name: name.into(), value: value.into(), domain: imported_cookie_domain(host).into(), path: path.into(),
            secure: secure as i32, httponly: httponly as i32,
            creation: Basetime { val: 0 }, last_access: Basetime { val: 0 },
            has_expires: (expires_basetime > 0) as i32, expires: Basetime { val: expires_basetime },
            same_site: match same_site { 0 if secure => CookieSameSite::NO_RESTRICTION, 1 => CookieSameSite::LAX_MODE, 2 => CookieSameSite::STRICT_MODE, _ => CookieSameSite::UNSPECIFIED },
            priority: CookiePriority::MEDIUM,
        };
        manager.set_cookie(Some(&url.as_str().into()), Some(&cookie), None) != 0
    }

    pub(super) fn import_chromium_cookies(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path, keys: &[[u8; 16]]) -> usize {
        let src_db = [dir.join("Network/Cookies"), dir.join("Cookies")].into_iter().find(|p| p.is_file());
        let Some(src_db) = src_db else { return 0 };
        let Some(db) = copy_sqlite(&src_db, tmpdir, "cookies-db") else { return 0 };
        let now_chrome = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros() as i64).unwrap_or(0) + 11_644_473_600_000_000;
        let rows = sqlite_json(&db, &format!("SELECT host_key, name, hex(encrypted_value) AS enc, value, path, expires_utc, is_secure, is_httponly, samesite FROM cookies WHERE top_frame_site_key = '' AND (expires_utc <= 0 OR expires_utc > {now_chrome}) LIMIT 5000"));
        let Some(manager) = cookie_manager_get_global_manager(None) else { return 0 };
        let mut added = 0;
        for row in rows {
            let host = row.get("host_key").and_then(|v| v.as_str()).unwrap_or("");
            let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if host.is_empty() || name.is_empty() { continue; }
            let enc = row.get("enc").and_then(|v| v.as_str()).unwrap_or("");
            let value = if !enc.is_empty() {
                chromium_decrypt_cookie_value(keys, enc, host)
            } else {
                row.get("value").and_then(|v| v.as_str()).map(|s| s.to_owned())
            };
            let Some(value) = value else { continue };
            let path = row.get("path").and_then(|v| v.as_str()).unwrap_or("/");
            let secure = row.get("is_secure").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let httponly = row.get("is_httponly").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let expires = row.get("expires_utc").and_then(|v| v.as_i64()).unwrap_or(0);
            let same_site = row.get("samesite").and_then(|v| v.as_i64()).unwrap_or(-1);
            if self.set_imported_cookie(&manager, host, name, &value, path, secure, httponly, expires, same_site) { added += 1; }
        }
        if added > 0 { manager.flush_store(None); }
        added
    }

    pub(super) fn import_firefox_cookies(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path) -> usize {
        let Some(db) = copy_sqlite(&dir.join("cookies.sqlite"), tmpdir, "moz-cookies-db") else { return 0 };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        // `expiry` is in milliseconds since Firefox 142. Containers' and one embedding site's cookies stay behind: here they would count everywhere.
        let rows = sqlite_json(&db, &format!("SELECT name, value, host, path, iif(expiry > 100000000000, expiry / 1000, expiry) AS until, isSecure, isHttpOnly, sameSite FROM moz_cookies WHERE originAttributes = '' AND (expiry < 0 OR until > {now}) LIMIT 5000"));
        let Some(manager) = cookie_manager_get_global_manager(None) else { return 0 };
        let mut added = 0;
        for row in rows {
            let (Some(name), Some(value), Some(host)) = (
                row.get("name").and_then(|v| v.as_str()),
                row.get("value").and_then(|v| v.as_str()),
                row.get("host").and_then(|v| v.as_str()),
            ) else { continue };
            if name.is_empty() || host.is_empty() { continue; }
            let path = row.get("path").and_then(|v| v.as_str()).unwrap_or("/");
            let secure = row.get("isSecure").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let httponly = row.get("isHttpOnly").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let expiry = row.get("until").and_then(|v| v.as_i64()).unwrap_or(0);
            let basetime = if expiry > 0 { (expiry + 11_644_473_600) * 1_000_000 } else { 0 };
            // Firefox: 1 lax, 2 strict; 0 also means "not set", so leave it unspecified.
            let same_site = row.get("sameSite").and_then(|v| v.as_i64()).filter(|v| *v == 1 || *v == 2).unwrap_or(-1);
            if self.set_imported_cookie(&manager, host, name, value, path, secure, httponly, basetime, same_site) { added += 1; }
        }
        if added > 0 { manager.flush_store(None); }
        added
    }

    pub(super) fn import_firefox_passwords(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path) -> usize {
        let ffdir = tmpdir.join("ff");
        if std::fs::create_dir_all(&ffdir).is_err() { return 0; }
        for file in ["key4.db", "cert9.db", "pkcs11.txt", "logins.json"] {
            let src = dir.join(file);
            if src.is_file() { let _ = std::fs::copy(&src, ffdir.join(file)); }
        }
        if !ffdir.join("key4.db").is_file() || !ffdir.join("logins.json").is_file() { return 0; }
        let script = r#"
import ctypes, json, sys, base64
src, logins_path = sys.argv[1], sys.argv[2]
try:
    nss = ctypes.CDLL("libnss3.so")
except OSError:
    sys.exit(4)
class SECItem(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint), ("data", ctypes.POINTER(ctypes.c_ubyte)), ("len", ctypes.c_uint)]
nss.NSS_Init.argtypes = [ctypes.c_char_p]
nss.NSS_Init.restype = ctypes.c_int
nss.PK11SDR_Decrypt.argtypes = [ctypes.POINTER(SECItem), ctypes.POINTER(SECItem), ctypes.c_void_p]
nss.PK11SDR_Decrypt.restype = ctypes.c_int
if nss.NSS_Init(src.encode()) != 0:
    sys.exit(3)
with open(logins_path) as f:
    data = json.load(f)
out = []
for e in data.get("logins", []):
    vals = []
    ok = True
    for field in ("encryptedUsername", "encryptedPassword"):
        raw = base64.b64decode(e[field])
        buf = (ctypes.c_ubyte * len(raw)).from_buffer_copy(raw)
        item_in = SECItem(0, buf, len(raw))
        item_out = SECItem()
        if nss.PK11SDR_Decrypt(ctypes.byref(item_in), ctypes.byref(item_out), None) != 0:
            ok = False
            break
        vals.append(ctypes.string_at(item_out.data, item_out.len).decode("utf-8", "replace"))
    if ok:
        out.append([e.get("hostname", ""), vals[0], vals[1]])
sys.stdout.write(json.dumps(out))
"#;
        let Ok(output) = crate::command("python3")
            .args(["-I", "-c", script, &ffdir.to_string_lossy(), &ffdir.join("logins.json").to_string_lossy()])
            .output() else { return 0 };
        if !output.status.success() { return 0; }
        let Ok(rows) = serde_json::from_slice::<Vec<Vec<String>>>(&output.stdout) else { return 0 };
        let mut incoming = Vec::new();
        for row in rows {
            if row.len() != 3 { continue; }
            let Some(origin) = normalize_origin(&row[0]) else { continue };
            if row[1].is_empty() || row[2].is_empty() { continue; }
            incoming.push(session::StoredPassword {
                origin,
                username: row[1].chars().take(512).collect(),
                password: row[2].chars().take(1024).collect(),
            });
        }
        self.merge_passwords(incoming)
    }

    pub(super) fn cached_import_sources(&mut self) -> Vec<ImportSource> {
        let fresh = self.import_sources_cache.as_ref()
            .is_some_and(|(at, _)| at.elapsed() < std::time::Duration::from_secs(30));
        if !fresh {
            self.import_sources_cache = Some((std::time::Instant::now(), import_sources()));
        }
        self.import_sources_cache.as_ref().unwrap().1.clone()
    }

    /// Imports from `source_id`; cookies and passwords only when asked for (the setup asks separately).
    /// `import_result` stays empty until it is done.
    pub(super) fn start_import(&mut self, source_id: &str, cookies: bool, passwords: bool) -> Option<()> {
        let source = self.cached_import_sources().into_iter().find(|s| s.id == source_id)?;
        self.import_result = None;
        std::thread::spawn(move || {
            let keys = if !source.firefox && (cookies || passwords) { chromium_secret_keys() } else { Vec::new() };
            post_task(ThreadId::UI, Some(&mut ImportNow::new(source, cookies, passwords, keys)));
        });
        Some(())
    }

    fn import_browser(&mut self, src: &ImportSource, cookies: bool, passwords: bool, keys: &[[u8; 16]]) -> Option<()> {
        let label = src.label.clone();
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let (mut added_bookmarks, mut added_history) = (0usize, 0usize);
        let (mut added_cookies, mut added_passwords) = (0usize, 0usize);
        let mut imported_bookmarks: Vec<(String, String)> = Vec::new();
        if src.bookmarks && !src.firefox {
            if let Ok(text) = std::fs::read_to_string(src.dir.join("Bookmarks")) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    fn walk(node: &serde_json::Value, out: &mut Vec<(String, String)>) {
                        if node.get("type").and_then(|t| t.as_str()) == Some("url") {
                            if let (Some(url), Some(name)) = (node.get("url").and_then(|u| u.as_str()), node.get("name").and_then(|n| n.as_str())) {
                                out.push((url.to_string(), name.to_string()));
                            }
                        }
                        if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                            for child in children { walk(child, out); }
                        }
                    }
                    if let Some(roots) = json.get("roots") {
                        for key in ["bookmark_bar", "other", "synced"] {
                            if let Some(node) = roots.get(key) { walk(node, &mut imported_bookmarks); }
                        }
                    }
                }
            }
        }
        if src.history || (src.firefox && src.bookmarks) {
            let db_name = if src.firefox { "places.sqlite" } else { "History" };
            let Some(tmpdir) = private_temp_dir("browsella-import") else { return None; };
            let copy = |from: &std::path::Path, to: &str| {
                let _ = std::fs::copy(from, tmpdir.join(to));
            };
            copy(&src.dir.join(db_name), "db");
            for suffix in ["-wal", "-shm"] {
                let wal = src.dir.join(format!("{db_name}{suffix}"));
                if wal.is_file() { copy(&wal, &format!("db{suffix}")); }
            }
            let db_path = tmpdir.join("db");
            let query_json = |sql: &str| -> Vec<serde_json::Value> {
                let output = crate::command("sqlite3")
                    .args(["-json", &db_path.to_string_lossy(), sql])
                    .output();
                match output.ok().and_then(|o| serde_json::from_slice::<Vec<serde_json::Value>>(&o.stdout).ok()) {
                    Some(rows) => rows,
                    None => Vec::new(),
                }
            };
            if src.firefox && src.bookmarks {
                for row in query_json("SELECT p.url AS url, ifnull(p.title,'') AS title FROM moz_bookmarks b JOIN moz_places p ON p.id = b.fk") {
                    if let (Some(url), Some(title)) = (row.get("url").and_then(|v| v.as_str()), row.get("title").and_then(|v| v.as_str())) {
                        imported_bookmarks.push((url.to_string(), title.to_string()));
                    }
                }
            }
            if src.history {
                let sql = if src.firefox {
                    "SELECT p.url AS url, ifnull(p.title,'') AS title, p.last_visit_date/1000000 AS t FROM moz_places p WHERE p.last_visit_date IS NOT NULL ORDER BY p.last_visit_date DESC LIMIT 500"
                } else {
                    "SELECT url, ifnull(title,'') AS title, last_visit_time AS t FROM urls WHERE last_visit_time > 0 ORDER BY last_visit_time DESC LIMIT 500"
                };
                let mut imported: Vec<Visit> = Vec::new();
                for row in query_json(sql) {
                    let (Some(url), Some(t)) = (row.get("url").and_then(|v| v.as_str()), row.get("t").and_then(|v| v.as_i64())) else { continue };
                    if url.len() > 8192 || web_url(url).is_none() { continue; }
                    let at = if src.firefox { t.max(0) as u64 } else { (t / 1_000_000).saturating_sub(11_644_473_600).max(0) as u64 };
                    let title = row.get("title").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.chars().take(200).collect::<String>());
                    imported.push(Visit { url: url.to_string(), title, count: 1, at });
                }
                let old_urls: std::collections::HashSet<&str> = self.history.iter().map(|v| v.url.as_str()).collect();
                let imported_urls: Vec<String> = imported.iter().map(|v| v.url.clone()).collect();
                let mut merged: Vec<Visit> = Vec::new();
                for visit in imported {
                    if let Some(existing) = self.history.iter().find(|v| v.url == visit.url) {
                        merged.push(Visit { url: visit.url.clone(), title: visit.title.or_else(|| existing.title.clone()), count: existing.count, at: visit.at.max(existing.at) });
                    } else {
                        merged.push(visit);
                    }
                }
                for existing in &self.history {
                    if !merged.iter().any(|v| v.url == existing.url) { merged.push(existing.clone()); }
                }
                merged.sort_by(|a, b| b.at.cmp(&a.at));
                merged.truncate(1000);
                // Count only entries that actually survived the cap.
                added_history = merged.iter().filter(|v| imported_urls.contains(&v.url) && !old_urls.contains(v.url.as_str())).count();
                self.history = merged;
                refresh_top_sites(&self.history);
            }
            let _ = std::fs::remove_dir_all(&tmpdir);
        }
        if cookies || passwords {
            let Some(tmpdir) = private_temp_dir("browsella-import-secrets") else { return None; };
            if src.firefox {
                if cookies { added_cookies += self.import_firefox_cookies(&src.dir, &tmpdir); }
                if passwords { added_passwords += self.import_firefox_passwords(&src.dir, &tmpdir); }
            } else {
                if cookies { added_cookies += self.import_chromium_cookies(&src.dir, &tmpdir, keys); }
                if passwords { added_passwords += self.import_chromium_passwords(&src.dir, &tmpdir, keys); }
            }
            let _ = std::fs::remove_dir_all(&tmpdir);
        }
        for (url, title) in imported_bookmarks {
            if url.len() > 8192 || web_url(&url).is_none() { continue; }
            if self.bookmarks.len() >= 5000 { break; }
            if self.bookmarks.iter().any(|b| b.url == url) { continue; }
            self.bookmarks.push(session::Bookmark { url, title: title.chars().take(200).collect(), ..Default::default() });
            added_bookmarks += 1;
        }
        self.import_result = Some(format!(
            "Imported {added_bookmarks} bookmark{}, {added_history} history entr{}, {added_cookies} cookie{} and {added_passwords} password{} from {label}.{}",
            plural(added_bookmarks), if added_history == 1 { "y" } else { "ies" }, plural(added_cookies), plural(added_passwords),
            if crate::command("sqlite3").arg("-version").output().is_ok() { "" } else { " Only bookmarks from Chrome-like browsers can be read without the program “sqlite3”, which isn't installed." }));
        Some(())
    }
}
