// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop integration: launcher entries, default browser and installed web apps.
use super::*;

pub(super) const BROWSER_ENTRY: &str = "browsella.desktop";

pub(super) const WEB_SCHEMES: [&str; 2] = ["x-scheme-handler/http", "x-scheme-handler/https"];

/// Stable per-site slug for a web app's profile dir / desktop entry /
/// icon name. Derived from the URL only, so install and launch agree.
pub(super) fn web_app_slug(url: &str) -> String {
    let Ok(u) = Url::parse(url) else { return "app".into() };
    let mut slug = String::new();
    let push = |slug: &mut String, s: &str| {
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                slug.push(c.to_ascii_lowercase());
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
        }
    };
    if let Some(host) = u.host_str() { push(&mut slug, host); }
    if let Some(segments) = u.path_segments() {
        for seg in segments.take(2) {
            if !slug.is_empty() { slug.push('-'); }
            push(&mut slug, seg);
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(64).collect::<String>().trim_end_matches('-').to_owned();
    if slug.is_empty() { "app".into() } else { slug }
}

/// Refresh the desktop-entry / icon / KDE ksycoca databases so a newly
/// installed (or removed) web app shows up in the app grid and launchers
/// without a re-login. All best-effort, detached.
pub(super) fn refresh_desktop_databases(data_home: &PathBuf) {
    let apps_dir = data_home.join("applications");
    let mut cmd = crate::command("update-desktop-database");
    cmd.arg(&apps_dir).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    spawn_detached(&mut cmd);
    for tool in ["kbuildsycoca6", "kbuildsycoca5"] {
        let mut cmd = crate::command(tool);
        cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if spawn_detached(&mut cmd) { break; }
    }
    let mut cmd = crate::command("gtk-update-icon-cache");
    cmd.args(["-f", "-t"]).arg(data_home.join("icons/hicolor"))
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    spawn_detached(&mut cmd);
}

pub(super) fn desktop_command(tool: &str, args: &[&str]) -> Option<String> {
    let executable = if tool == "browsella-kde" {
        std::env::current_exe().ok()?.parent()?.join(tool)
    } else { PathBuf::from(tool) };
    let out = crate::command(executable).args(args).env("LC_MESSAGES", "C")
        .stdin(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub(super) fn browser_entry(exe: &std::path::Path) -> Option<String> {
    let path = exe.to_str()?;
    if !exe.is_absolute() || path.chars().any(char::is_control) { return None; }
    // xdg-utils first_word passes surrounding quotes literally to command -v.
    // Leave simple paths unquoted, but still escape every reserved character
    // in paths that require desktop-entry quoting.
    let exec = if path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b)) {
        path.to_owned()
    } else {
        let quoted = path.replace('\\', r"\\\\").replace('"', r#"\\""#)
        .replace('$', r"\\$").replace('`', r"\\`").replace('%', "%%");
        format!("\"{quoted}\"")
    };
    // Same identity as the packaged entry (packaging/appimage/browsella.desktop): the window's
    // WM_CLASS / app-id is "browsella", the file name. No StartupWMClass: Plasma's task manager
    // also matches it against the window's resource name, which is "browsella" for web app
    // windows too, so it filed every web app under Browsella.
    Some(format!("[Desktop Entry]\nType=Application\nName=Browsella\nGenericName=Web Browser\nComment=Browse the web\nExec={exec} %U\nIcon=browsella\nTerminal=false\nStartupNotify=true\nCategories=Network;WebBrowser;\nMimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;\nActions=NewWindow;PrivateWindow;\nX-Browsella-Generated=true\n\n[Desktop Action NewWindow]\nName=New Window\nExec={exec} --new-window\n\n[Desktop Action PrivateWindow]\nName=Private Window\nExec={exec} --incognito\n"))
}

/// Put Browsella's icon in the user's hicolor theme when no theme has it,
/// so the generated entry's Icon=browsella resolves for a non-integrated
/// AppImage. Sources: the AppImage's usr/share/icons, else the UI logo.
pub(super) fn ensure_browser_icon(data_home: &std::path::Path) {
    let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut roots: Vec<PathBuf> = vec![data_home.to_path_buf()];
    roots.extend(std::env::split_paths(&dirs).filter(|p| p.is_absolute()));
    let has = roots.iter().any(|root| ["256x256/apps/browsella.png", "scalable/apps/browsella.svg", "128x128/apps/browsella.png"]
        .iter().any(|rel| root.join("icons/hicolor").join(rel).is_file()));
    if has { return; }
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from).filter(|p| p.is_absolute());
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
    let sources = [
        (appdir.as_ref().map(|a| a.join("usr/share/icons/hicolor/256x256/apps/browsella.png")), "256x256/apps/browsella.png"),
        (appdir.as_ref().map(|a| a.join("usr/share/icons/hicolor/scalable/apps/browsella.svg")), "scalable/apps/browsella.svg"),
        (exe_dir.as_ref().map(|d| d.join("ui/media/logo.png")), "256x256/apps/browsella.png"),
    ];
    for (src, rel) in sources {
        let Some(src) = src.filter(|p| p.is_file()) else { continue };
        let dest = data_home.join("icons/hicolor").join(rel);
        if dest.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::copy(&src, &dest).is_ok() { break; }
    }
}

/// Launchers from before "Use native Wayland" forced X11: without the flag they follow the setting.
/// Only Browsella's own entries (its name, its marks); only that one flag goes.
pub(super) fn unforce_launchers(apps: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(apps) else { return 0 };
    entries.flatten().map(|e| e.path()).filter(|path| {
        let Ok(text) = std::fs::read_to_string(path) else { return false };
        let ours = path.file_name().is_some_and(|n| n == BROWSER_ENTRY) || text.contains("\nX-Browsella-Generated=true\n") || text.contains("\nX-Browsella-App-Id=");
        let unforced = unforce_exec(&text);
        ours && unforced != text && super::write_atomic(path, unforced.as_bytes()).is_ok()
    }).count()
}

/// Drops `--ozone-platform=x11` from every Exec line of a desktop entry.
fn unforce_exec(text: &str) -> String {
    text.split_inclusive('\n').map(|line| if line.starts_with("Exec=") { line.replacen(" --ozone-platform=x11", "", 1) } else { line.to_owned() }).collect()
}

pub(super) fn ensure_browser_entry() -> Option<()> {
    let apps = user_data_home()?.join("applications");
    let path = apps.join(BROWSER_ENTRY);
    let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file())
        .or_else(|| std::env::current_exe().ok())?;
    let entry = browser_entry(&exe)?;
    // An entry we generated earlier is refreshed (the AppImage may have
    // moved or been renamed); anyone else's entry is left alone.
    let ours = std::fs::read_to_string(&path).ok().map(|text| text.contains("\nX-Browsella-Generated=true\n"));
    match ours {
        Some(false) => return Some(()),
        Some(true) if std::fs::read_to_string(&path).ok().as_deref() == Some(entry.as_str()) => return Some(()),
        Some(true) => {}
        None if std::env::split_paths(&dirs).any(|p| p.is_absolute() && p.join("applications").join(BROWSER_ENTRY).is_file()) => return Some(()),
        None => {}
    }
    std::fs::create_dir_all(&apps).ok()?;
    let tmp = apps.join(".browsella.desktop.tmp");
    std::fs::write(&tmp, entry.as_bytes()).ok()?;
    std::fs::rename(&tmp, &path).ok()?;
    if let Some(data_home) = user_data_home() { ensure_browser_icon(&data_home); }
    desktop_command("update-desktop-database", &[apps.to_str()?]);
    Some(())
}

