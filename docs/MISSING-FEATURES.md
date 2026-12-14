# Features Browsella lacks compared to Chromium/Chrome

Checked against the code of 0.4.5 (grep of shell/src and ui/src). "Missing"
means no code for it was found, not that it was tested and failed.

## Missing: likely to be noticed

| Feature | Notes |
|---|---|
| DRM video (Widevine) out of the box | Netflix, Disney+, Spotify web and similar need Google's Widevine module, which only Google may distribute. The engine loads it once added by hand: see [INSTALL.md](INSTALL.md#netflix-and-other-protected-video-widevine). |
| H.264/AAC in the release build | Some videos (e.g. X/Twitter embeds) need them. They need patent licences, so only a codec build you make yourself has them: see [INSTALL.md](INSTALL.md#optional-h264aac-video-local-builds-only). |
| Address and card autofill | Turned off (privacy settings) with no Browsella replacement. |
| Normal (non-private) second window | Only private windows and web-app windows open separately; no "New window" for the same profile. |
| Glass everywhere | Drop-down lists in pages are Chromium's: CEF draws them itself. |

## Missing: Chrome extras

| Feature | Notes |
|---|---|
| Page translation | Turned off on purpose (privacy); no replacement. |
| Spell check | The page menu offers suggestions and Add to dictionary, but the engine's dictionary download is blocked with the other Google service hosts, so words are not checked yet. |
| Account sync | None (by design: local-only browser). |
| Profile switcher | No profile menu. Separate profiles work as separate launchers (`--user-data-dir`): see [INSTALL.md](INSTALL.md#9-a-second-profile-optional). |
| Cast / Chromecast | Not supported. |
| Task manager, chrome:// pages | No equivalent of chrome://settings subpages or chrome://flags. The Performance page shows memory and CPU, and can end a tab's page process. |
| Save page as / screenshot tool | No "Save page as…" or capture tool found. |
| Side panel features | No side panel apps. Reading list is a bookmarks folder (More → Page actions → Add to reading list). |

## Present (for comparison)

Tabs with groups, workspaces, hover cards, pinning, muting, freezing, split view, a sidebar on either side with extensions, bookmarks and history; performance-saving mode; private
windows; web apps (install as app); extensions with Chrome Web Store
installs; content blocking; downloads with pause/resume; bookmarks with folders;
history page with search and day groups; bookmarks page; reader view; find in page; per-site zoom; site
permissions (asked when a site first needs one, listed and changed from the site card); page right-click menu
with view source and inspect; print; session restore; import from other browsers; themes and
interface scale; local HTML files; window.open pop-ups as cards inside the window at the requested size, showing the site's address;
saved passwords (encrypted, key in the system keyring) with a save prompt and autofill;
picture-in-picture;
glass page dialogs; developer tools docked under the page; tab search (`@tabs` in the address bar); save page as and screenshots; screen sharing (asked every time);
PDFs in a tab; Ctrl+1…9 tab switching; optional auto-update.
