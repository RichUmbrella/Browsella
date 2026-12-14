# Features Browsella lacks compared to Chromium/Chrome

Checked against the code of 0.2.14 (grep of shell/src and ui/src). "Missing"
means no code for it was found, not that it was tested and failed.

## Missing: likely to be noticed

| Feature | Notes |
|---|---|
| DRM video (Widevine) out of the box | Netflix, Disney+, Spotify web and similar need Google's Widevine module, which Browsella doesn't ship or download. The engine loads it once added by hand: see INSTALL.md. |
| H.264/AAC in the release build | Some videos (e.g. X/Twitter embeds) need them. Only local codec builds have them (scripts/apply-codec-cef.sh). |
| Screen sharing | `getDisplayMedia` is refused: there is no picker to choose a window or screen. Camera and microphone work. |
| Reading the clipboard from a page | `navigator.clipboard.readText()` is refused without asking. Ctrl+V and writing to the clipboard work. |
| Bookmark folders | Bookmarks have a full page but are one flat list (no folders). |
| Saving new passwords | Passwords can be imported, listed and filled in from the key in the address bar, but there is no "Save password?" prompt. |
| Address and card autofill | Turned off (privacy settings) with no Browsella replacement. |
| Normal (non-private) second window | Only private windows and web-app windows open separately; no "New window" for the same profile. |
| Glass everywhere | The site-login (HTTP password) box is Chromium's: this CEF never calls its login hook. So are dialogs and right-click menus inside pop-up windows, and drop-down lists in pages. |

## Missing: Chrome extras

| Feature | Notes |
|---|---|
| Tab groups | No grouping, colours or collapse. |
| Tab search (search across open tabs) | The address bar suggests open tabs; there is no dedicated tab search list. |
| Page translation | Turned off on purpose (privacy); no replacement. |
| Spell check suggestions | Configured in the engine; no Browsella UI for languages or "Add to dictionary". |
| Account sync | None (by design: local-only browser). |
| Multiple profiles | One profile, plus private windows and per-app profiles. |
| Cast / Chromecast | Not supported. |
| Task manager, chrome:// pages | No equivalent of chrome://settings subpages, chrome://flags or the task manager. |
| Save page as / screenshot tool | No "Save page as…" or capture tool found. |
| Reading list, side panel features | Reader view exists; no reading list or side panel apps. |

## Present (for comparison)

Tabs with pinning, muting, freezing, split view, sidebar layout; private
windows; web apps (install as app); extensions with Chrome Web Store
installs; content blocking; downloads with pause/resume; bookmarks (flat);
history page with search and day groups; bookmarks page; reader view; find in page; per-site zoom; site
permissions (notifications, location, camera, microphone); page right-click menu
with view source and inspect; print; session restore; import from other browsers; themes and
interface scale; local HTML files; real window.open pop-ups at the requested size, showing the site's address;
glass page dialogs;
PDFs in a tab; Ctrl+1…9 tab switching; optional auto-update.
