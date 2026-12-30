# Homeflight

Homeflight sends files, photos, links and short texts between your own devices and those of people you trust. There are
no accounts: two devices trust each other because somebody paired them. What is sent is encrypted on the device that
sends it and only the device that receives it can open it; the server that helps them meet cannot.

This repository has the engine, the desktop app, the command line, the servers and the specification of the protocol.
The iPhone and Android apps use this same engine; their own code is not here.

**State:** version 0.1.0, young (`CHANGELOG.md`). Nobody outside the project has audited it.

## Downloads

The packages are in [Releases](https://github.com/homeflight-app/homeflight/releases), with their SHA-256 sums in `SHA256SUMS`.

| | |
|---|---|
| Linux | x86-64: `Homeflight_<version>_amd64.deb`, `Homeflight-<version>-1.x86_64.rpm`, and for Arch `homeflight-bin-<version>-1-x86_64.pkg.tar.zst` |
| Windows | 10 and 11, x86-64: `Homeflight-setup.exe` |
| macOS | 13 or later, Apple and Intel: `Homeflight_<version>_universal.dmg` |
| Command line | `hf-cli`, a tool for developers |
| Relay | Linux, in containers (`server/deploy/`) |
| iPhone, iPad, Android | apps with closed source, on this engine |

**The Mac app is signed** by its developer, David Vilela Freire, and notarised by Apple: the first time, macOS says that it was
downloaded from the Internet and asks if you want to open it. **The installer for Windows is not signed yet**, so Windows warns
about it. Compare it first with its line in `SHA256SUMS` (`Get-FileHash Homeflight-setup.exe` in PowerShell). If it is the same,
at "Windows protected your PC" choose "More info" and "Run anyway". Where Smart App Control is on it may block the installer
with no way to go on. If the firewall asks about Homeflight, choose "Allow": otherwise what you send at home goes by the relay.

The Linux packages are not signed: compare their sums too.

## How a send travels

1. **Directly**, over [iroh](https://github.com/n0-computer/iroh) (QUIC): on the same network the devices find each other by
   mDNS, and across the Internet they try to open a way through their routers.
2. **Through a relay**, when no direct way opens. It passes on encrypted bytes and keeps none. It
   lets through so much a day for each device: 200 MiB, unless whoever runs it changes `free_quota`.
3. **Later**, when the other device is off. The send waits on the device that sends it, or on a computer of yours that you
   leave on, which cannot open it either.

It goes on where it stopped after a cut, and it says "delivered" only when the other device has signed that it has
everything.

## Security, in short

- **Content:** [age](https://age-encryption.org) with a hybrid post-quantum recipient (ML-KEM-768 and X25519). Each device
  has its own keys; the ones that open files change every 7 days and are deleted after 14. The sender signs, inside the
  encryption, the list of what it sends.
- **Pairing:** a QR code, a link or a code of nine digits, over Noise, with SPAKE2 for the code. Four emojis on both screens
  tell whether someone is in the middle: compare them.
- **What the relay does know:** the IP addresses of who connects, which mailboxes are on, how much is sent and when, and
  which sends belong to the same pair of devices. It keeps this in memory only, with no database; that it does so is a
  promise of who runs it, not something your device can check.
- **What nothing here protects:** a device that is already in somebody else's hands, or the files once they are saved.
- Which device receives a notification, and when, is seen by Apple or Google; not what it is about.

`spec/threat-model.md` says it all, with what remains possible in each case and the tests behind it.

## Build it

You need Rust (`rust-toolchain.toml` says which; `rustup` installs it the first time `cargo` runs) and, for the app,
Node.js (20.19 or later in its version 20, or 22.12 or later) and the system's web view. The packages of Debian 13 serve
for all of it. Ubuntu 24.04's `nodejs` is too old: take it from [nodejs.org](https://nodejs.org/en/download). Where there is
no `rustup` package, [rustup.rs](https://rustup.rs) has it.

On Windows, install Git and what `desktop/app/README.md` lists under "Build the Windows packages", and use its one command.

```sh
# On Debian 13 or Ubuntu 24.04, first of all
sudo apt install git curl build-essential rustup

git clone https://github.com/homeflight-app/homeflight
cd homeflight

# The command line
cargo build --release --locked -p hf-cli

# The desktop app, here on Debian 13 (on Ubuntu 24.04 without `nodejs npm`: see above)
sudo apt install nodejs npm
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev
npm --prefix desktop/app ci
npm --prefix desktop/app run tauri -- build --bundles deb -- --locked
sudo apt install ./target/release/bundle/deb/Homeflight_*.deb
```

Building the app takes about 4 GB of disk. An `hf-cli` built like this carries the names of your folders inside: it is for
yourself, not to give to others.

`desktop/app/README.md` has the package for Windows; `.github/workflows/release.yml` is how all of them
are built. `desktop/hf-cli/scripts/two-machines.md` pairs two computers from the command line, step by step.

## A relay of your own

The apps come with the project's relay. To use yours, bring it up with `server/deploy/README.md` (Podman, Caddy and a
domain with two names) and write its address in the app, in Settings, Advanced, Relay. Each device says in its card which relay it uses,
so two devices with different ones can still send to each other.

To try it on your own network, `hf-relay` is one program and a file of three lines: see section 2 of
`desktop/hf-cli/scripts/two-machines.md`.

One limit: a phone is woken through Apple or Google with keys that belong to whoever publishes the app, so with a relay of
yours the published phone apps receive nothing while they are closed.

## What is where

| Folder | |
|---|---|
| `spec/` | `architecture.md` (the parts and why), `wire.md` (every byte), `threat-model.md`, the CDDL and test vectors |
| `crates/` | the engine; `hf-core` is its front door, and `hf-ffi` the bridge to Kotlin and Swift |
| `desktop/` | the app (`app`, Tauri and Svelte) and `hf-cli` |
| `server/` | `hf-relay`, `hf-push` (the wakes of phones) and `deploy/` |
| `site/` | the website, homeflight.app, with the page an invitation link opens (`site/README.md`) |
| `i18n/` | the texts of the apps, in seven languages |
| `fuzz/`, `tools/`, `scripts/` | fuzzing, generators and checks |

`CONTRIBUTING.md` has the checks and the limits of the code.

## Contact

- Questions and anything else: toxolabs@protonmail.com
- Something fails, or an idea: an [issue](https://github.com/homeflight-app/homeflight/issues)
- A security fault, always in private: `SECURITY.md`, or the same address with "security" in the subject

## Licences

The engine, the desktop programs and the servers are under the AGPL, version 3 only. Their author also publishes the
phone apps with the same engine under other terms.

| Part | Licence |
|---|---|
| `crates/`, `desktop/`, `server/` | AGPL-3.0-only (`LICENSE`) |
| `i18n/`, `assets/`, `site/`, `scripts/`, `tools/`, `fuzz/` | AGPL-3.0-only, unless listed below |
| `spec/` | CC-BY-4.0 (`LICENSE-CC-BY-4.0`) |
| `i18n/pictures/` (outlines from Noto Emoji) | SIL OFL 1.1 (`i18n/pictures/OFL.txt`) |
| `third_party/` | the licence of each copy |
| The name "Homeflight" and the bird (`brand/` and every icon made from it) | none: all rights reserved (`TRADEMARKS.md`) |

Reports of faults are welcome; code from others is not accepted yet (`CONTRIBUTING.md`).

The licences of other people's code are in `THIRD-PARTY-NOTICES`, which goes in every package, and in
`crates/hf-ffi/THIRD-PARTY-NOTICES`, for the phone apps. After a dependency changes, `python3 -I scripts/notices.py` rewrites
both.
