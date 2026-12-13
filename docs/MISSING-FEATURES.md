# Features Browsella lacks compared to Chromium/Chrome

Checked against the code as of 0.2.13 (grep of shell/src and ui/src). "Missing"
means no code for it was found, not that it was tested and failed.

## Missing: likely to be noticed

| Feature | Notes |
|---|---|
| DRM video (Widevine) | Netflix, Disney+, Spotify web and similar won't play. CEF's prebuilt builds ship no Widevine CDM. |
| H.264/AAC in the release build | Some videos (e.g. X/Twitter embeds) need them. Only local codec builds have them (scripts/apply-codec-cef.sh). |
| Right-click menu on pages | No custom page context menu handler; whatever CEF shows by default is all there is (no "Open link in new tab" tuned to Browsella tabs, "Search for…", etc.). |
| Ctrl+1…Ctrl+9 tab switching | Not implemented. |
| Searchable history page | History is a popover list; there is no full-page history with search by text or date. |
| Bookmark folders and a bookmark manager | Bookmarks are a flat list (with import). |
| Saving new passwords | Passwords can be imported and listed, but sites don't get a "Save password?" prompt or autofill. |
| Address and card autofill | Turned off (privacy settings) with no Browsella replacement. |
| Normal (non-private) second window | Only private windows and web-app windows open separately; no "New window" for the same profile. |
| Pop-up window sizes | Real pop-ups now open (0.2.13) but use a default size, not the size the page asks for. |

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
| View page source, DevTools from a menu | No menu entry or shortcut found for either. |
| Task manager, chrome:// pages | No equivalent of chrome://settings subpages, chrome://flags or the task manager. |
| Save page as / screenshot tool | No "Save page as…" or capture tool found. |
| Reading list, side panel features | Reader view exists; no reading list or side panel apps. |

## Present (for comparison)

Tabs with pinning, muting, freezing, split view, sidebar layout; private
windows; web apps (install as app); extensions with Chrome Web Store
installs; content blocking; downloads with pause/resume; bookmarks (flat);
history popover; reader view; find in page; per-site zoom; site
permissions; print; session restore; import from other browsers; themes and
interface scale; local HTML files; real window.open pop-ups; optional
auto-update.

## Partly verified only

- PDF handling: the shell has PDF-specific download logic; whether PDFs open
  in a tab with Chromium's viewer in this CEF build was not tested.
