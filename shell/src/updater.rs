// SPDX-License-Identifier: GPL-3.0-or-later
//! Background auto-update from GitHub releases, for AppImage installs.
//!
//! At most once a day it reads the latest release. When it is newer, it
//! downloads the AppImage and SHA256SUMS next to the running AppImage,
//! verifies the checksum, and points the user's Browsella launchers at the
//! new file; the next launch runs it. A codec build (a third-party CEF with
//! H.264/AAC, see scripts/apply-codec-cef.sh) is updated by extracting the
//! new release into a folder and keeping the codec CEF files, only when the
//! new release uses the same CEF version. Nothing here touches CEF.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const LATEST: &str = "https://api.github.com/repos/RichUmbrella/Browsella/releases/latest";
const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// CEF files a codec build replaces (as scripts/apply-codec-cef.sh copies them).
const CODEC_FILES: &[&str] = &["libcef.so", "libvk_swiftshader.so", "libvulkan.so.1", "v8_context_snapshot.bin",
    "vk_swiftshader_icd.json", "icudtl.dat", "chrome_100_percent.pak", "chrome_200_percent.pak", "resources.pak"];

/// What is running: an AppImage file, or an extracted codec folder.
enum Install { AppImage(PathBuf), CodecDir(PathBuf) }

fn current_install() -> Option<Install> {
    if let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(Install::AppImage(image));
    }
    // An extracted codec install: <dir>/opt/browsella/browsella with <dir>/.browsella-codecs.
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?.parent()?.parent()?.to_path_buf();
    root.join(".browsella-codecs").is_file().then_some(Install::CodecDir(root))
}

pub fn spawn() {
    let Some(install) = current_install() else { return };
    let Some(cache_dir) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|c| c.join("browsella")) else { return };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(20));
        let stamp = cache_dir.join("update-check");
        let recent = std::fs::metadata(&stamp).and_then(|m| m.modified()).ok()
            .and_then(|t| t.elapsed().ok()).is_some_and(|age| age < DAY);
        if recent { return; }
        let _ = std::fs::create_dir_all(&cache_dir);
        let _ = std::fs::write(&stamp, b"");
        match update(&install, version(env!("CARGO_PKG_VERSION"))) {
            Ok(Some(version)) => eprintln!("Browsella: updated to {version}; it starts next launch"),
            Ok(None) => {}
            Err(error) => eprintln!("Browsella: update skipped: {error}"),
        }
    });
}

/// "v1.2.3" or "1.2": digits and dots only, since the version ends up in file names.
fn version(text: &str) -> Option<(u32, u32, u32)> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let parts: Vec<u32> = text.split('.').map(|p| (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse().ok()).flatten()).collect::<Option<_>>()?;
    match parts[..] { [a, b] => Some((a, b, 0)), [a, b, c] => Some((a, b, c)), _ => None }
}

/// Release files come only from this project's GitHub releases.
const DOWNLOADS: &str = "https://github.com/RichUmbrella/Browsella/releases/download/";

