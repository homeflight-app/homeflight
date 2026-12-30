# Homeflight desktop app

Tauri shell over `hf-core`: one process that holds the engine, with or without a window.

## Windows and macOS

The app lives in the tray (Windows) or the menu bar (macOS): closing the window keeps it receiving, a
left click on the icon opens the window, and the menu has Quit. Quit first emits `quit-requested` to
the window, if there is one, and waits two seconds for the page to call the `quit` command.
Quit from the Dock and logging out on macOS cannot ask the page first, so a send it still holds is
not sent. It starts with the session without a
window.

On macOS the key of the app's state is kept in the Keychain under the app's signing identity, so an
unsigned development build asks for the login password once ("Always Allow" keeps it from asking
again until the binary changes).

### Tray and menu bar icon

The icons in `src-tauri/icons/tray/` are `brand/bird-silhouette.svg` in one colour. macOS takes a
template image (18 pt at 2x, which it halves on a 1x screen); Windows takes white on a dark taskbar
and black on a light one, at the size of the screen's scale.

### Making the icons

Every icon comes from `brand/`: `src-tauri/icons/`, its `tray/` and the two in `site/i/index.html`
(do not edit those by hand). After changing the bird, from the repository root:

```sh
npm --prefix desktop/app ci
node tools/icons/make.mjs
```

It draws with Playwright's Chromium (`npx playwright install chromium` once, if it is missing) and
takes `icon-small.svg` for 24 px and less, `icon.svg` above. The `.icns` has Apple's margin around
the rounded square; the others fill their square.

## Build the `.deb`

On Debian or Ubuntu, install `build-essential`, `dpkg`, `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`,
`librsvg2-dev`, `libayatana-appindicator3-dev` and Node.js (20.19 or later, or 22.12 or later). The commands of the main
README are enough for yourself. For a package to give to others, from the repository root:

```sh
bash -c 'source scripts/neutral-paths.sh &&
  neutral_paths x86_64-unknown-linux-gnu && npm --prefix desktop/app ci &&
  npm --prefix desktop/app run tauri build -- --bundles deb &&
  python3 -I scripts/check-paths target/release/bundle/deb/*.deb'
```

`neutral_paths` keeps the folders of who builds it out of the program, and `scripts/check-paths` fails if any is left.

The package is written to `target/release/bundle/deb/` of the repository (or of `CARGO_TARGET_DIR`). It installs the binary as `homeflight`, with:

- `/usr/share/applications/Homeflight.desktop`: the launcher and `homeflight send %F`
- `/usr/share/contractor/app.homeflight.desktop.contract`: elementary Files' menu entry
- `/usr/share/kio/servicemenus/homeflight-send.desktop`: Dolphin's service menu

Nautilus needs no file in the package: at the first start the app writes
`~/.local/share/nautilus/scripts/Send with Homeflight` when `~/.local/share/nautilus` exists, and
never replaces a script it did not write.

Installing and trying the menus needs a desktop session (`sudo apt install ./Homeflight_0.1.0_amd64.deb`
or `sudo dpkg -i`); a headless build only proves the package's contents with `dpkg-deb -c` and
`dpkg-deb -I`.

## Build the Windows packages

On Windows 10 or 11 x64 install Git, Node.js (20.19 or later, or 22.12 or later), Rust 1.95 with the MSVC toolchain, Visual Studio
Build Tools 2022 with the C++ workload and the Windows 10 or 11 SDK (for `makeappx.exe`). Then,
from the repository root in PowerShell, with one command:

```powershell
powershell -ExecutionPolicy Bypass -File desktop\app\src-tauri\windows\build.ps1
```

With the three values of Partner Center (Product identity), letter by letter:

```powershell
powershell -ExecutionPolicy Bypass -File desktop\app\src-tauri\windows\build.ps1 `
  -IdentityName "<Package/Identity/Name>" -Publisher "<Package/Identity/Publisher>" `
  -PublisherDisplayName "<Package/Properties/PublisherDisplayName>"
```

