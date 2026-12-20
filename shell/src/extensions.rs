// SPDX-License-Identifier: GPL-3.0-or-later
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub stage: &'static str,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub error: Option<String>,
    pub permissions: Vec<String>,
    pub dir: Option<String>,
}

struct ActiveInstall {
    progress: InstallProgress,
    cancel: Arc<AtomicBool>,
}

static INSTALL_STATE: Mutex<Option<ActiveInstall>> = Mutex::new(None);

pub fn current_install() -> Option<InstallProgress> {
    INSTALL_STATE.lock().ok()?.as_ref().map(|a| a.progress.clone())
}

pub fn cancel_install() {
    if let Ok(mut guard) = INSTALL_STATE.lock() {
        if let Some(active) = guard.as_mut() {
            if active.progress.stage == "downloading" {
                active.cancel.store(true, Ordering::Relaxed);
                active.progress.stage = "cancelled";
                active.progress.error = Some("Download cancelled".into());
            }
        }
    }
}

pub fn clear_install() {
    if let Ok(mut guard) = INSTALL_STATE.lock() {
        *guard = None;
    }
}

fn update_install(f: impl FnOnce(&mut InstallProgress)) {
    if let Ok(mut guard) = INSTALL_STATE.lock() {
        if let Some(active) = guard.as_mut() {
            f(&mut active.progress);
        }
    }
}

pub fn mark_install_done() {
    update_install(|p| {
        if p.stage == "permissions" {
            p.stage = "done";
        }
    });
}

fn parse_content_length(headers_path: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(headers_path).ok()?;
    let mut len = None;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(n) = v.trim().parse::<u64>() {
                    len = Some(n);
                }
            }
        }
    }
    len
}

/// Puts a verified unpack in place. Whatever was there goes to `scratch`, and
/// comes back if the swap fails.
fn replace_dir(fresh: &Path, destination: &Path, scratch: &Path) -> bool {
    let old = scratch.join("previous");
    let had = destination.symlink_metadata().is_ok();
    if had && std::fs::rename(destination, &old).is_err() { return false; }
    if std::fs::rename(fresh, destination).is_ok() { return true; }
    if had { let _ = std::fs::rename(&old, destination); }
    false
}

