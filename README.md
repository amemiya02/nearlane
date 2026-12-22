<div align="center">

<img src="assets/icon.png" width="112" height="112" alt="">

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/nearlane-wordmark-white.svg">
  <img src="assets/brand/nearlane-wordmark-black.svg" height="44" alt="Nearlane">
</picture>

<br>

**Send files and messages between nearby devices. No account, no cloud, no internet.**

[![CI](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml/badge.svg)](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/amemiya02/nearlane?color=d93b18)](https://github.com/amemiya02/nearlane/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-14161a)](LICENSE)

**English** · [简体中文](README.zh-CN.md)

<br>

<img src="assets/screenshots/macos.png" width="820" alt="Nearlane on a Mac: own and nearby devices on the left, a message field and recent transfers on the right">

</div>

## What it does

- **Your own devices** are paired once, by scanning a code. From then on they send to each other without asking. If one is away, files wait and
  are sent when it is back.
- **Everyone else nearby** has to ask. Both sides see the same six digits, so nobody can sit in between unnoticed.
- **Folders arrive whole or not at all.** Files are checked, written to disk for good and only then moved to their place. An interrupted transfer
  continues where it stopped.
- **Native on every system**: SwiftUI on macOS and iOS, WinUI on Windows, GTK on Linux, Jetpack Compose on Android, and a command line. In English
  and Simplified Chinese.

## Get it

Everything is on the [releases page](https://github.com/amemiya02/nearlane/releases/latest).

| System | File | Good to know |
| --- | --- | --- |
| macOS 15 or later | `Nearlane-…-macos-arm64.dmg` | Not notarized. Allow it once under *System Settings → Privacy & Security*, then allow access to the local network |
| iOS 26 or later | `Nearlane-…-ios.ipa` | Not signed. Install it with your own certificate or a tool such as AltStore |
| Windows 10 version 2004 or later | `Nearlane-…-windows-x64-setup.exe` or `.zip` | The zip does not add *Send to* and cannot open pairing links from other apps |
| Linux | `Nearlane-…-linux-x86_64.tar.gz` or `-arm64.tar.gz` | Run `./install.sh`. The app needs GTK 4.14 and libadwaita 1.5, the service and the command line need neither |
| Android 11 or later | `Nearlane-…-android.apk` | |

What each system allows:

| | macOS | Windows | Linux | Android | iOS |
| --- | --- | --- | --- | --- | --- |
| Receives while the window is closed | Yes | Yes | Yes | Yes, unless you turn it off | No |
| Finishes sending in the background | Yes | Yes | Yes | Yes | Yes |
| Send from other apps | Share menu, Services | Send to | Files, Dolphin | Share menu | Share menu |

## Command line

`nearlane` talks to the background service that the apps use too. On a computer without a desktop, start `nearlaned` yourself or let systemd do it.

```bash
nearlane devices                          # who is there
nearlane send --to "Studio Mac" photos/   # by name, id or address
echo "meeting at 3" | nearlane send-text --to iPhone
nearlane pair open                        # shows a code and a link for the other device
nearlane pair join "nearlane://pair?…"
nearlane status                           # also says what keeps this device from finding others
```

`--json` prints stable names for scripts, `--lang zh-Hans` switches the language, and `nearlane help` lists the rest.

## Speed

Medians of four runs that took turns with version 0.1.4, on one busy Mac, with both devices on it. Real networks add their own limits.

| | 0.1.4 | Now |
| --- | --- | --- |
| 10,000 files of 4 KiB | 15.3 s | 5.8 s |
| One file of 1 GiB | 24.6 s | 17.9 s |
| One file of 1 KiB | 367 ms | 191 ms |
| 24 MiB at 600 kB/s | fails after 30 s | arrives |

Many small files take twice the memory for it, about 50 MiB on each side. Measure it yourself with `tests/versions/compare.py`.

## Security

- Devices know each other by P-256 keys. Every connection uses TLS 1.3 over QUIC, with both sides checked against the key from pairing. There are no
  certificates to trust and nothing to look up. The key is a file that only you can read.
- Pairing with a code or link checks a one-time secret, valid for two minutes. Pairing by comparing digits needs a yes on both devices.
- The digits of version 0.1.4 and older could be forged by somebody in between. With such a device there are none to compare. The apps say so when they ask, and pairing needs the code or link.
- Strangers see a key that changes every day, and at most eight requests can wait for an answer. Under *Only My Devices*, Nearlane announces neither
  name nor identity. On Apple systems, the announcement still leads to the network name of the device. Devices with version 0.1.4 or older do not
  recognize yours in this mode.
- Names from other devices never choose where a file goes: absolute paths, `..`, links, reserved names and look-alikes are refused, and existing files
  are never replaced. On macOS and Windows, what arrives is marked as downloaded so that the system checks it before it runs. On Linux, it is not
  executable.
- Nearlane connects only to addresses on the local network. One function opens connections, it checks the address, and CI fails if other code tries.

What it does not do: IPv6-only networks, networks that keep their devices apart (many guest and hotel networks), and transfers over the internet.

## How it is built

```mermaid
flowchart LR
    mac[macOS] & win[Windows] & lin[Linux] & cli[Command line] -->|JSON over a socket| ipc[nearlane-ipc] --> core
    ios[iOS] & android[Android] -->|JSON over a C function| ffi[nearlane-ffi] --> core
    core[nearlane-core] --> discovery[nearlane-discovery] & transport[nearlane-transport]
    transport --> storage[nearlane-storage] & identity[nearlane-identity] & proto[nearlane-proto]
```

Apps contain no logic of their own. They send requests, and show the one snapshot that the engine keeps up to date: see
[`api.rs`](crates/nearlane-core/src/api.rs) for all of it.

| Crate | Job |
| --- | --- |
| `nearlane-core` | The engine: devices, transfers, approvals, pairing, settings, and what it remembers |
| `nearlane-transport` | One QUIC connection, and moving many small or few large files through it |
| `nearlane-storage` | Safe names, staging, resuming, and moving a finished transfer into place |
| `nearlane-discovery` | Finding devices with DNS-SD, through the system's own service on Apple platforms |
| `nearlane-identity` | Keys, pairing and the signed list of your devices |
| `nearlane-proto` | What travels between devices, and how versions stay compatible |
| `nearlane-ipc`, `nearlane-ffi` | How apps reach the engine |
| `nearlane-daemon` | The programs `nearlaned` and `nearlane` |

```bash
cargo test --workspace
cargo build -p nearlane-daemon                    # nearlaned and nearlane, which the desktop apps need
cargo xtask i18n export                           # after changing words, see i18n/README.md
python3 tests/ui-states/make.py                   # a sample of every state of the interface, for tests and pictures

# macOS and iOS: open platforms/apple/Nearlane.xcodeproj after this
cargo build --release --target aarch64-apple-ios-sim -p nearlane-ffi
(cd platforms/apple && xcodegen)

# Android
platforms/android/engine.sh
(cd platforms/android && ./gradlew assembleDebug)

# Linux
cargo run --manifest-path platforms/linux/Cargo.toml

# Windows: nearlaned.exe has to be in the folder of the app
dotnet build platforms/windows/Nearlane.App -p:Platform=x64
```

`tests/versions` compares two versions: whether they understand each other, and which one is faster.

## License

[Apache License 2.0](LICENSE)