/// This process's KWin script: one per process, so a `--browsella-decorated` one keeps its title bars.
fn kwin_script() -> (String, PathBuf) {
    let name = format!("browsella-frameless-{}", std::process::id());
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    (name.clone(), dir.join(format!("{name}.js")))
}

/// Calls a method of KWin's scripting service with string arguments (gdbus, else busctl).
fn kwin_scripting(method: &str, args: &[&str]) -> bool {
    let gdbus = crate::command("gdbus").args(["call", "--session", "--dest", "org.kde.KWin", "--object-path", "/Scripting", "--method"])
        .arg(format!("org.kde.kwin.Scripting.{method}")).args(args.iter().map(|a| format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'"))))
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    if gdbus.is_ok_and(|s| s.success()) { return true; }
    crate::command("busctl").args(["--user", "call", "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", method, &"s".repeat(args.len())]).args(args)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Without its title bar the window would grow by the bar's size, and that size is saved: it got bigger at every start.
fn bare_script(pid: u32, class: &str) -> String {
    format!("function bare(w) {{\n  if (!w || w.pid != {pid} || w.resourceClass != {class:?} || !w.normalWindow || w.noBorder) return;\n  \
        const at = w.frameGeometry, width = w.clientGeometry.width, height = w.clientGeometry.height;\n  w.noBorder = true;\n  \
        if (!w.fullScreen && !w.maximizeMode && !w.tile) w.frameGeometry = {{x: at.x + (at.width - width) / 2, y: at.y + (at.height - height) / 2, width: width, height: height}};\n}}\n\
        workspace.windowList().forEach(bare);\nworkspace.windowAdded.connect(bare);\n")
}

#[test]
fn a_bare_window_keeps_its_size() {
    let script = bare_script(7, "browsella");
    let (read, bare, resize) = (script.find("w.clientGeometry.width").unwrap(), script.find("w.noBorder = true").unwrap(), script.find("w.frameGeometry = {").unwrap());
    assert!(read < bare && bare < resize && script.contains("w.pid != 7") && script.contains("\"browsella\""));
}

/// Wayland on Plasma: CEF sets `remove_standard_frame` on Windows only, so Chromium asks KWin to
/// draw a title bar over Browsella's own on a frameless window. Ask KWin, through a script that
/// lasts for this desktop session only (nothing is saved), to leave this process's windows bare.
pub(super) fn hide_kwin_title_bars() {
    if !(crate::window_shape::wayland() && is_plasma()) { return; }
    std::thread::spawn(|| {
        // Scripts of Browsella processes that died without unloading theirs (a crash, a kill).
        if let Ok(entries) = std::fs::read_dir(kwin_script().1.parent().unwrap_or(std::path::Path::new("/"))) {
            for entry in entries.flatten() {
                let file = entry.file_name().to_string_lossy().into_owned();
                let Some(pid) = file.strip_prefix("browsella-frameless-").and_then(|f| f.strip_suffix(".js")).and_then(|p| p.parse::<u32>().ok()) else { continue };
                if std::path::Path::new(&format!("/proc/{pid}")).exists() { continue; }
                kwin_scripting("unloadScript", &[&format!("browsella-frameless-{pid}")]);
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let (name, path) = kwin_script();
        // This window's class: `browsella`, or a web app's own `browsella-app-…` (its title bar stayed).
        let class = crate::app_window_class();
        let script = bare_script(std::process::id(), &class);
        if std::fs::write(&path, script).is_err() { return; }
        if let Some(file) = path.to_str() { if kwin_scripting("loadScript", &[file, &name]) { kwin_scripting("start", &[]); } }
    });
}

/// Unloads `hide_kwin_title_bars`'s script at exit, if this process loaded one.
pub(super) fn release_kwin_title_bars() {
    if !(crate::window_shape::wayland() && is_plasma()) { return; }
    let (name, path) = kwin_script();
    if path.exists() { kwin_scripting("unloadScript", &[&name]); let _ = std::fs::remove_file(path); }
}

pub(super) fn is_plasma() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':')
        .any(|s| s.eq_ignore_ascii_case("KDE") || s.eq_ignore_ascii_case("Plasma"))
        || std::env::var_os("KDE_FULL_SESSION").is_some()
}

pub(super) fn desktop_default(set: bool, plasma: bool, run: impl Fn(&str, &[&str]) -> Option<String>) -> &'static str {
    if !plasma { return browser_default(set, run); }
    if set {
        // Pick up new desktop files before looking up the service by ID.
        run("kbuildsycoca6", &[]);
        if run("browsella-kde", &["--set"]).is_none() {
            // Plasma 5 or an older Qt/KF runtime.
            browser_default(true, &run);
        } else {
            // xdg-settings check also consults the HTML association.
            run("xdg-mime", &["default", BROWSER_ENTRY, "text/html"]);
        }
        let key = ["--file", "kdeglobals", "--group", "General", "--key", "BrowserApplication"];
        // Compatibility for apps still using the legacy KDE preference.
        if run("kwriteconfig6", &[&key[..], &["--notify", BROWSER_ENTRY]].concat()).is_none() {
            run("kwriteconfig5", &[&key[..], &[BROWSER_ENTRY]].concat());
        }
        if run("kbuildsycoca6", &["--noincremental"]).is_none() {
            run("kbuildsycoca5", &["--noincremental"]);
        }
    }
    if let Some(handlers) = run("browsella-kde", &["--get"]) {
        if handlers.lines().eq([BROWSER_ENTRY, BROWSER_ENTRY]) { return "default"; }
        return if set { "unverified" } else { "other" };
    }
    browser_default(false, run)
}

// Run off the CEF UI thread. Check both schemes, even on desktops where
// xdg-settings reports success without changing the actual link handlers.
pub(super) fn browser_default(set: bool, run: impl Fn(&str, &[&str]) -> Option<String>) -> &'static str {
    let query = |scheme: &str| {
        run("xdg-mime", &["query", "default", scheme]).filter(|s| !s.is_empty())
            .or_else(|| run("gio", &["mime", scheme])?.lines().next()?.split_once(": ").map(|(_, id)| id.trim().to_owned()))
    };
    if set {
        run("xdg-settings", &["set", "default-web-browser", BROWSER_ENTRY]);
        for scheme in WEB_SCHEMES {
            if query(scheme).as_deref() == Some(BROWSER_ENTRY) { continue; }
            run("xdg-mime", &["default", BROWSER_ENTRY, scheme]);
            if query(scheme).as_deref() != Some(BROWSER_ENTRY) {
                run("gio", &["mime", scheme, BROWSER_ENTRY]);
            }
        }
    }
    let handlers = WEB_SCHEMES.map(query);
    let default = if handlers.iter().all(Option::is_none) {
        run("xdg-settings", &["get", "default-web-browser"]).map(|s| s == BROWSER_ENTRY)
    } else {
        Some(handlers.iter().all(|h| h.as_deref() == Some(BROWSER_ENTRY)))
    };
    match default {
        Some(true) => "default",
        Some(false) if !set => "other",
        _ => "unverified",
    }
}

pub(super) fn user_data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// Best-effort raster->PNG conversion via python3/PIL when present
/// (desktop icon themes need PNG; JPEG favicons are common).
pub(super) fn raster_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if bytes.starts_with(b"\x89PNG") { return Some(bytes.to_vec()); }
    let mut child = crate::command("python3")
        .args(["-c", "import sys;from PIL import Image;import io;Image.MAX_IMAGE_PIXELS=16777216;im=Image.open(io.BytesIO(sys.stdin.buffer.read()));im.convert('RGBA').save(sys.stdout.buffer,'PNG')"])
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .spawn().ok()?;
    child.stdin.as_mut()?.write_all(bytes).ok()?;
    let out = child.wait_with_output().ok()?;
    (out.status.success() && out.stdout.starts_with(b"\x89PNG")).then_some(out.stdout)
}