pub fn start_webstore_install(
    id: String,
    ext_root: PathBuf,
    on_update: impl Fn() + Send + Sync + 'static,
    on_unpacked: impl Fn(String) + Send + Sync + 'static,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let Ok(mut guard) = INSTALL_STATE.lock() else { return };
        // One progress card owns the current download through permission review.
        if guard.as_ref().is_some_and(|job| matches!(job.progress.stage,
            "downloading" | "verifying" | "unpacking" | "permissions")) {
            return;
        }
        *guard = Some(ActiveInstall {
            progress: InstallProgress {
                id: id.clone(),
                name: format!("Extension {id}"),
                icon: None,
                stage: "downloading",
                received_bytes: 0,
                total_bytes: None,
                error: None,
                permissions: Vec::new(),
                dir: None,
            },
            cancel: cancel.clone(),
        });
    }
    on_update();

    std::thread::spawn(move || {
        // A cancelled worker must never overwrite a subsequent retry's state.
        let update_install = |change: &mut dyn FnMut(&mut InstallProgress)| {
            if let Ok(mut guard) = INSTALL_STATE.lock() {
                if let Some(job) = guard.as_mut().filter(|job| Arc::ptr_eq(&job.cancel, &cancel)) {
                    if !cancel.load(Ordering::Relaxed) { change(&mut job.progress); }
                }
            }
        };
        let _ = std::fs::create_dir_all(&ext_root);
        let destination = ext_root.join(&id);
        // The store serves the build that fits this Chromium (it was a fixed 156 string, stale after every upgrade).
        use cef_dll_sys::{CHROME_VERSION_BUILD, CHROME_VERSION_MAJOR, CHROME_VERSION_MINOR, CHROME_VERSION_PATCH};
        let url = format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&acceptformat=crx3&prodversion={CHROME_VERSION_MAJOR}.{CHROME_VERSION_MINOR}.{CHROME_VERSION_BUILD}.{CHROME_VERSION_PATCH}&x=id%3D{id}%26installsource%3Dondemand%26uc"
        );
        static TRANSFER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = TRANSFER.fetch_add(1, Ordering::Relaxed);
        let transfer = ext_root.join(format!(".download-{}-{serial}", std::process::id()));
        if std::fs::create_dir(&transfer).is_err() {
            update_install(&mut |p| {
                p.stage = "failed";
                p.error = Some("Could not create the download directory".into());
            });
            on_update();
            return;
        }
        struct TransferDir(PathBuf);
        impl Drop for TransferDir {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let temporary = transfer.join(format!("{id}.crx"));
        let headers_tmp = transfer.join(format!("{id}.headers"));
        let _cleanup = TransferDir(transfer.clone());
        let Ok(mut child) = crate::command("curl")
            .arg("-fsSL").arg("--max-time").arg("120")
            .arg("-D").arg(&headers_tmp)
            .arg("-o").arg(&temporary)
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn() else {
                update_install(&mut |p| {
                    p.stage = "failed";
                    p.error = Some("Could not launch curl".into());
                });
                on_update();
                return;
            };

        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&temporary);
                let _ = std::fs::remove_file(&headers_tmp);

                return;
            }
            let received = std::fs::metadata(&temporary).map(|m| m.len()).unwrap_or(0);
            let total = parse_content_length(&headers_tmp);
            update_install(&mut |p| {
                p.received_bytes = received;
                if total.is_some() { p.total_bytes = total; }
            });
            on_update();
            match child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(90)),
                Err(e) => break Err(e),
            }
        };
        let _ = std::fs::remove_file(&headers_tmp);

        let ok = matches!(status, Ok(st) if st.success());
        if !ok {
            let _ = std::fs::remove_file(&temporary);
            update_install(&mut |p| {
                p.stage = "failed";
                p.error = Some("Download failed (network or HTTP error)".into());
            });
            on_update();
            return;
        }

        let received = std::fs::metadata(&temporary).map(|m| m.len()).unwrap_or(0);
        update_install(&mut |p| {
            p.received_bytes = received;
            p.total_bytes = Some(received);
            p.stage = "verifying";
        });
        on_update();

        if cancel.load(Ordering::Relaxed) { return; }
        let bytes = match std::fs::read(&temporary) {
            Ok(b) => b,
            Err(_) => {
                let _ = std::fs::remove_file(&temporary);
                update_install(&mut |p| {
                    p.stage = "failed";
                    p.error = Some("Could not read downloaded CRX3 file".into());
                });
                on_update();
                return;
            }
        };
        if crate::content_requests::crx3_extension_id(&bytes).as_deref() != Some(id.as_str()) {
            let _ = std::fs::remove_file(&temporary);
            update_install(&mut |p| {
                p.stage = "failed";
                p.error = Some("CRX3 signature or extension ID verification failed".into());
            });
            on_update();
            return;
        }

        update_install(&mut |p| { p.stage = "unpacking"; });
        on_update();

        let Some(unpacked) = crate::content_requests::unpack_crx(&temporary, &transfer).filter(|fresh| replace_dir(fresh, &destination, &transfer)) else {
            let _ = std::fs::remove_file(&temporary);
            update_install(&mut |p| {
                p.stage = "failed";
                p.error = Some("Failed to unpack CRX3 archive".into());
            });
            on_update();
            return;
        };
        drop(unpacked); // moved into place
        let final_dir = destination.canonicalize().unwrap_or(destination).to_string_lossy().into_owned();
        let meta = read_extension_meta(&final_dir);
        update_install(&mut |p| {
            p.name = meta.name.clone();
            p.icon = meta.icon.clone();
            p.permissions = meta.permissions.clone();
            p.dir = Some(final_dir.clone());
            p.stage = "permissions";
        });
        on_unpacked(final_dir);
        on_update();
    });
}

#[derive(Clone)]
pub struct ExtensionMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    pub icon: Option<String>,
    pub popup: Option<String>,
    pub options: Option<String>,
    pub permissions: Vec<String>,
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 { msg.push(0); }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4*i], chunk[4*i+1], chunk[4*i+2], chunk[4*i+3]]);
        }
        for i in 16..64 {
            let s0 = w[i-15].rotate_right(7) ^ w[i-15].rotate_right(18) ^ (w[i-15] >> 3);
            let s1 = w[i-2].rotate_right(17) ^ w[i-2].rotate_right(19) ^ (w[i-2] >> 10);
            w[i] = w[i-16].wrapping_add(s0).wrapping_add(w[i-7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (idx, val) in [a, b, c, d, e, f, g, hh].iter().enumerate() {
            h[idx] = h[idx].wrapping_add(*val);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4*i..4*i+4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn crx_id_from_bytes(bytes: &[u8]) -> String {
    let digest = sha256(bytes);
    let mut id = String::with_capacity(32);
    for b in &digest[..16] {
        id.push((b'a' + (b >> 4)) as char);
        id.push((b'a' + (b & 0x0f)) as char);
    }
    id
}

pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as usize as u8 as char } else { '=' });
    }
    out
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 { return None; }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks_exact(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2])? };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3])? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((n >> 16) as u8);
        if chunk[2] != b'=' { out.push(((n >> 8) & 0xff) as u8); }
        if chunk[3] != b'=' { out.push((n & 0xff) as u8); }
    }
    Some(out)
}