pub(super) fn fetch(url: &str, out: Option<&Path>) -> Result<Vec<u8>, String> {
    let mut cmd = crate::command("curl");
    cmd.args(["-fsSL", "--proto", "=https", "--retry", "2", "--max-time", "900",
        "-H", "Accept: application/vnd.github+json", "-H", "User-Agent: Browsella-updater"]);
    if let Some(path) = out { cmd.arg("-o").arg(path); }
    let done = cmd.arg(url).output().map_err(|e| format!("curl: {e}"))?;
    if !done.status.success() { return Err(format!("download failed: {url}")); }
    Ok(done.stdout)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Returns the new version when one was installed.
fn update(install: &Install, running: Option<(u32, u32, u32)>) -> Result<Option<String>, String> {
    let release: serde_json::Value = serde_json::from_slice(&fetch(LATEST, None)?).map_err(|e| e.to_string())?;
    let tag = release["tag_name"].as_str().ok_or("no tag")?;
    let (Some(latest), Some(running)) = (version(tag), running) else { return Err("bad version".into()) };
    if latest <= running { return Ok(None); }
    let ver = tag.trim_start_matches('v');
    let name = format!("Browsella-{ver}-x86_64.AppImage");
    let asset = |file: &str| release["assets"].as_array().into_iter().flatten()
        .find(|a| a["name"].as_str() == Some(file)).and_then(|a| a["browser_download_url"].as_str())
        .filter(|url| url.starts_with(DOWNLOADS)).map(str::to_owned);
    let (image_url, sums_url) = (asset(&name).ok_or("no AppImage asset")?, asset("SHA256SUMS").ok_or("no SHA256SUMS asset")?);
    let expected = String::from_utf8_lossy(&fetch(&sums_url, None)?).lines()
        .find_map(|line| line.split_once("  ").filter(|(_, f)| *f == name).map(|(sum, _)| sum.to_owned()))
        .ok_or("AppImage not in SHA256SUMS")?;

    let (dir, old_target) = match install {
        Install::AppImage(image) => (image.parent().ok_or("no dir")?.to_path_buf(), image.clone()),
        Install::CodecDir(root) => (root.parent().ok_or("no dir")?.to_path_buf(), root.join("AppRun")),
    };
    let codecs = match install {
        Install::AppImage(image) => image.file_name().is_some_and(|n| n.to_string_lossy().contains("-codecs")),
        Install::CodecDir(_) => true,
    };
    let part = dir.join(format!(".{name}.part"));
    fetch(&image_url, Some(&part))?;
    if sha256_file(&part)? != expected {
        let _ = std::fs::remove_file(&part);
        return Err("checksum mismatch".into());
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;

    let new_target = if codecs {
        let target = install_codec_dir(&part, &dir, ver)?;
        let _ = std::fs::remove_file(&part);
        target
    } else {
        let image = dir.join(&name);
        std::fs::rename(&part, &image).map_err(|e| e.to_string())?;
        image
    };
    repoint_launchers(&old_target, &new_target);
    Ok(Some(ver.to_owned()))
}

/// Extract the new AppImage into `<dir>/Browsella-<ver>-codecs/` and copy the
/// running codec CEF files over its official ones, if the CEF version matches.
fn install_codec_dir(image: &Path, dir: &Path, ver: &str) -> Result<PathBuf, String> {
    let runtime = std::env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("no runtime")?.to_path_buf();
    let target = dir.join(format!("Browsella-{ver}-codecs"));
    let staging = dir.join(format!(".Browsella-{ver}-codecs.part"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let done = crate::command(image).arg("--appimage-extract").current_dir(&staging)
        .stdout(std::process::Stdio::null()).status().map_err(|e| e.to_string())?;
    let root = staging.join("squashfs-root");
    let new_runtime = root.join("opt/browsella");
    // Same CEF major and API: the release records its CEF version (CEF_VERSION).
    let cef_major = |p: &Path| std::fs::read_to_string(p.join("CEF_VERSION")).ok()
        .and_then(|v| v.split('.').next().map(str::to_owned));
    let new_major = cef_major(&new_runtime);
    let ours = cef_major(&runtime).or_else(|| Some(cef_dll_sys::CHROME_VERSION_MAJOR.to_string()));
    if !done.success() || new_major.is_none() || new_major != ours {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("codec build kept: the new release uses a different CEF".into());
    }
    for file in CODEC_FILES {
        std::fs::copy(runtime.join(file), new_runtime.join(file)).map_err(|e| format!("{file}: {e}"))?;
    }
    let locales = runtime.join("locales");
    if let Ok(entries) = std::fs::read_dir(&locales) {
        for entry in entries.flatten() {
            let _ = std::fs::copy(entry.path(), new_runtime.join("locales").join(entry.file_name()));
        }
    }
    std::fs::write(new_runtime.join("CEF_VERSION"), ours.unwrap_or_default()).map_err(|e| e.to_string())?;
    std::fs::write(root.join(".browsella-codecs"), b"").map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&root, &target).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&staging);
    Ok(target.join("AppRun"))
}

/// Point ~/.local/share/applications/browsella*.desktop at the new install.
fn repoint_launchers(old: &Path, new: &Path) {
    let Some(apps) = super::user_data_home().map(|d| d.join("applications")) else { return };
    let (old, new) = (old.to_string_lossy().into_owned(), new.to_string_lossy().into_owned());
    let Ok(entries) = std::fs::read_dir(&apps) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_ours = path.file_name().is_some_and(|n| { let n = n.to_string_lossy(); n.starts_with("browsella") && n.ends_with(".desktop") });
        if !is_ours { continue; }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        if text.contains(&old) {
            let tmp = path.with_extension("desktop.tmp");
            if std::fs::write(&tmp, text.replace(&old, &new)).is_ok() { let _ = std::fs::rename(&tmp, &path); }
        }
    }
    let _ = crate::command("update-desktop-database").arg(&apps).status();
}

#[cfg(test)]
mod tests {
    use super::{update, version, Install};

    /// Network: pretends to be 0.0.1, installs the real latest release into a
    /// temp dir and repoints a temp launcher. Run with --ignored.
    #[test]
    #[ignore]
    fn updates_from_github() {
        let dir = std::env::temp_dir().join(format!("browsella-update-{}", std::process::id()));
        let apps = dir.join("data/applications");
        std::fs::create_dir_all(&apps).unwrap();
        let old = dir.join("Browsella-0.0.1-x86_64.AppImage");
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(apps.join("browsella.desktop"), format!("Exec={} %U\n", old.display())).unwrap();
        // SAFETY: this ignored test runs alone (--ignored, one test).
        unsafe { std::env::set_var("XDG_DATA_HOME", dir.join("data")); }
        let ver = update(&Install::AppImage(old), Some((0, 0, 1))).unwrap().expect("an update");
        let desktop = std::fs::read_to_string(apps.join("browsella.desktop")).unwrap();
        assert!(desktop.contains(&format!("Browsella-{ver}-x86_64.AppImage")), "{desktop}");
        assert!(dir.join(format!("Browsella-{ver}-x86_64.AppImage")).metadata().unwrap().len() > 100_000_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn versions_compare() {
        assert!(version("v0.2.12") > version("0.2.11"));
        assert!(version("v0.3.0") > version("0.2.99"));
        assert_eq!(version("v1.2"), Some((1, 2, 0)));
        assert_eq!(version("vx"), None);
        assert_eq!(version("1.2.3/../../x"), None);
        assert_eq!(version("1.2.3.4"), None);
        assert_eq!(version("1..2"), None);
    }
}
