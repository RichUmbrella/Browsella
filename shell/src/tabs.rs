// SPDX-License-Identifier: GPL-3.0-or-later
//! Opening, closing, moving and showing tabs.
use super::*;

pub(super) fn find_after(tabs: &[BrowserView], id: i32) -> Option<usize> {
    tabs.iter().position(|t| t.browser().is_some_and(|b| b.identifier() == id))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Await { Asleep, Waking, Typed }
thread_local! {
    /// Addresses a tab does not show yet: a restored tab nobody opened so far,
    /// or what the user just typed. Dropped when a page arrives.
    static AWAITED: RefCell<BTreeMap<i32, (Await, String, std::time::Instant)>> = const { RefCell::new(BTreeMap::new()) };
}

fn await_url(id: i32, kind: Await, url: &str) {
    AWAITED.with_borrow_mut(|all| { all.insert(id, (kind, url.to_owned(), std::time::Instant::now())); });
}

/// Apart from the scheme (https upgrades) and the part after `#`.
fn same_page(a: &str, b: &str) -> bool {
    let core = |url: &str| url.split('#').next().and_then(|url| url.split_once("://")).map(|(_, rest)| rest.to_owned());
    core(a) == core(b)
}

/// The user sent this tab to `url`; the address bar shows it at once.
pub(super) fn typed_url(id: i32, url: &str) { await_url(id, Await::Typed, url); }

/// The restored tab on screen already loads `url`: kept until its page arrives, or quitting
/// while it waits (for a login, say) would lose the tab.
pub(super) fn opening_url(id: i32, url: &str) { await_url(id, Await::Waking, url); }

/// A page arrived, or the load was given up.
pub(crate) fn url_arrived(id: i32) {
    AWAITED.with_borrow_mut(|all| { if all.get(&id).is_some_and(|(kind, ..)| *kind != Await::Asleep) { all.remove(&id); } });
}

/// The tab starts loading `url`. If that isn't what was typed, the page itself
/// went elsewhere, and must not keep the typed address above its content.
pub(crate) fn heads_for(id: i32, url: &str) {
    AWAITED.with_borrow_mut(|all| { if all.get(&id).is_some_and(|(kind, typed, _)| *kind == Await::Typed && !same_page(typed, url)) { all.remove(&id); } });
}

/// What the address bar shows while a typed address loads.
pub(super) fn pending_url(browser: &Browser) -> Option<String> {
    let (_, url, at) = AWAITED.with_borrow(|all| all.get(&browser.identifier()).filter(|(kind, ..)| *kind == Await::Typed).cloned())?;
    // No longer loading and nothing arrived: a download, or nothing to show.
    if browser.is_loading() == 0 && at.elapsed().as_millis() > 500 { url_arrived(browser.identifier()); return None; }
    Some(url)
}

/// The tab's address, also while it waits to be opened.
pub(super) fn tab_url(browser: &Browser) -> Option<String> {
    AWAITED.with_borrow(|all| all.get(&browser.identifier()).filter(|(kind, ..)| *kind != Await::Typed).map(|(_, url, _)| url.clone()))
        .or_else(|| Some(CefString::from(&browser.main_frame()?.url()).to_string()))
}

/// Stop on a restored tab that is still opening: it sleeps again, keeping its address.
pub(super) fn doze(id: i32) {
    AWAITED.with_borrow_mut(|all| { if let Some((kind, ..)) = all.get_mut(&id) { if *kind == Await::Waking { *kind = Await::Asleep; } } });
}

/// Reload on a restored tab whose page hasn't arrived: starts it again. False for any other tab.
pub(super) fn wake_again(browser: &Browser) -> bool {
    doze(browser.identifier());
    let asleep = AWAITED.with_borrow(|all| all.get(&browser.identifier()).is_some_and(|(kind, ..)| *kind == Await::Asleep));
    if asleep { wake(browser); }
    asleep
}

fn wake(browser: &Browser) {
    let url = AWAITED.with_borrow_mut(|all| {
        let (kind, url, _) = all.get_mut(&browser.identifier()).filter(|(kind, ..)| *kind == Await::Asleep)?;
        *kind = Await::Waking;
        Some(url.clone())
    });
    if let (Some(url), Some(frame)) = (url, browser.main_frame()) { frame.load_url(Some(&url.as_str().into())); }
}

impl Shell {
    /// A restored tab that loads when it is first opened.
    pub(super) fn add_sleeping_tab(&mut self, url: &str, style: RuntimeStyle, toolbar: ChromeToolbarType) {
        // No address at all: a blank page would become an entry to go Back to.
        self.add_tab("", style, toolbar);
        let Some(id) = self.tabs.last().and_then(|tab| tab.browser()).map(|browser| browser.identifier()) else { return };
        await_url(id, Await::Asleep, url);
        if let Some(title) = self.history.iter().find(|visit| visit.url == url).and_then(|visit| visit.title.clone()) {
            TITLES.with_borrow_mut(|titles| { titles.insert(id, title); });
        }
        let host = Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
        if let Some(icon) = self.favicons.get(&host) { FAVICONS.with_borrow_mut(|icons| { icons.insert(id, icon.clone()); }); }
    }

    /// Attach a freshly created tab view and return its overlay controller.
    /// ALLOY tabs become overlay views added after the chrome overlay, so
    /// their surface composites above the chrome view: a windowed chrome
    /// BrowserView cannot be per-pixel transparent, so a full-height chrome
    /// overlay (sidebar mode) would otherwise paint black over the page.
    /// Chrome-style tabs keep the legacy content-panel path.
    pub(super) fn adopt_tab(&mut self, tab: &BrowserView, chrome_style: bool) -> Option<OverlayController> {
        let overlay = if chrome_style {
            self.content_panel.add_child_view(Some(&mut View::from(tab)));
            self.content_layout.set_flex_for_view(Some(&mut View::from(tab)), 1);
            None
        } else {
            self.window.add_overlay_view(Some(&mut View::from(tab)), DockingMode::CUSTOM, 1)
        };
        // A new tab joins the workspace on screen (its browser exists once the view is attached).
        if let (Some(browser), space @ 1..) = (tab.browser(), self.workspace.get()) { self.tab_workspace.insert(browser.identifier(), space); }
        overlay
    }

    /// Add the chrome overlay view if not yet added. Ordering matters: tab
    /// overlays must be added after it (to composite above the chrome
    /// surface), but a Chrome-style tab view must be added before any
    /// overlay exists (CEF refuses it afterwards).
    pub(super) fn ensure_chrome_overlay(&mut self) {
        if self.chrome_overlay.is_none() {
            let window = self.window.clone();
            self.chrome_overlay = window.add_overlay_view(
                Some(&mut View::from(&self.chrome)),
                DockingMode::CUSTOM,
                1,
            );
        }
    }

    pub(super) fn add_tab(&mut self, url: &str, style: RuntimeStyle, toolbar: ChromeToolbarType) {
        self.take_tab(view(url, ContentClient::new(), style, toolbar), url, style);
    }

    /// Adds a page as a tab: a new one, or one CEF made for a page (`window.open`).
    pub(super) fn take_tab(&mut self, tab: BrowserView, url: &str, style: RuntimeStyle) {
        tab.set_visible(0);
        let overlay = self.adopt_tab(&tab, style == RuntimeStyle::CHROME);
        if !self.presented.get() {
            // Nothing is laid out yet, and a page that loads without a height opens scrolled down to the field it focuses.
            let size = self.saved_session.as_ref().map_or_else(|| self.window.size(), |s| Size { width: s.width, height: s.height });
            let top = HEADER_HEIGHT.load(Ordering::Relaxed);
            let area = Rect { x: 0, y: top, width: size.width.max(1), height: (size.height - top).max(1) };
            match &overlay { Some(overlay) => overlay.set_bounds(Some(&area)), None => tab.set_bounds(Some(&Rect { y: 0, ..area })) } // in the panel, which starts below the header
            // A hidden view passes no size on to its page. The window (and the overlay) stay hidden until `present`.
            if self.tabs.len() == self.active { tab.set_visible(1); }
        }
        if let Some(mut toolbar_view) = tab.chrome_toolbar() {
            self.window.add_child_view_at(Some(&mut toolbar_view), 0);
            toolbar_view.set_visible(1);
        }
        self.tabs.push(tab);
        self.tab_overlays.push(overlay);
        self.tab_visible.push(std::cell::Cell::new(-1));
        self.tab_view_visible.push(std::cell::Cell::new(-1));
        self.tab_rects.push(std::cell::Cell::new(-1));
        self.tab_bg_colours.push(std::cell::Cell::new(if url == START { current_start_bg() } else { 0xff444d59 }));
        self.tabs_dirty.set(true);
    }

    pub(super) fn tab_index(&self, id: i32) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.browser().is_some_and(|browser| browser.identifier() == id))
    }

    pub(super) fn pinned_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.browser().is_some_and(|b| self.pinned.contains(&b.identifier()))).count()
    }

    pub(super) fn move_tab(&mut self, from: usize, to: usize) {
        if from == to { return; }
        let active_id = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
        fn shift<T>(v: &mut Vec<T>, from: usize, to: usize) { if from < v.len() && to < v.len() { let x = v.remove(from); v.insert(to, x); } }
        shift(&mut self.tabs, from, to);
        shift(&mut self.tab_overlays, from, to);
        shift(&mut self.tab_visible, from, to);
        shift(&mut self.tab_view_visible, from, to);
        shift(&mut self.tab_rects, from, to);
        shift(&mut self.tab_bg_colours, from, to);
        if let Some(a) = active_id.and_then(|a| find_after(&self.tabs, a)) { self.active = a; }
        self.tabs_dirty.set(true);
    }

    pub(super) fn close_tab(&mut self, index: usize) -> Option<()> {
        self.tabs_dirty.set(true);
        if self.tabs.len() == 1 {
            self.add_tab(START, RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
            if let Some(new) = self.tabs[1].browser() { self.arrive(new.identifier(), -1); }
        }
        let view = self.tabs.remove(index);
        if self.startup_link.as_ref().is_some_and(|(tab, _)| tab.is_same(Some(&mut View::from(&view))) != 0) {
            self.startup_link = None;
        }
        let tab_overlay = if index < self.tab_overlays.len() { self.tab_overlays.remove(index) } else { None };
        if index < self.tab_visible.len() { self.tab_visible.remove(index); }
        if index < self.tab_view_visible.len() { self.tab_view_visible.remove(index); }
        if index < self.tab_rects.len() { self.tab_rects.remove(index); }
        if index < self.tab_bg_colours.len() { self.tab_bg_colours.remove(index); }
        // A view whose browser is already gone: nothing to close, only take it off screen.
        let Some(browser) = view.browser().filter(|browser| browser.is_valid() != 0) else {
            match tab_overlay {
                // Hidden, not destroyed: see the Chrome-style case below.
                Some(overlay) if view.runtime_style() == RuntimeStyle::CHROME => { view.set_visible(0); overlay.set_visible(0); }
                Some(overlay) => overlay.destroy(),
                None => self.content_panel.remove_child_view(Some(&mut View::from(&view))),
            }
            self.settle_after_close(index, None);
            return Some(());
        };
        let id = browser.identifier();
        if let Some(url) = tab_url(&browser) {
            if web_url(&url).is_some() {
                self.closed_tabs.push((url, index, self.pinned.contains(&id), self.tab_workspace.get(&id).copied().unwrap_or(0)));
                if self.closed_tabs.len() > 25 {
                    let excess = self.closed_tabs.len() - 25;
                    self.closed_tabs.drain(0..excess);
                }
            }
        }
        self.clean_up_tab(id);
        if let Some(mut toolbar) = view.chrome_toolbar() { self.window.remove_child_view(Some(&mut toolbar)); }
        // Hiding the view left the page running (a closed video kept
        // playing, then crashed CEF later). Silence it and close the browser.
        if let Some(host) = browser.host() { host.set_audio_muted(1); }
        if view.runtime_style() == RuntimeStyle::CHROME {
            // CEF allows one Chrome-style BrowserView per window for the
            // window's lifetime: after this view closes, creating another
            // Chrome-style view is refused (browser_view_impl.cc:324) and
            // kills the process, even once this browser has fully closed.
            // So no later tab can be promoted; retire this view hidden and
            // drop our reference. (Navigating it to about:blank segfaults
            // CEF's LocationBarView, and keeping the wrapper alive crashed
            // in BrowserView::FrameColorsChanged on the next window
            // activation — its widget is gone but CEF still recolours it.
            // Dropping the reference lets CEF tear it down.) chrome.tabs
            // then sees only this dead tab until restart (see
            // docs/helium-parity.md).
            // Keep its overlay alive, only hidden: destroying it deletes the
            // ChromeBrowserView while its Chrome Browser lives on, and the
            // next window activation (FrameColorsChanged) or per-tab memory
            // update (GetAccessibleTabLabel -> tab_strip_view) then segfaults.
            view.set_visible(0);
            if let Some(overlay) = tab_overlay { overlay.set_visible(0); }
            // Free the page (memory, timers, media) while the view lives on.
            // Only without the native toolbar: there, about:blank segfaulted
            // its LocationBarView.
            if view.chrome_toolbar().is_none() {
                if let Some(frame) = browser.main_frame() { frame.load_url(Some(&"about:blank".into())); }
            }
            drop(view);
        } else {
            // Tear the view down only once CEF reports the browser closed
            // (Pending::TabClosed), like the extension popup.
            if let Some(overlay) = &tab_overlay { overlay.set_visible(0); }
            CLOSING_TABS.with_borrow_mut(|ids| { ids.insert(id); });
            self.closing_tabs.push((id, view, tab_overlay));
            if let Some(host) = browser.host() { host.close_browser(1); }
        }
        self.settle_after_close(index, Some(id));
        Some(())
    }

    /// Forgets everything kept for a tab that is going.
    pub(super) fn clean_up_tab(&mut self, id: i32) {
        if reader_view::open_tab() == Some(id) { reader_view::close(); }
        super::devtools_dock::tab_closed(id);
        LOAD_FAILED.with_borrow_mut(|failed| { failed.remove(&id); });
        content_requests::clear_error(id);
        content_requests::clear_crashed(id);
        network_blocker::clear_blocked(id);
        self.forget_tab(id);
        CORNER_GENERATIONS.with_borrow_mut(|m| { m.remove(&id); });
        TITLES.with_borrow_mut(|titles| titles.remove(&id));
        clear_favicon(id);
        MATCHES.with_borrow_mut(|results| results.remove(&id));
    }

    /// After tab `index` (browser `id`) left the strip: pick the tab that is active now and show it.
    fn settle_after_close(&mut self, index: usize, id: Option<i32>) {
        // One half of a split closed: the other half is what stays on screen.
        let partner = if index == self.active { self.split_shown().filter(|p| Some(*p) != id) } else { None };
        if id.is_some() && self.split_id == id || partner.is_some() { self.split_id = None; self.split_left = None; }
        let space = self.workspace.get();
        if let Some(i) = partner.and_then(|p| self.tab_index(p)) { self.active = i; }
        else if index < self.active { self.active -= 1; }
        else if self.active >= self.tabs.len() { self.active = self.tabs.len() - 1; }
        // Stay in the workspace: its nearest tab, or a new start page if this was its last.
        if self.workspace_at(self.active) != space {
            let near = (0..self.tabs.len()).filter(|&i| self.workspace_at(i) == space)
                .min_by_key(|&i| (i as isize - index as isize).unsigned_abs());
            match near {
                Some(i) => self.active = i,
                None => { self.add_tab(START, RuntimeStyle::ALLOY, ChromeToolbarType::NONE); self.active = self.tabs.len() - 1; }
            }
        }
        self.show_active();
    }

    pub(super) fn remember_tab(&mut self, id: i32) {
        self.mru.retain(|t| *t != id);
        self.mru.insert(0, id);
    }

    pub(super) fn forget_tab(&mut self, id: i32) {
        tab_freezer::forget(id);
        pip::forget(id);
        tab_preview::forget(id);
        perf::forget(id);
        close_popups_of(id);
        AWAITED.with_borrow_mut(|all| { all.remove(&id); });
        page_traits::forget(id);
        passwords::forget(id);
        leave::forget(id);
        self.pinned.remove(&id);
        if self.tab_group.remove(&id).is_some() { self.prune_groups(); }
        self.tab_workspace.remove(&id);
        self.openers.remove(&id);
        self.mru.retain(|t| *t != id);
        if self.split_id == Some(id) { self.split_id = None; self.split_left = None; }
    }

    /// The workspace of the tab at `index` (0: the main one).
    pub(super) fn workspace_at(&self, index: usize) -> u32 {
        self.tabs.get(index).and_then(|t| t.browser()).and_then(|b| self.tab_workspace.get(&b.identifier()).copied()).unwrap_or(0)
    }

    /// The split partner, unless it waits in another workspace.
    pub(super) fn split_shown(&self) -> Option<i32> {
        self.split_id.filter(|id| self.tab_workspace.get(id).copied().unwrap_or(0) == self.workspace.get())
    }

    /// Shows workspace `id`: its last active tab, or a new start page in it.
    pub(super) fn switch_workspace(&mut self, id: u32) -> Option<()> {
        if id != 0 && !self.workspaces.iter().any(|w| w.id == id) { return None; }
        if self.workspace.get() == id { return Some(()); }
        // Come back to this tab later (the first tab after start-up was never activated).
        if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
        let last = self.mru.iter().filter_map(|tab| self.tab_index(*tab)).find(|&i| self.workspace_at(i) == id);
        match last.or_else(|| (0..self.tabs.len()).find(|&i| self.workspace_at(i) == id)) {
            Some(i) => self.go_to(i),
            None => {
                if self.tabs.len() >= 128 { return None; }
                self.workspace.set(id);
                self.add_tab(START, RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                self.active = self.tabs.len() - 1;
            }
        }
        if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
        self.tabs_dirty.set(true);
        self.show_active();
        Some(())
    }

    /// The new active tab is a start page: the tab at `leaving` stays in view until it has painted,
    /// as a view without a first frame shows white.
    pub(super) fn arrive_from(&self, leaving: usize) {
        let id = |i: usize| self.tabs.get(i).and_then(|t| t.browser()).map(|b| b.identifier());
        if let (Some(new), Some(old)) = (id(self.active), id(leaving)) { self.arrive(new, old); }
    }

    /// `old`: the tab in view until then, or -1 for the window's own background.
    fn arrive(&self, new: i32, old: i32) {
        let covered = HEADER_HEIGHT.load(Ordering::Relaxed) >= self.window.size().height;
        if !self.presented.get() || covered || self.split_shown().is_some() || self.page_fullscreen.get().is_some() { return; }
        self.arriving.set(Some((new, old)));
        post_delayed_task(ThreadId::UI, Some(&mut TabArrived::new(new, 0)), 16);
    }

    pub(super) fn tab_arrived(&self, id: i32) {
        if self.arriving.get().is_none_or(|(new, _)| new != id) { return; }
        self.arriving.set(None);
        // In place first, on top; the old tab goes after.
        if let (Some(overlay), Some(cell)) = (self.tab_overlays.get(self.active).and_then(Option::as_ref), self.tab_rects.get(self.active)) {
            if cell.get() >= 0 {
                let (x, y, width, height) = unpack_rect(cell.get());
                // The window may have changed size since the tab was parked: layout corrects it next.
                let x = (x + 1 - self.window.size().width).max(0);
                overlay.set_bounds(Some(&Rect { x, y, width, height }));
                cell.set(rect_key(x, y, width, height));
            }
        }
        self.show_active();
    }

    /// Clearing the history: the closed tabs, also those of last time, tell the same story.
    pub(super) fn forget_closed_tabs(&mut self) {
        self.closed_tabs.clear();
        self.tabs_dirty.set(true); // or saving keeps last time's tabs
    }

    pub(super) fn show_active(&self) {
        self.workspace.set(self.workspace_at(self.active));
        self.end_page_fullscreen_if_inactive();
        if self.ext_shown.get() { self.forget_ext_photo(); }
        let active_id = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
        if self.arriving.get().is_some_and(|(new, _)| Some(new) != active_id) { self.arriving.set(None); }
        for (index, tab) in self.tabs.iter().enumerate() {
            let id = tab.browser().map(|b| b.identifier());
            if id.is_some() && self.arriving.get().map(|(_, old)| old) == id { continue; }
            let visible = index == self.active || (id.is_some() && id == self.split_shown() && id != active_id);
            let vis = visible as i32;
            if let Some(browser) = tab.browser() {
                if visible { wake(&browser); tab_freezer::shown(&browser); } else { tab_freezer::hidden(browser.identifier()); }
            }
            if self.tab_view_visible.get(index).map_or(true, |c| c.get() != vis) {
                tab.set_visible(vis);
                if let Some(cell) = self.tab_view_visible.get(index) { cell.set(vis); }
            }
        }
        self.layout_views();
        // Activating a web tab by click/keyboard must move keyboard focus to
        // its BrowserView; otherwise focus stays in the chrome view and page
        // clicks/typing land in the wrong view. Start/internal pages keep
        // chrome focus so the address bar remains typeable.
        TABS_SHOWN.set(Some(std::time::Instant::now()));
        let new = self.focused_for.replace(active_id) != active_id;
        if let Some(tab) = self.tabs.get(self.active) {
            let url = tab.browser().and_then(|b| tab_url(&b));
            // A tab just opened has no address yet: a page is on its way.
            let web = url.as_ref().is_none_or(|url| !url.starts_with("browsella:"));
            let covered = HEADER_HEIGHT.load(Ordering::Relaxed) >= self.window.size().height;
            // Going to another page leaves the address bar.
            let to_page = !self.chrome_focus || (new && url.is_some() && !covered);
            if web && to_page {
                // Another tab than before: asking its view alone can leave the page without the keyboard.
                if new && self.window.is_active() != 0 { self.give_keyboard(false); } else { tab.request_focus(); }
            } else if web && new {
                // Showing the page took the keyboard from the toolbar, and without this neither has it.
                self.refocus();
            }
        }
    }

    /// Picks tab `index`. A split never holds the same tab twice: its half on screen just takes over, one
    /// waiting in another workspace ends.
    pub(super) fn go_to(&mut self, index: usize) {
        let id = self.tabs[index].browser().map(|b| b.identifier());
        if id.is_some() && id == self.split_shown() { return self.activate_half(id.unwrap()); }
        if id.is_some() && id == self.split_id { self.split_id = None; self.split_left = None; }
        self.active = index;
    }

    /// Makes the other half of the split on screen the active tab; both stay where they are.
    pub(super) fn activate_half(&mut self, id: i32) {
        let (Some(i), Some(active)) = (self.tab_index(id), self.tabs.get(self.active).and_then(|t| t.browser())) else { return };
        self.active = i;
        self.split_id = Some(active.identifier());
        self.tabs_dirty.set(true);
    }

    /// No card can show over a full-screen page: end it before asking something.
    pub(super) fn leave_page_fullscreen(&mut self) {
        let Some((id, _)) = self.page_fullscreen.get() else { return };
        let host = self.tab_index(id).and_then(|i| self.tabs[i].browser()).and_then(|b| b.host());
        self.set_page_fullscreen(id, false);
        if let Some(host) = host { host.exit_fullscreen(1); }
    }

    /// Page video fullscreen follows the page: the window enters fullscreen
    /// with it and leaves it again on exit (unless it was fullscreen before).
    pub(super) fn set_page_fullscreen(&mut self, id: i32, on: bool) {
        match (on, self.page_fullscreen.get()) {
            (true, None) => {
                self.close_ext_popup();
                let _ = self.set_popover(None);
                // From the other half of a split view: that half becomes the active one.
                if self.split_shown() == Some(id) { self.activate_half(id); }
                self.page_fullscreen.set(Some((id, self.window.is_fullscreen() != 0)));
                FULLSCREEN_REACHED.set(false);
                self.window.set_fullscreen(1);
                self.window.set_accelerator(4, 0x1B, 0, 0, 0, 1);
            }
            (false, Some((current, was_full))) if current == id => {
                self.page_fullscreen.set(None);
                if !was_full { self.window.set_fullscreen(0); }
                self.window.remove_accelerator(4);
            }
            _ => return,
        }
        self.layout_views();
        // The window changing size can leave the page without the keyboard (Space to pause, Esc).
        post_delayed_task(ThreadId::UI, Some(&mut Refocus::new()), 400);
    }

    /// Leaving the fullscreen tab (switch/close) ends its page fullscreen.
    pub(super) fn end_page_fullscreen_if_inactive(&self) {
        let Some((id, was_full)) = self.page_fullscreen.get() else { return };
        let active = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
        if active == Some(id) { return; }
        self.page_fullscreen.set(None);
        if !was_full { self.window.set_fullscreen(0); }
        self.window.remove_accelerator(4);
        if let Some(host) = self.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == id).and_then(|b| b.host()) {
            host.exit_fullscreen(1);
        }
    }

    /// The pages on screen that can ask for a permission: the tab, the other half of a
    /// split view, and the pop-up cards they opened.
    pub(super) fn askers(&self) -> Vec<Browser> {
        let cards = POPUP_ADDRESSES.with_borrow(|all| all.iter().filter(|e| asks::on_screen(e.opener)).filter_map(|e| e.popup.browser()).collect::<Vec<_>>());
        let split = self.split_shown();
        let active = self.tabs.get(self.active).and_then(|t| t.browser());
        let split = self.tabs.iter().filter_map(|t| t.browser()).find(|b| split == Some(b.identifier()));
        active.into_iter().chain(split).chain(cards).collect()
    }

    pub(super) fn tab_focused(&self) -> bool {
        let Some(focused) = self.window.focused_view() else { return false };
        self.tabs.iter().any(|t| { let mut v = View::from(t); focused.is_same(Some(&mut v)) != 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_cannot_keep_the_typed_address() {
        let shown = |id| AWAITED.with_borrow(|all| all.get(&id).map(|(kind, url, _)| (*kind, url.clone())));
        typed_url(1, "http://bank.example/in#top");
        heads_for(1, "https://bank.example/in");
        assert_eq!(shown(1), Some((Await::Typed, "http://bank.example/in#top".to_owned())));
        heads_for(1, "https://evil.example/slow");
        assert_eq!(shown(1), None);
        // A tab nobody opened keeps its address through its blank page.
        await_url(2, Await::Asleep, "https://saved.example/");
        url_arrived(2);
        heads_for(2, "about:blank");
        assert!(shown(2).is_some());
    }
}