fn resolve_msg(dir: &Path, manifest: &Value, raw: &str) -> String {
    let Some(key) = raw.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) else {
        return raw.to_owned();
    };
    let mut locales = Vec::new();
    if let Some(def) = manifest["default_locale"].as_str() {
        locales.push(def.to_owned());
    }
    locales.push("en".into());
    locales.push("en_US".into());
    for locale in locales {
        let path = dir.join("_locales").join(&locale).join("messages.json");
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
                for (k, v) in map {
                    if k.eq_ignore_ascii_case(key) {
                        if let Some(msg) = v["message"].as_str() {
                            return msg.to_owned();
                        }
                    }
                }
            }
        }
    }
    raw.to_owned()
}

pub fn watches_requests(dir: &Path) -> bool {
    std::fs::read(dir.join("manifest.json")).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok())
        .is_some_and(|manifest| manifest["permissions"].as_array().is_some_and(|all| all.iter().any(|name| name == "webRequest")))
}

/// Puts `extension_windows.js` in front of the extension's service worker (our own copy in the
/// profile). New file names when the script changes: Chromium keeps running a worker it knows.
pub fn ready_worker(dir: &Path) -> Option<()> {
    const SCRIPT: &str = include_str!("extension_windows.js");
    let path = dir.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let own = clean_rel(manifest["browsella_worker"].as_str().or(manifest["background"]["service_worker"].as_str()))?;
    let version = SCRIPT.bytes().fold(0x811c_9dc5u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    // Beside the extension's own file, so the paths in it still resolve.
    let own = Path::new(own.trim_start_matches("./")).to_path_buf();
    let file = own.file_name()?.to_str()?.to_owned();
    let (script, worker) = (format!("browsella-windows-{version:08x}.js"), format!("browsella-worker-{version:08x}.js"));
    let wrapper = own.with_file_name(&worker).to_str()?.to_owned();
    if manifest["background"]["service_worker"] == wrapper.as_str() && dir.join(&wrapper).is_file() { return Some(()); }
    if !dir.join(&own).is_file() { return None; }
    let (script_at, file_at) = (serde_json::to_string(&format!("./{script}")).ok()?, serde_json::to_string(&format!("./{file}")).ok()?);
    let code = if manifest["background"]["type"] == "module" { format!("import {script_at};\nimport {file_at};\n") }
        else { format!("importScripts({script_at}, {file_at});\n") };
    std::fs::write(dir.join(own.with_file_name(&script)), SCRIPT).ok()?;
    std::fs::write(dir.join(&wrapper), code).ok()?;
    // Chromium starts the worker it has registered for this version, and refuses when the file name differs:
    // the copy gets a version of its own. The extension and our lists still see the real one.
    let real = manifest["browsella_version"].as_str().or(manifest["version"].as_str())?.to_owned();
    let mut parts: Vec<&str> = real.split('.').take(3).collect();
    parts.resize(3, "0");
    manifest["version"] = format!("{}.{}", parts.join("."), version % 60_000 + 1).into();
    manifest["browsella_version"] = real.into();
    manifest["browsella_worker"] = own.to_str()?.into();
    manifest["background"]["service_worker"] = wrapper.into();
    // The manifest last and whole: a half-written one would lose the extension.
    let fresh = dir.join("browsella-manifest.tmp");
    std::fs::write(&fresh, serde_json::to_vec_pretty(&manifest).ok()?).ok()?;
    std::fs::rename(fresh, path).ok()
}

fn clean_rel(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim().trim_start_matches('/');
    if s.is_empty() || s.contains("..") { None } else { Some(s.to_owned()) }
}

fn pick_icon_path(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return clean_rel(Some(s));
    }
    if let Some(obj) = val.as_object() {
        for size in ["32", "48", "24", "16", "64", "128"] {
            if let Some(s) = obj.get(size).and_then(Value::as_str) {
                if let Some(p) = clean_rel(Some(s)) { return Some(p); }
            }
        }
        for (_, v) in obj {
            if let Some(s) = v.as_str() {
                if let Some(p) = clean_rel(Some(s)) { return Some(p); }
            }
        }
    }
    None
}

fn load_icon_data_url(dir: &Path, rel: &str) -> Option<String> {
    let path = dir.join(rel);
    let canon_dir = dir.canonicalize().ok()?;
    let canon_file = path.canonicalize().ok()?;
    if !canon_file.starts_with(&canon_dir) { return None; }
    let meta = std::fs::metadata(&canon_file).ok()?;
    if meta.len() > 256 * 1024 { return None; }
    let bytes = std::fs::read(&canon_file).ok()?;
    let ext = canon_file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", base64_encode(&bytes)))
}