/// Download a web-app icon: bounded size and time, http(s) only, redirects
/// capped. Runs on the install worker thread, never the UI thread.
pub(super) fn fetch_icon_bytes(url: &str) -> Option<Vec<u8>> {
    if !url.starts_with("https://") && !url.starts_with("http://") { return None; }
    if url::Url::parse(url).ok().is_none_or(|u| u.host().is_none_or(|h| is_local_host(&h))) { return None; }
    let out = crate::command("curl")
        .args(["-fsSL", "--max-time", "6", "--max-filesize", "4000000", "--max-redirs", "4", "--proto", "=http,https", "--", url])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .output().ok()?;
    (out.status.success() && !out.stdout.is_empty() && out.stdout.len() <= 4_000_000).then_some(out.stdout)
}

/// This machine or the local network: a site's icon address must not reach in there.
fn is_local_host(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(name) => { let name = name.trim_end_matches('.').to_ascii_lowercase(); name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local") || name.ends_with(".internal") || !name.contains('.') }
        url::Host::Ipv4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64,
        url::Host::Ipv6(ip) => ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local() || ip.to_ipv4_mapped().is_some_and(|v4| is_local_host(&url::Host::Ipv4(v4))),
    }
}

pub(super) fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with("<svg") || head.starts_with("<?xml")) && String::from_utf8_lossy(bytes).contains("<svg")
}

