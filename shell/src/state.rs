// SPDX-License-Identifier: GPL-3.0-or-later
//! What the toolbar and menus are told, and when.
use super::*;
use std::{hash::{DefaultHasher, Hash, Hasher}, sync::atomic::AtomicBool};

const WATCH_MS: i64 = 250;
static SOON: AtomicBool = AtomicBool::new(false);

wrap_task! {
    // The shell looks for changes itself and wakes the toolbar and menus only
    // when there is one; `state()` also saves and closes cards on a page click.
    pub struct Watch { repeat: bool }
    impl Task {
        fn execute(&self) {
            if !self.repeat { SOON.store(false, Ordering::Relaxed); }
            let open = SHELL.with(|cell| {
                let Ok(mut slot) = cell.try_borrow_mut() else { return true };
                let Some(shell) = slot.as_mut() else { return false };
                if CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 { return true; }
                let Some(state) = shell.dispatch(Command::State) else { return true };
                let mut hasher = DefaultHasher::new();
                state.hash(&mut hasher);
                if shell.told.replace(hasher.finish()) != hasher.finish() {
                    let _ = shell.chrome_event("state");
                    shell.popover_event("state");
                }
                true
            });
            drain_pending();
            if self.repeat && open { post_delayed_task(ThreadId::UI, Some(&mut Watch::new(true)), WATCH_MS); }
        }
    }
}

/// Something the toolbar shows changed: look now, not at the next check. Any thread.
pub(super) fn changed() {
    if !SOON.swap(true, Ordering::Relaxed) { post_delayed_task(ThreadId::UI, Some(&mut Watch::new(false)), 16); }
}

impl Shell {
    /// Changes whenever `lists()` would. Lists are large and change seldom, so
    /// the state carries only this and the toolbar asks for them when it differs.
    fn lists_rev(&mut self) -> String {
        let mut hasher = DefaultHasher::new();
        (&self.history, &self.bookmarks, &self.start_shortcuts, network_blocker::custom_filters(), network_blocker::allowed_sites()).hash(&mut hasher);
        for (dir, meta) in &self.ext_meta_cache { (dir, &meta.version, &meta.name).hash(&mut hasher); }
        (&self.disabled_extensions, &self.unapproved_extensions, &self.loaded_extensions, &self.pinned_extensions).hash(&mut hasher);
        for source in self.cached_import_sources() { (source.id, source.bookmarks, source.history).hash(&mut hasher); }
        format!("{:x}", hasher.finish()) // text: a u64 does not fit a JS number
    }

    pub(super) fn lists(&mut self) -> String {
        let extensions: Vec<_> = self.ext_meta_cache.iter().map(|(dir, meta)| {
            let enabled = !self.disabled_extensions.contains(dir) && !self.unapproved_extensions.contains(dir);
            let loaded = self.loaded_extensions.contains(dir);
            json!({
                "dir": dir, "id": &meta.id, "name": &meta.name, "version": &meta.version,
                "icon": &meta.icon, "popup": &meta.popup, "options": &meta.options,
                "permissions": &meta.permissions,
                "pinned": self.pinned_extensions.contains(dir),
                "enabled": enabled, "loaded": loaded,
                "unapproved": self.unapproved_extensions.contains(dir),
            })
        }).collect();
        json!({"rev": self.lists_rev(), "history": self.history, "bookmarks": self.bookmarks, "extensions": extensions,
            "importSources": self.cached_import_sources().iter().map(|s| json!({"id": s.id, "label": s.label, "bookmarks": s.bookmarks, "history": s.history})).collect::<Vec<_>>(),
            "startShortcuts": self.start_shortcuts,
            "customFilters": network_blocker::custom_filters(), "blockingAllowedSites": network_blocker::allowed_sites()}).to_string()
    }