pub fn read_extension_meta(dir: &str) -> ExtensionMeta {
    let path = Path::new(dir);
    let fallback = path.file_name().map_or_else(|| dir.to_owned(), |n| n.to_string_lossy().into_owned());
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let fallback_id = crx_id_from_bytes(canon.to_string_lossy().as_bytes());
    let Ok(bytes) = std::fs::read(path.join("manifest.json")) else {
        return ExtensionMeta {
            id: fallback_id, name: fallback, version: String::new(),
            icon: None, popup: None, options: None, permissions: Vec::new(),
        };
    };
    let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
        return ExtensionMeta {
            id: fallback_id, name: fallback, version: String::new(),
            icon: None, popup: None, options: None, permissions: Vec::new(),
        };
    };
    let id = json["key"].as_str().and_then(base64_decode)
        .map(|k| crx_id_from_bytes(&k))
        .unwrap_or(fallback_id);
    let name_raw = json["name"].as_str().unwrap_or(&fallback);
    let resolved_name = resolve_msg(path, &json, name_raw);
    let name = if resolved_name.starts_with("__MSG_") { fallback } else { resolved_name }
        .chars().take(100).collect();
    let version = json["browsella_version"].as_str().or(json["version"].as_str()).unwrap_or("").chars().take(32).collect();
    let icon_rel = pick_icon_path(&json["action"]["default_icon"])
        .or_else(|| pick_icon_path(&json["browser_action"]["default_icon"]))
        .or_else(|| pick_icon_path(&json["icons"]));
    let icon = icon_rel.as_deref().and_then(|rel| load_icon_data_url(path, rel));
    let popup = clean_rel(json["action"]["default_popup"].as_str())
        .or_else(|| clean_rel(json["browser_action"]["default_popup"].as_str()))
        .or_else(|| clean_rel(json["page_action"]["default_popup"].as_str()));
    let options = clean_rel(json["options_ui"]["page"].as_str())
        .or_else(|| clean_rel(json["options_page"].as_str()));
    let mut permissions = Vec::new();
    for key in ["permissions", "host_permissions"] {
        if let Some(arr) = json[key].as_array() {
            for item in arr {
                if let Some(s) = item.as_str() {
                    let s = s.trim();
                    if !s.is_empty() && !permissions.iter().any(|p| p == s) && permissions.len() < 48 {
                        permissions.push(s.to_owned());
                    }
                }
            }
        }
    }
    ExtensionMeta { id, name, version, icon, popup, options, permissions }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_is_wrapped_once() {
        let dir = std::env::temp_dir().join(format!("browsella-worker-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("js")).unwrap();
        std::fs::write(dir.join("js/bg.js"), "").unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"name":"x","version":"1.2","background":{"service_worker":"js/bg.js","type":"module"}}"#).unwrap();
        ready_worker(&dir).unwrap();
        let first = std::fs::read_to_string(dir.join("manifest.json")).unwrap();
        ready_worker(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("manifest.json")).unwrap(), first);
        let manifest: Value = serde_json::from_str(&first).unwrap();
        let worker = std::fs::read_to_string(dir.join(manifest["background"]["service_worker"].as_str().unwrap())).unwrap();
        assert!(worker.starts_with("import \"./browsella-windows-") && worker.ends_with("import \"./bg.js\";\n"));
        assert_eq!(manifest["browsella_worker"], "js/bg.js");
        assert!(manifest["version"].as_str().unwrap().starts_with("1.2.0."));
        assert_eq!(read_extension_meta(dir.to_str().unwrap()).version, "1.2");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_store_install_replaces_what_was_there() {
        let root = std::env::temp_dir().join(format!("browsella-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (fresh, destination, scratch) = (root.join("t/new"), root.join("id"), root.join("t"));
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(fresh.join("manifest.json"), "verified").unwrap();
        std::fs::write(destination.join("manifest.json"), "planted").unwrap();
        std::fs::write(destination.join("extra.js"), "planted").unwrap();
        assert!(replace_dir(&fresh, &destination, &scratch));
        assert_eq!(std::fs::read_to_string(destination.join("manifest.json")).unwrap(), "verified");
        assert!(!destination.join("extra.js").exists());
        // Nothing to put in place: the installed copy survives.
        std::fs::remove_dir_all(scratch.join("previous")).unwrap();
        assert!(!replace_dir(&fresh, &destination, &scratch));
        assert!(destination.join("manifest.json").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