/// Every hicolor location an app icon can occupy.
pub(super) fn web_app_icon_paths(data_home: &std::path::Path, class: &str) -> Vec<PathBuf> {
    let hicolor = data_home.join("icons/hicolor");
    let mut paths: Vec<PathBuf> = web_app::ICON_SIZES.iter()
        .map(|s| hicolor.join(format!("{s}x{s}/apps/{class}.png"))).collect();
    paths.push(hicolor.join(format!("scalable/apps/{class}.svg")));
    paths
}

/// An installed app's scope; records from before scopes were stored use
/// the manifest default (the start URL's folder).
pub(super) fn app_scope(app: &session::WebApp) -> String {
    if !app.scope.is_empty() { return app.scope.clone(); }
    Url::parse(&app.url).map(|u| web_app::default_scope(&u).to_string()).unwrap_or_default()
}

/// Browser processes of a running web app (subprocesses carry --type=
/// and exit with it). Matches the app id, or the URL for pre-id entries.
pub(super) fn web_app_pids(slug: &str, url: &str) -> Vec<i32> {
    let id_arg = format!("--browsella-app-id={slug}");
    let url_arg = format!("--browsella-app-url={url}");
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten().filter_map(|entry| entry.file_name().to_string_lossy().parse::<i32>().ok())
        .filter(|pid| *pid as u32 != std::process::id())
        .filter(|pid| {
            let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return false };
            let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
            let has = |needle: &str| args.iter().any(|a| *a == needle.as_bytes());
            !args.iter().any(|a| a.starts_with(b"--type=")) && (has(&id_arg) || has(&url_arg))
        }).collect()
}