    pub(super) fn state(&mut self) -> Option<String> {
        self.vault_ready();
        let active = self.tabs.get(self.active)?.browser()?;
        let tabs: Vec<_> = self.tabs.iter().filter_map(|view| {
            let browser = view.browser()?;
            let url = tab_url(&browser)?;
            let title = TITLES.with_borrow(|titles| titles.get(&browser.identifier()).cloned());
            let failed = LOAD_FAILED.with_borrow(|failed| failed.contains(&browser.identifier()));
            let muted = browser.host().is_some_and(|host| host.is_audio_muted() != 0);
            Some(json!({"id": browser.identifier(), "url": url, "pendingUrl": pending_url(&browser), "title": title, "failed": failed, "crashed": content_requests::crashed(browser.identifier()),
                "pinned": self.pinned.contains(&browser.identifier()), "group": self.tab_group.get(&browser.identifier()), "workspace": self.tab_workspace.get(&browser.identifier()).copied().unwrap_or(0), "muted": muted, "frozen": tab_freezer::is_frozen(browser.identifier()),
                "loading": browser.is_loading() != 0, "favicon": favicon_for(browser.identifier()),
                "failedUrl": content_requests::failed_url(browser.identifier())}))
        }).collect();
        self.save_session(false);
        let scale = (window_shape::scale_for(self.window.window_handle(), self.window.size().width) * 1000.0).round() as u32;
        if START_SCALE.swap(scale, Ordering::Relaxed) != scale { self.reload_start_tabs(); }
        let zoom = 100.0 * 1.2_f64.powf(active.host()?.zoom_level());
        // Ctrl+wheel zoom changes the level natively: keep the start
        // background's counter-zoom in step (state polls see every change).
        thread_local! { static START_ZOOM: std::cell::Cell<(i32, i64)> = const { std::cell::Cell::new((-1, 100)) }; }
        if let Some(frame) = active.main_frame().filter(|f| CefString::from(&f.url()).to_string().starts_with(START)) {
            let key = (active.identifier(), zoom.round() as i64);
            if START_ZOOM.with(|c| c.replace(key)) != key { apply_start_zoom(&frame, active.host()?.zoom_level()); }
        }
        let matches = MATCHES.with_borrow(|results| results.get(&active.identifier()).copied());
        // Extension meta (manifest + locales + icon bytes) is cached across
        // state builds — re-reading it per poll was the top idle cost.
        if self.ext_meta_cache.len() != self.extensions.len()
            || self.ext_meta_cache.iter().zip(self.extensions.iter()).any(|((d, _), cur)| d != cur) {
            self.ext_meta_cache = self.extensions.iter()
                .map(|dir| (dir.clone(), extensions::read_extension_meta(dir))).collect();
        }
        let needs_restart = self.extensions.iter().any(|dir| {
            let enabled = !self.disabled_extensions.contains(dir) && !self.unapproved_extensions.contains(dir);
            let loaded = self.loaded_extensions.contains(dir);
            enabled != loaded
        });
        let site_permissions = {
            let origin = active.main_frame().and_then(|f| web_url(&CefString::from(&f.url()).to_string()))
                .map(|u| u.origin().ascii_serialization()).unwrap_or_default();
            let prefix = format!("{origin}|");
            self.site_permissions.iter().filter_map(|(key, answer)| Some((key.strip_prefix(&prefix)?.to_owned(), json!(answer))))
                .collect::<serde_json::Map<_, _>>()
        };
        let traits = page_traits::get(&active);
        // Names only: passwords stay here until one is picked.
        let logins = active.main_frame().and_then(|frame| login_origin(&frame)).map_or_else(Vec::new, |origin|
            self.passwords.iter().filter(|p| passwords::on() && p.origin == origin).map(|p| p.username.clone()).take(20).collect::<Vec<_>>());
        Some(json!({"tabs": tabs, "zoomPercent": zoom.round(), "findMatches": matches,
            "permission": self.askers().iter().map(content_requests::prompts).find(|p| !p.is_null()), "downloads": content_requests::downloads(), "askWhereToSave": content_requests::ask_where(),
            "rev": self.lists_rev(),
            "extensionInstall": extensions::current_install(),
            "needsRestart": needs_restart,
            "extensionsDir": self.extensions_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "importResult": self.import_result,
            "canReopenClosed": !self.closed_tabs.is_empty(), "groups": self.groups, "splitId": self.split_shown(), "isPrivate": self.private,
            "blockingEnabled": network_blocker::enabled(),
            "blockingAllowedHere": active.main_frame().is_some_and(|f| network_blocker::allowed_on(&CefString::from(&f.url()).to_string())),
            "blockedTotal": network_blocker::blocked(),
            "reduceGlass": self.appearance_vars.contains_key("--k-reduced"), "performanceSaver": tab_freezer::saver(), "passwordManagerOff": !passwords::on(),
            "tabFreezeMinutes": tab_freezer::minutes(),
            "tabFreezeExclusions": tab_freezer::exclusions(),
            "workspaces": self.workspaces, "workspace": self.workspace.get(),
            "omni": {"query": self.omni_query, "open": self.omni_open, "index": self.omni_index},
            "blockedRequests": network_blocker::blocked_for(active.identifier()), "shortcuts": self.shortcuts,
            "restoreTabs": self.restore_tabs,
            "autoUpdate": self.auto_update,
            "nativeWayland": window_shape::native_wayland_chosen(), "wayland": window_shape::wayland(), "waylandSession": window_shape::wayland_session(),
            "platformForced": window_shape::platform_arg().is_some() && !window_shape::wayland_failed(), "waylandFailed": window_shape::wayland_failed(),
            "sitePermissions": site_permissions, "logins": logins,
            "extPopupOpen": self.ext_popup.is_some(), "ask": asks::card(),
            "extPopupDir": if self.ext_popup.is_some() { self.ext_popup_dir.clone() } else { None },
            "activeId": active.identifier(), "downloadsDir": self.downloads_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "canGoBack": active.can_go_back()!=0,
            "canGoForward": active.can_go_forward()!=0,
            "readable": !content_requests::owns_error(active.identifier())
                && active.main_frame().is_some_and(|frame| web_url(&CefString::from(&frame.url()).to_string()).is_some()),
            "readerOpenTab": reader_view::open_tab(),
            "pictureInPicture": pip::playing(active.identifier()),
            "installable": traits.0, "article": traits.1,
            "appName": self.app_name, "webApps": self.web_apps,
            "appInstall": self.web_app_status.as_ref().map(|(state, text)| json!({"state": state, "text": text})),
            "appIcon": self.app_name.as_ref().and_then(|_| favicon_for(active.identifier())
                .or_else(|| HOST_FAVICONS.lock().ok().and_then(|m| {
                    let url = CefString::from(&active.main_frame()?.url()).to_string();
                    let host = Url::parse(&url).ok()?.host_str()?.to_owned();
                    m.get(&host).cloned()
                }))),
            "customFrame": self.frameless, "maximized": self.window.is_maximized()!=0}).to_string())
    }
}