Without them the script uses the placeholders `Homeflight.Placeholder`,
`CN=Homeflight Placeholder` and `Homeflight Placeholder`, which the Store refuses. It runs `npm ci`, `tauri build --bundles nsis` and
`make-msix.ps1`; it stops with a clear message when Node.js, npm, Rust, the C++ build tools or
`makeappx.exe` are missing. Both packages are written to `target\release\bundle\` (the cargo
target directory of the workspace):

- `Homeflight-setup.exe`: the NSIS installer for the current user only (no administrator rights),
  with the WebView2 bootstrapper embedded, in the seven languages of `i18n/`. This script does not sign it, so SmartScreen warns for it;
  `.github/workflows/release.yml` signs it when the repository has a certificate. It
  installs `homeflight.exe` under `%LOCALAPPDATA%\Homeflight`. Uninstalling removes only the
  SendTo shortcuts that point at this app (`Homeflight.lnk` and `Homeflight - *.lnk`), the
  autostart entry, Start menu and desktop shortcuts. It never removes
  `%APPDATA%\app.homeflight.desktop` or the system keyring unless "Also remove my Homeflight
  data" is ticked on the uninstall confirmation page; the box is unticked by default. A silent
  uninstall with `/DELETEAPPDATA` ticks it.
- `Homeflight.msix`: the Store package, built from `windows\AppxManifest.xml` with
  `windows\make-msix.ps1`; the Store signs it. It carries the `windows.startupTask` extension
  (`Enabled="true"`, replacing the registry autostart; the app detects a package and does not
  register the autostart plugin) and the capabilities `internetClientServer`,
  `privateNetworkClientServer` and `runFullTrust`. Its version is the app's with one more in the first number
  (0.1.0 is 1.1.0.0): the Store takes none that begins with 0. Inside the package the SendTo shortcut is
  still written at the first start. To pack a program that is already built and published, without Rust, open
  `Homeflight-setup.exe` with 7-Zip and give the script `-Exe <folder>\homeflight.exe -Out <folder>` besides the three values.

**Uninstalling the Store package leaves two things**, and no clean way to take them was found (30-12-2026):

- `Homeflight.lnk` and `Homeflight - *.lnk` in `%APPDATA%\Microsoft\Windows\SendTo`, which then open nothing. That folder
  is not among those that Windows keeps apart for a package and deletes with it: if it were, Explorer would not see them.
- The credential `master.app.homeflight.desktop`, the key that reads the app's data. The data goes with the package, so the
  key opens nothing any more, and the app takes it again if it is installed again.

Windows runs nothing of a package when it is uninstalled. The one exception (`desktop6:UninstallActions`, capability
`customInstallActions`) is for games of Microsoft's partners and asks for an administrator. Something that stayed
outside the package to clean up would be one more thing left behind. And the credential must not go by guess: the same one is
of the app from `Homeflight-setup.exe`, which may be there too, and without it that one's identity cannot be read. By
hand: delete the shortcuts, and then, only with no Homeflight installed, `cmdkey /delete:master.app.homeflight.desktop`.

Check on the PC, after installing `Homeflight-setup.exe`:

1. `%APPDATA%\Microsoft\Windows\SendTo` has `Homeflight.lnk` and `Homeflight - <label>.lnk`;
   Explorer's "Send to" sends a file and lists the destinations; a shortcut with a foreign
   target is left alone.
2. `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` gets `Homeflight` when "Start with the
   computer" is on; uninstalling removes it and the SendTo shortcuts that point at the installed
   `homeflight.exe`, and keeps `%APPDATA%\app.homeflight.desktop` with the box unticked. To see
   the home gone, install again and uninstall with the box ticked, or run `uninstall.exe /S /DELETEAPPDATA`.
3. For the MSIX, Developer Mode allows `Add-AppxPackage -Register
target\release\bundle\msix-staging\AppxManifest.xml`; otherwise unpack it with
   `makeappx.exe unpack /p target\release\bundle\Homeflight.msix /d $env:TEMP\homeflight-msix`.
   If the Windows App Certification Kit is installed, run `appcert.exe reset` and
   `appcert.exe test -appxpackagepath target\release\bundle\Homeflight.msix`.
4. With the MSIX installed (nobody has tried these yet): logging in opens no window (Windows 10 before 2004 shows it), a notification appears and its
   click opens the window, and "Send to" lists Homeflight and sends.