pub(super) fn remove_web_app_files(data_home: &std::path::Path, slug: &str) {
    let class = web_app::class_for(slug);
    let _ = std::fs::remove_file(data_home.join(format!("applications/{class}.desktop")));
    for path in web_app_icon_paths(data_home, &class) { let _ = std::fs::remove_file(path); }
}

/// Icon + desktop entry for an installed app (worker thread). The icon is
/// the best candidate that downloads and decodes: SVG goes to scalable/,
/// a raster to the hicolor size it actually has (never a 16 px favicon
/// filed as 512 px). The page favicon is next, a letter tile last.
/// Ok(Some(note)) when the site's own icon could not be used, saying why.
pub(super) fn write_web_app_files(data_home: &std::path::Path, exe: &std::path::Path, plan: &web_app::Plan, favicon: Option<&str>) -> Result<Option<String>, String> {
    let class = web_app::class_for(&plan.slug);
    for path in web_app_icon_paths(data_home, &class) { let _ = std::fs::remove_file(path); }
    let hicolor = data_home.join("icons/hicolor");
    let mut placed = false;
    let (mut not_downloaded, mut not_converted) = (0, 0);
    for url in plan.icons.iter().take(6) {
        let Some(bytes) = fetch_icon_bytes(url) else { not_downloaded += 1; continue };
        if looks_like_svg(&bytes) {
            write_atomic(&hicolor.join(format!("scalable/apps/{class}.svg")), &bytes)?;
            placed = true;
            break;
        }
        let Some(png) = raster_to_png(&bytes) else { not_converted += 1; continue };
        let Some((w, h)) = web_app::png_size(&png) else { continue };
        let edge = web_app::icon_dir_size(w.min(h));
        write_atomic(&hicolor.join(format!("{edge}x{edge}/apps/{class}.png")), &png)?;
        placed = true;
        break;
    }
    let mut note = None;
    if !placed {
        let favicon_png = favicon.and_then(|d| d.strip_prefix("data:"))
            .and_then(|rest| rest.split_once(','))
            .and_then(|(_, b64)| extensions::base64_decode(b64))
            .and_then(|bytes| raster_to_png(&bytes));
        let fallback = if let Some((png, (w, h))) = favicon_png.and_then(|p| { let size = web_app::png_size(&p)?; Some((p, size)) }) {
            let edge = web_app::icon_dir_size(w.min(h));
            write_atomic(&hicolor.join(format!("{edge}x{edge}/apps/{class}.png")), &png)?;
            "the page's small tab icon"
        } else {
            let tile = web_app::letter_tile_svg(&plan.name, plan.theme_color.as_deref());
            write_atomic(&hicolor.join(format!("scalable/apps/{class}.svg")), tile.as_bytes())?;
            "a letter icon"
        };
        let why = if not_converted > 0 {
            "its icon isn't a PNG or SVG, and converting it needs python3 with Pillow"
        } else if not_downloaded > 0 {
            "its icon couldn't be downloaded"
        } else {
            "the site doesn't list an app icon"
        };
        eprintln!("browsella: web app {}: using {fallback}: {why}", plan.slug);
        note = Some(format!("It uses {fallback} because {why}."));
    }
    let entry = web_app::desktop_entry(&exe.to_string_lossy(), plan);
    write_atomic(&data_home.join(format!("applications/{class}.desktop")), entry.as_bytes())?;
    refresh_desktop_databases(&data_home.to_path_buf());
    Ok(note)
}

