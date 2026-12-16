// SPDX-License-Identifier: GPL-3.0-or-later
//! Plasma's file picker, attached to the window that asked. Chromium reaches it
//! through the desktop portal, whose Wayland window can't belong to our X11 one,
//! so a click on Browsella buried it. Without kdialog, Chromium's way stays.
use cef::*;
use std::{os::unix::process::{CommandExt, ExitStatusExt}, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Mutex};

/// The picker's size in scaled pixels, shrunk to fit a smaller window.
const DIALOG: (f64, f64) = (880.0, 600.0);
static LAST_SAVE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

unsafe extern "C" { fn prctl(option: i32, ...) -> i32; }

wrap_task! {
    struct Picked { callback: FileDialogCallback, paths: Vec<String> }
    impl Task {
        fn execute(&self) {
            if self.paths.is_empty() { return self.callback.cancel(); }
            let mut list = CefStringList::new();
            for path in &self.paths { list.append(path); }
            self.callback.cont(Some(&mut list));
        }
    }
}

/// One "Accepted files" line. The extensions come from the page, so anything
/// kdialog could read as syntax is dropped.
fn filter(extensions: &[String]) -> Option<String> {
    let globs: Vec<String> = extensions.iter().flat_map(|e| e.split(';'))
        .map(|e| e.trim_start_matches('.')).filter(|e| !e.is_empty() && e.chars().all(|c| c.is_alphanumeric() || "._-+".contains(c)))
        .map(|e| format!("*.{e}")).collect();
    (!globs.is_empty()).then(|| format!("Accepted files ({})\nAll files (*)", globs.join(" ")))
}

/// `downloads`: the folder chosen in Settings.
fn start_path(default: &str, save: bool, downloads: Option<PathBuf>) -> PathBuf {
    // Downloads arrive as /tmp/<name>: only the name means anything there.
    let default = Path::new(default);
    let default = if save { default.file_name().map_or(default, Path::new) } else { default };
    if default.is_absolute() { return default.into(); }
    let last = if save { LAST_SAVE_DIR.lock().ok().and_then(|dir| dir.clone()).or(downloads.filter(|dir| dir.is_dir())) } else { None };
    let dir = last.or_else(|| {
        let out = Command::new("xdg-user-dir").arg("DOWNLOAD").output().ok()?;
        Some(PathBuf::from(String::from_utf8(out.stdout).ok()?.trim())).filter(|dir| dir.is_dir())
    }).or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_else(|| "/".into());
    dir.join(default)
}

wrap_dialog_handler! {
    pub struct FilePicker;
    impl DialogHandler {
        fn on_file_dialog(&self, browser: Option<&mut Browser>, mode: FileDialogMode, title: Option<&CefString>,
                default_file_path: Option<&CefString>, _filters: Option<&mut CefStringList>,
                accept_extensions: Option<&mut CefStringList>, _descriptions: Option<&mut CefStringList>,
                callback: Option<&mut FileDialogCallback>) -> i32 {
            let Some(callback) = callback.cloned() else { return 0 };
            let installed = std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("kdialog").is_file()));
            let host = browser_view_get_for_browser(browser).and_then(|view| view.window());
            let window = host.as_ref().map_or(0, |window| window.window_handle());
            let dip_width = host.as_ref().map_or(0, |window| window.size().width);
            if !super::is_plasma() || !installed || window == 0 { return 0; }
            let save = mode == FileDialogMode::SAVE;
            let verb = if save { "--getsavefilename" } else if mode == FileDialogMode::OPEN_FOLDER { "--getexistingdirectory" } else { "--getopenfilename" };
            let default = default_file_path.map(|path| path.to_string()).unwrap_or_default();
            let title = title.map(|title| title.to_string()).filter(|title| !title.is_empty())
                .unwrap_or_else(|| if save { "Save file" } else if mode == FileDialogMode::OPEN_FOLDER { "Choose folder" } else { "Open file" }.into());
            let extensions: Vec<String> = accept_extensions.map(std::mem::take).into_iter().flatten().collect();
            let mut kdialog = Command::new("kdialog");
            super::own_fds_only(&mut kdialog);
            // xcb: only an X11 window can be attached to ours.
            kdialog.env("QT_QPA_PLATFORM", "xcb").stdin(Stdio::null()).stderr(Stdio::null())
                .arg(format!("--attach={window}")).arg(format!("--title={title}")).arg("--icon=browsella");
            // Over the middle of Browsella's window, on its screen: left alone, KWin could put it on another monitor.
            if let Some((x, y, w, h)) = super::window_shape::screen_rect(window) {
                // Qt takes the geometry in its own (scaled) pixels, which match CEF's.
                let scale = super::window_shape::scale_for(window, dip_width).max(0.5);
                let (dw, dh) = (DIALOG.0.min(w as f64 / scale), DIALOG.1.min(h as f64 / scale));
                let (left, top) = ((x as f64 / scale + (w as f64 / scale - dw) / 2.0).round(), (y as f64 / scale + (h as f64 / scale - dh) / 2.0).round());
                kdialog.arg("--geometry").arg(format!("{}x{}+{left}+{top}", dw.round(), dh.round()));
            }
            if mode == FileDialogMode::OPEN_MULTIPLE { kdialog.args(["--multiple", "--separate-output"]); }
            let downloads = super::content_requests::default_dir();
            std::thread::spawn(move || {
                kdialog.arg(verb).arg(start_path(&default, save, downloads));
                if let Some(filter) = filter(&extensions).filter(|_| verb == "--getopenfilename") { kdialog.arg(filter); }
                // Quitting Browsella closes the picker (PR_SET_PDEATHSIG, SIGTERM).
                unsafe { kdialog.pre_exec(|| { prctl(1, 15usize); Ok(()) }); }
                let out = kdialog.output();
                if let Some(signal) = out.as_ref().ok().and_then(|out| out.status.signal()) { eprintln!("Browsella: file picker died ({signal})"); }
                let paths: Vec<String> = out.ok().filter(|out| out.status.success())
                    .map(|out| String::from_utf8_lossy(&out.stdout).lines().filter(|line| line.starts_with('/')).map(str::to_owned).collect())
                    .unwrap_or_default();
                if let (true, Some(dir), Ok(mut last)) = (save, paths.first().and_then(|path| Path::new(path).parent()), LAST_SAVE_DIR.lock()) {
                    *last = Some(dir.into());
                }
                post_task(ThreadId::UI, Some(&mut Picked::new(callback, paths)));
            });
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::filter;

    #[test]
    fn page_extensions_cannot_add_picker_syntax() {
        let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(filter(&list(&[".png;.jpg", ".tar.gz"])).unwrap(), "Accepted files (*.png *.jpg *.tar.gz)\nAll files (*)");
        assert_eq!(filter(&list(&["", ".a)\n(*", "--x y"])), None);
    }
}
