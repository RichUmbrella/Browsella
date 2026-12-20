# Installing Browsella as a desktop app

These steps install Browsella so it behaves like any other app. It shows
up in the app menu and launcher search, has its own icon, can be pinned to
the taskbar, and can open web links. Everything goes in your home folder,
so no `sudo` is needed.

The commands use 0.4.13. For another version, change the number.

| What | Where |
|---|---|
| The app itself | `~/Applications/Browsella-0.4.13-x86_64.AppImage` |
| Menu launcher | `~/.local/share/applications/browsella.desktop` |
| Icons | `~/.local/share/icons/hicolor/` |
| Your profile (bookmarks, history, logins) | `~/.config/browsella/` |

Requirements:
- Linux on x86_64, with an X11 or Wayland session. On Wayland it runs
  through XWayland.
- FUSE 3, which is installed by default on Fedora, Ubuntu 22.04+ and most
  desktops. Without it, see "If the AppImage won't start" below.

---

## 1. Download the AppImage and check it

Open the [0.4.13 release](https://github.com/RichUmbrella/Browsella/releases/latest)
and download two files to `~/Downloads`:

- `Browsella-0.4.13-x86_64.AppImage`
- `SHA256SUMS`

Check that the download is intact. This must print `OK`:

```bash
cd ~/Downloads && sha256sum -c SHA256SUMS
```

## 2. Put it in ~/Applications and make it runnable

```bash
mkdir -p ~/Applications && mv ~/Downloads/Browsella-0.4.13-x86_64.AppImage ~/Applications/ && chmod +x ~/Applications/Browsella-0.4.13-x86_64.AppImage
```

## 3. Install the icons

This copies the icons out of the AppImage into your icon theme, so the
menu, launcher and taskbar show Browsella's icon:

```bash
tmp=$(mktemp -d) && cd "$tmp" && ~/Applications/Browsella-0.4.13-x86_64.AppImage --appimage-extract 'usr/share/icons/*' >/dev/null && mkdir -p ~/.local/share/icons && cp -r squashfs-root/usr/share/icons/hicolor ~/.local/share/icons/ && cd ~ && rm -rf "$tmp"
```

## 4. Create the menu launcher

This adds Browsella to the app menu as a web browser. Right-clicking it
also offers "New Window" and "Private Window".

```bash
mkdir -p ~/.local/share/applications && cat > ~/.local/share/applications/browsella.desktop <<EOF
[Desktop Entry]
Type=Application
Version=1.0
Name=Browsella
GenericName=Web Browser
Comment=Browse the web
Exec=$HOME/Applications/Browsella-0.4.13-x86_64.AppImage %U
Icon=browsella
StartupWMClass=browsella
StartupNotify=true
Terminal=false
Categories=Network;WebBrowser;
Keywords=browser;web;internet;
MimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;
Actions=NewWindow;PrivateWindow;

[Desktop Action NewWindow]
Name=New Window
Exec=$HOME/Applications/Browsella-0.4.13-x86_64.AppImage --new-window

[Desktop Action PrivateWindow]
Name=Private Window
Exec=$HOME/Applications/Browsella-0.4.13-x86_64.AppImage --incognito
EOF
```

`StartupWMClass=browsella` matches the window's own class, so a pinned
icon and the running window share one taskbar entry.

## 5. Refresh the menu and icon caches

```bash
update-desktop-database ~/.local/share/applications; gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor 2>/dev/null; command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 2>/dev/null; true
```

`kbuildsycoca6` applies only to KDE Plasma, which uses it to refresh its
menu at once. Elsewhere the command is skipped.

## 6. Launch it and pin it

- Open your app menu, search for **Browsella**, and start it.
- To keep it on the taskbar:
  - **KDE Plasma:** right-click its taskbar icon, then **Pin to Task Manager**.
  - **GNOME:** right-click it in the dock, then **Pin to Dash**.

## 7. Make it your default browser (optional)

In Browsella, open **Settings** and press **Set as default browser**. Web
links from other apps and desktop search will then open in Browsella.
Browsella also refreshes its own launcher if the AppImage has moved.

If it reports that it couldn't verify the change, pick Browsella in your
desktop's Default Applications settings, or run:

```bash
xdg-settings set default-web-browser browsella.desktop
```

## 8. Install sites as their own apps (optional)

To give a site like GitHub or Excalidraw its own window, launcher and
taskbar icon:

1. Open the site in Browsella.
2. Open the menu (**⋯**) and choose **Install as web app**. On sites that
   aren't web apps, it says **Create app from this page**.

Browsella writes the launcher (`browsella-app-<site>.desktop`) and icon
itself. The app then appears in your menu and can be pinned like any
other.

## 9. A second profile (optional)

A profile keeps its own tabs, bookmarks, history, passwords, extensions
and sign-ins. Each one is a folder; start Browsella with `--user-data-dir`
pointing at another folder and it opens as a separate window beside your
usual one. For a "Work" profile with its own menu entry:

```bash
cat > ~/.local/share/applications/browsella-work.desktop <<EOF2
[Desktop Entry]
Type=Application
Name=Browsella (Work)
Exec=$HOME/Applications/Browsella-0.4.13-x86_64.AppImage --user-data-dir=$HOME/.config/browsella-work %U
Icon=browsella
Categories=Network;WebBrowser;
StartupWMClass=browsella
EOF2
```

To remove the profile, delete the launcher and the folder
(`~/.config/browsella-work`).

---

## Updating to a newer version

Easiest: turn on **Settings > Install updates automatically**. Browsella
then checks GitHub once a day, downloads and verifies new releases, and
repoints your launchers; the next launch runs the new version.

To update by hand:

1. Do steps 1 and 2 with the new file.
2. Point every Browsella launcher at it, including the web apps. Replace
   `OLD` and `NEW` with the version numbers, for example `0.2.14` and
   `0.4.13`:

   ```bash
   cd ~/.local/share/applications && sed -i 's|Browsella-OLD-x86_64.AppImage|Browsella-NEW-x86_64.AppImage|g' browsella*.desktop && update-desktop-database .
   ```

3. Once the new version runs, delete the old AppImage from
   `~/Applications`.

Your profile in `~/.config/browsella/` is kept across updates.

## Netflix and other protected video (Widevine)

These sites need Google's Widevine module, which Browsella doesn't include.
If another Chromium-based app on your PC has it (look for
`WidevineCdm/<version>/_platform_specific/linux_x64/libwidevinecdm.so`), copy
that `<version>` folder and tell Browsella where it is:

```bash
src="/path/to/WidevineCdm/VERSION"; d=~/.config/browsella/WidevineCdm; mkdir -p "$d" && cp -a "$src" "$d/" && printf '{"Path":"%s"}' "$d/$(basename "$src")" > "$d/latest-component-updated-widevine-cdm"
```

Then restart Browsella. Many of these sites also need H.264, so use the codec
build below. Browsella doesn't update the module: repeat this with a newer
copy if a site stops playing.

## If the AppImage won't start

- **"FUSE" errors:** install FUSE 3. On Fedora that's
  `sudo dnf install fuse3`; on Debian/Ubuntu, `sudo apt install fuse3`.
  Or run it without FUSE by adding `--appimage-extract-and-run` right after
  the AppImage's path in the launcher's `Exec=` lines.
- **Native Wayland:** Browsella runs through XWayland unless Settings → Use
  native Wayland is on (Wayland sessions only, after a restart). If native
  Wayland can't start, that run falls back to XWayland and says so. To choose
  for one launch, add `--ozone-platform=x11` or `--ozone-platform=wayland`:
  it wins over the setting.
- **To see errors:** run it from a terminal:
  `~/Applications/Browsella-0.4.13-x86_64.AppImage`

## Uninstalling

```bash
rm -f ~/Applications/Browsella-*-x86_64.AppImage ~/.local/share/applications/browsella*.desktop; find ~/.local/share/icons/hicolor -name 'browsella*' -delete; update-desktop-database ~/.local/share/applications
```

This keeps your profile. To also erase your bookmarks, history, logins
and settings, delete `~/.config/browsella/` and `~/.cache/browsella/`.

---

## Optional: H.264/AAC video (local builds only)

The release AppImage uses the official CEF build. That build leaves out
the H.264 and AAC codecs, because they need patent licences. Videos that
only offer H.264, such as embedded videos on X/Twitter, won't play in it.

You can make a **personal** copy that includes them, by building from
source and swapping in a third-party CEF that has the codecs. Keep this
build for your own use: it is never published, and the third-party CEF
is not built or checked by this project. That CEF handles all your
browsing, including your logins, so only use one from a source you
trust.

**Security trade-off:** the tested codec CEF is the same Chromium version
(158.0.8127.108) as the official build, but someone else compiled it, and it
may lag behind later security fixes. Use the official build if you don't need
H.264.

1. **Build Browsella from source.** See [BUILDING.md](BUILDING.md). This
   needs Rust, Node.js and the AppImage tools, and fetches the pinned
   official CEF. Run this and every later command from the folder you
   cloned Browsella into:

   ```bash
   scripts/build-cef.sh
   ```

2. **Download a codec CEF for the same CEF API.** Its CEF API hash must
   match the pinned CEF's; the script in step 3 checks this. The build used for
   testing is CEF 158.0.7 from
   [feral-file/ff-display-cef](https://github.com/feral-file/ff-display-cef/releases/tag/cef-158.0.7).
   Its file has the same name as the official one, so it gets a folder of its
   own. This downloads it, checks its SHA-256 and extracts it:

   ```bash
   mkdir -p build/cef/codecs && cd build/cef/codecs && curl -fLO "https://github.com/feral-file/ff-display-cef/releases/download/cef-158.0.7/cef_binary_158.0.7+g8900448+chromium-158.0.8127.108_linux64_minimal.tar.bz2" && echo "db90a205c594620653dea758299f2914ad9e3e580a0d794c94da7be7bf552757  cef_binary_158.0.7+g8900448+chromium-158.0.8127.108_linux64_minimal.tar.bz2" | sha256sum -c && tar -xf cef_binary_158.0.7+g8900448+chromium-158.0.8127.108_linux64_minimal.tar.bz2; cd ../../..
   ```

3. **Swap it in.** This copies `build/browsella` to
   `build/browsella-codecs` and replaces only the CEF files. It refuses if
   the API hash doesn't match, and warns if the codec CEF is a different
   Chromium version from the pinned one.

   ```bash
   scripts/apply-codec-cef.sh "build/cef/codecs/cef_binary_158.0.7+g8900448+chromium-158.0.8127.108_linux64_minimal"
   ```

4. **Test it before installing.** Close Browsella, then run the copy:

   ```bash
   build/browsella-codecs/browsella
   ```

   Play an X/Twitter video. To check without one, right-click any page,
   choose **Inspect**, and run this in the Console. It prints `true` in a
   codec build and `false` in the official one:

   ```js
   MediaSource.isTypeSupported('video/mp4; codecs="avc1.42E01E, mp4a.40.2"')
   ```

5. **Package it as an AppImage.** `scripts/fetch-appimage-tools.sh`
   downloads the AppImage tools and checks them against pinned checksums.

   ```bash
   scripts/fetch-appimage-tools.sh && APPIMAGETOOL=build/tools/appimagetool APPIMAGETOOL_SHA256=46fdd785094c7f6e545b61afcfb0f3d98d8eab243f644b4b17698c01d06083d1 APPIMAGE_RUNTIME=build/tools/runtime-x86_64 APPIMAGE_RUNTIME_SHA256=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46 packaging/appimage/build.sh build/browsella-codecs 0.4.13 build/artifacts-codecs
   ```

6. **Install it** under its own name, so you can tell it apart from the
   official build:

   ```bash
   cp build/artifacts-codecs/Browsella-0.4.13-x86_64.AppImage ~/Applications/Browsella-0.4.13-codecs-x86_64.AppImage && chmod +x ~/Applications/Browsella-0.4.13-codecs-x86_64.AppImage
   ```

7. **Point the launchers at it**, as in "Updating", with
   `NEW` = `0.4.13-codecs`:

   ```bash
   cd ~/.local/share/applications && sed -i 's|Browsella-0.4.13-x86_64.AppImage|Browsella-0.4.13-codecs-x86_64.AppImage|g' browsella*.desktop && update-desktop-database .
   ```

To go back to the official build, run the same `sed` the other way round.

Repeat steps 3 to 7 after each rebuild or update of Browsella: the swap is made
on a copy of `build/browsella`, so a new build starts without the codecs.