impl Shell {
    /// Install the active tab's site as a web app. The plan comes from the
    /// manifest Chromium itself fetched from the page's `<link rel=manifest>`
    /// (page_traits), falling back to page metadata. Icon download, desktop
    /// entry and icon files run on a worker thread; the record, session and
    /// app launch happen back on the UI thread (Pending::WebAppInstalled).
    pub(super) fn install_web_app(&mut self) -> Option<()> {
        if self.web_app_status.as_ref().is_some_and(|(state, _)| state == "installing") { return Some(()); }
        let tab = self.tabs.get(self.active)?.clone();
        let browser = tab.browser()?;
        let url = CefString::from(&browser.main_frame()?.url()).to_string();
        if web_url(&url).is_none() {
            self.web_app_status = Some(("error".into(), "Only web pages can be installed as apps.".into()));
            return None;
        }
        // "Open app window" (the UI matches installed apps by scope, as here):
        // open the installed app instead of installing a second one.
        if let Some(app) = self.web_apps.iter().find(|a| web_app::in_scope(&app_scope(a), &url)).cloned() {
            let scope = app_scope(&app);
            self.web_app_status = Some(if self.launch_web_app(&app.slug, &app.url, &scope, &app.name) {
                ("installed".into(), app.name)
            } else {
                ("error".into(), format!("Couldn’t open {}. Open it from your app launcher.", app.name))
            });
            return Some(());
        }
        let (manifest_raw, mut meta) = page_traits::install_info(&browser).unwrap_or_default();
        if meta.title.trim().is_empty() {
            meta.title = TITLES.with_borrow(|titles| titles.get(&browser.identifier()).cloned()).unwrap_or_default();
        }
        let manifest = manifest_raw.as_ref().and_then(|(murl, data)| web_app::parse_manifest(murl, &url, data));
        let Some(mut plan) = web_app::plan(&url, manifest.as_ref(), &meta) else { return None };
        // Reinstalling an app recorded under an older slug keeps that slug
        // (and with it the signed-in profile and pinned launcher).
        // A different app that happens to share the slug gets its own.
        if let Some(existing) = self.web_apps.iter().find(|a| a.url == plan.start_url) {
            plan.slug = existing.slug.clone();
        } else if self.web_apps.iter().any(|a| a.slug == plan.slug && app_scope(a) != plan.scope) {
            plan.slug = web_app::distinct_slug(&plan.slug, &plan.start_url);
        }
        if REMOVING_APPS.lock().is_ok_and(|r| r.contains(&plan.slug)) {
            self.web_app_status = Some(("error".into(), format!("{} is still being removed. Try again in a moment.", plan.name)));
            return None;
        }
        if !self.web_apps.iter().any(|a| a.slug == plan.slug) && self.web_apps.len() >= 64 {
            self.web_app_status = Some(("error".into(), "You have 64 apps installed. Remove one to install another.".into()));
            return None;
        }
        // Desktop-entry executable: the AppImage path when running from one
        // (current_exe would be the volatile mount copy).
        let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
            .or_else(|| std::env::current_exe().ok())?;
        let favicon = favicon_for(browser.identifier());
        let Some(data_home) = user_data_home() else {
            self.web_app_status = Some(("error".into(), "No home directory to install apps into.".into()));
            return None;
        };
        self.web_app_status = Some(("installing".into(), plan.name.clone()));
        std::thread::spawn(move || {
            // A panic here must still report back, or "installing" never clears.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                write_web_app_files(&data_home, &exe, &plan, favicon.as_deref())
            })).unwrap_or_else(|_| Err("the installer stopped unexpectedly".into()));
            let (ok, note, error) = match outcome { Ok(note) => (true, note, None), Err(e) => (false, None, Some(e)) };
            let payload = json!({
                "ok": ok, "error": error.unwrap_or_default(), "note": note.unwrap_or_default(),
                "slug": plan.slug, "name": plan.name, "url": plan.start_url, "scope": plan.scope,
                "exe": exe.to_string_lossy(),
                "shortcuts": plan.shortcuts.iter().map(|(n, u)| json!({"name": n, "url": u})).collect::<Vec<_>>(),
            }).to_string();
            post_task(ThreadId::UI, Some(&mut WebAppInstalled::new(payload)));
        });
        Some(())
    }

    /// Launch (or, if it is already running, focus) an app window: the
    /// app's own profile turns a second launch into an activation.
    pub(super) fn launch_web_app(&self, slug: &str, url: &str, scope: &str, name: &str) -> bool {
        // The AppImage itself when running from one (not its mount copy).
        let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
            .or_else(|| std::env::current_exe().ok()) else { return false };
        let mut cmd = crate::command(exe);
        if let Some(platform) = crate::window_shape::platform_arg() { cmd.arg(platform); }
        cmd.arg(format!("--browsella-app-id={slug}"))
            .arg(format!("--browsella-app-url={url}"))
            .arg(format!("--browsella-app-scope={scope}"))
            .arg(format!("--browsella-app-name={name}"));
        if self.style == RuntimeStyle::CHROME { cmd.arg("--browsella-style=chrome"); }
        if !self.frameless { cmd.arg("--browsella-decorated"); }
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        spawn_detached(&mut cmd)
    }

    /// Worker result for install_web_app (UI thread).
    pub(super) fn finish_web_app_install(&mut self, payload: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else { return };
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
        let (slug, name, url, scope) = (text("slug"), text("name"), text("url"), text("scope"));
        if v.get("ok").and_then(|x| x.as_bool()) != Some(true) || !web_app::valid_slug(&slug) {
            self.web_app_status = Some(("error".into(), format!("Couldn’t install {name}: {}", text("error"))));
            return;
        }
        let shortcuts: Vec<session::WebAppShortcut> = v.get("shortcuts").and_then(|s| s.as_array()).into_iter().flatten()
            .filter_map(|s| Some(session::WebAppShortcut { name: s.get("name")?.as_str()?.to_owned(), url: s.get("url")?.as_str()?.to_owned() }))
            .collect();
        if let Some(existing) = self.web_apps.iter_mut().find(|a| a.slug == slug) {
            existing.name = name.clone();
            existing.url = url.clone();
            existing.shortcuts = shortcuts;
            existing.scope = scope.clone();
        } else {
            self.web_apps.push(session::WebApp { slug: slug.clone(), name: name.clone(), url: url.clone(), shortcuts, scope: scope.clone() });
        }
        self.save_session(false);
        // Launch (or, if it is already running, focus) the app window: the
        // app's own profile turns a second launch into an activation.
        let note = text("note");
        self.web_app_status = Some(if self.launch_web_app(&slug, &url, &scope, &name) {
            if note.is_empty() { ("installed".into(), name) } else { ("warning".into(), format!("{name} is installed. {note}")) }
        } else {
            ("error".into(), format!("{name} was installed but its window couldn’t be opened. Open it from your app launcher."))
        });
    }

    /// Remove an installed web app: stop its running window, delete its
    /// desktop entry, icons, and per-app profile storage, drop the record.
    pub(super) fn remove_web_app(&mut self, slug: &str) -> Option<()> {
        if !web_app::valid_slug(slug) { return None; }
        let record = self.web_apps.iter().find(|a| a.slug == slug)?.clone();
        let pids = web_app_pids(slug, &record.url);
        if let Ok(mut removing) = REMOVING_APPS.lock() { removing.push(slug.to_owned()); }
        let slug_owned = slug.to_owned();
        // Off the UI thread: the app must have exited before its profile is
        // deleted, or the dying process writes it back as an orphan.
        std::thread::spawn(move || {
            stop_processes(&pids, std::time::Duration::from_secs(5));
            if let Some(data_home) = user_data_home() {
                remove_web_app_files(&data_home, &slug_owned);
                refresh_desktop_databases(&data_home);
            }
            // Chromium keeps the profile's cache under ~/.cache.
            for (variable, folder) in [("XDG_CONFIG_HOME", ".config"), ("XDG_CACHE_HOME", ".cache")] {
                let root = std::env::var_os(variable).map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(folder)));
                if let Some(root) = root { let _ = std::fs::remove_dir_all(root.join("browsella-apps").join(&slug_owned)); }
            }
            if let Ok(mut removing) = REMOVING_APPS.lock() { removing.retain(|s| *s != slug_owned); }
        });
        self.web_apps.retain(|a| a.slug != slug);
        self.save_session(false);
        Some(())
    }
}

/// The desktop's Downloads folder (xdg-user-dirs), else ~/Downloads.
pub fn downloads_folder() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), Into::into);
    let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|text| downloads_in(&text, &home));
    Some(named.unwrap_or_else(|| home.join("Downloads")))
}

fn downloads_in(user_dirs: &str, home: &std::path::Path) -> Option<std::path::PathBuf> {
    let value = user_dirs.lines().find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR=\"")?.strip_suffix('"'))?;
    let path = match value.strip_prefix("$HOME") { Some(rest) => home.join(rest.trim_start_matches('/')), None => value.into() };
    // "$HOME/" itself is how xdg-user-dirs says "none".
    (path.is_absolute() && path != home && path.as_os_str() != home.join("").as_os_str()).then_some(path)
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn downloads_folder_follows_the_desktop() {
        let find = |text: &str| super::downloads_in(text, std::path::Path::new("/home/a")).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(find("# x\nXDG_DESKTOP_DIR=\"$HOME/D\"\nXDG_DOWNLOAD_DIR=\"$HOME/Laste ned\"\n").as_deref(), Some("/home/a/Laste ned"));
        assert_eq!(find("XDG_DOWNLOAD_DIR=\"/data/dl\"").as_deref(), Some("/data/dl"));
        for none in ["XDG_DOWNLOAD_DIR=\"$HOME/\"", "XDG_DOWNLOAD_DIR=\"relative\"", ""] { assert_eq!(find(none), None); }
    }

    #[test]
    fn icons_never_come_from_this_machine_or_the_lan() {
        let local = |u: &str| url::Url::parse(u).unwrap().host().is_none_or(|h| super::is_local_host(&h));
        for u in ["http://127.0.0.1/a.png", "http://192.168.1.1/a.png", "http://[::1]/x", "http://router/x", "http://nas.local/x", "http://10.0.0.5/x", "http://100.64.1.1/x", "http://[::ffff:10.0.0.1]/x"] {
            assert!(local(u), "{u}");
        }
        for u in ["https://cdn.example.com/icon.png", "https://8.8.8.8/i.png"] { assert!(!local(u), "{u}"); }
    }
}
