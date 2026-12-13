<div align="center">

<img src="assets/icon.png" width="112" height="112" alt="Nearlane icon">

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/nearlane-wordmark-white.svg">
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/nearlane-wordmark-black.svg">
  <img src="assets/brand/nearlane-wordmark-black.svg" height="44" alt="Nearlane">
</picture>

<br>

**Zero-account, offline near-field file transfer with five-platform native integration.**

Fast multi-path QUIC mTLS 1.3 transfers, atomic power-loss-durable commits, and native system integration for macOS, iOS, Windows, Linux, and Android.

[![CI](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml/badge.svg)](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/amemiya02/nearlane?color=d93b18)](https://github.com/amemiya02/nearlane/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-14161a)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024-d93b18?logo=rust&logoColor=white)](Cargo.toml)
[![QUIC](https://img.shields.io/badge/QUIC-mTLS%201.3-14161a)](crates/nearlane-transport)
[![Swift](https://img.shields.io/badge/Swift-macOS%20%C2%B7%20iOS-14161a?logo=swift&logoColor=white)](platforms/macos)
[![Kotlin](https://img.shields.io/badge/Kotlin-Android-14161a?logo=kotlin&logoColor=white)](platforms/android)
[![Native Desktop](https://img.shields.io/badge/C%2B%2B23%20%C2%B7%20GTK4-Windows%20%C2%B7%20Linux-14161a)](platforms/linux)

**English** · [简体中文](README.zh-CN.md)

<br>

<img src="assets/screenshots/macos-dashboard.png" width="840" alt="Nearlane on macOS showing My Fleet devices, active multi-path QUIC transfer, Floating Drop Dock, and Nearby Guest SAS verification">

</div>

---

## Why Nearlane

Most LAN transfer tools either ship heavy WebView/Electron shells, lack real crash-safe disk commits, rely on cloud push relays, or break down on 10,000-file folders. Nearlane is engineered around four hard invariants:

1. **Zero Public Internet Connections** — Core, daemon, transport, discovery, storage, IPC, FFI, and thumbnail crates initiate zero outbound internet traffic, perform zero public DNS queries, and include zero telemetry SDKs. Static dependency audits (`deny.toml` + `tests/egress-audit`) ban HTTP client crates everywhere outside the manual-only, cryptographically signed `nearlane-updater`.
2. **High-Frequency Transfers Without Opening the Main Window** — Native system entry points on every OS: pre-warmed non-activating **Floating Drop Dock** & Share Extension on macOS, top-level **Explorer context menu (`IExplorerCommand`)** & DirectComposition Drop Dock on Windows 11, **Nautilus / Dolphin** extensions on Linux, **Direct Share** on Android, and **Share Extension** on iOS. Zero Electron, Tauri, Flutter, or React Native.
3. **Saturate Every Local Link** — Multi-path QUIC (`quinn`) binds sockets directly to wired, Wi-Fi, USB tethering, and Thunderbolt interfaces (`IP_BOUND_IF` / `SO_BINDTODEVICE`), schedules 4 MiB chunks with EMA throughput weights + bounded 64-chunk out-of-order windows + tail redundancy, and packs `< 512 KiB` small files into 4 MiB Arena batches to eliminate per-file handshakes.
4. **Atomic & Power-Loss-Durable Storage** — Every session stages into `.nearlane-staging-<transfer_id>/`, verifies BLAKE3 hashes in memory before writing, flushes media (`syncfs` / `F_FULLFSYNC` / `FlushFileBuffers`), and commits top-level entries atomically (`RENAME_EXCL` / `RENAME_NOREPLACE`) with startup crash recovery. Partial files never appear at final paths.

---

## Screenshots

<table>
  <tr>
    <td align="center" width="66%">
      <img src="assets/screenshots/cli-bilingual.png" width="100%" alt="Nearlane bilingual CLI in English and Simplified Chinese with Link Doctor">
      <br><sub><b>Bilingual CLI &amp; Link Doctor</b> — First-class <code>en</code> / <code>zh-Hans</code> + unlocalized <code>--json</code></sub>
    </td>
    <td align="center" width="34%">
      <img src="assets/screenshots/ios-app.png" width="230" alt="Nearlane running natively on iOS with Liquid Glass visibility switcher and hardware key status">
      <br><sub><b>Native iOS 26+ App</b> — SwiftUI, <code>NWBrowser</code>, <code>BGContinuedProcessingTask</code>, Live Activity</sub>
    </td>
  </tr>
</table>

---

## Platform Capability Matrix

Nearlane documents real platform constraints transparently instead of hiding OS limits:

| Capability | macOS 15+ | iOS 26+ | Windows 11 23H2+ | Linux (Native) | Android 11+ (API 30+) |
| --- | :---: | :---: | :---: | :---: | :---: |
| **Native UI Stack** | Swift 6.4 · SwiftUI + AppKit | Swift 6.4 · SwiftUI + WidgetKit | C# 15 / .NET 11 WinUI 3 + C++23 | Rust · GTK4 + Libadwaita | Kotlin 2.5 · Jetpack Compose |
| **Background Always-On Receive** | Yes (`SMAppService`) | Foreground only (no APNs) | Yes (`StartupTask`) | Yes (`systemd --user`) | Opt-in (`connectedDevice` service) |
| **My Fleet Auto-Accept** | Yes | While app is foreground | Yes | Yes | While receiving |
| **Continue Sending After Leaving App** | Yes | Yes (`BGContinuedProcessingTask`) | Yes | Yes | Yes (`connectedDevice` service) |
| **System Entry Direct Send** | Share Ext · Services Menu | Share Ext (`<= 1 GiB / 200 items`, APFS clone handoff) | Win11 `IExplorerCommand` · Win10 verb | Nautilus &amp; Dolphin extensions | Direct Share (Sharing Shortcuts) |
| **Floating Drop Dock** | Yes (`NSPanel`) | N/A | Yes (DirectComposition) | No (Wayland limitation) | N/A |
| **Offline Queue (7-Day Reference)** | Yes | Yes | Yes | Yes | Yes |

> When a receiver is unreachable (e.g. an iPhone with Nearlane closed), the sender places file references into the **Offline Queue** without copying content and delivers automatically once the peer comes online.

---

## Download & Install

Prebuilt binaries for every platform are published on [**GitHub Releases**](https://github.com/amemiya02/nearlane/releases/latest):

| Platform | Artifact | Notes |
| --- | --- | --- |
| **macOS** (Apple Silicon) | `Nearlane-<ver>-macos-arm64.dmg` / `.zip` | Includes `Nearlane.app` (with Agent &amp; Share Extension), `nearlaned`, `nearlane`, `nearlane-thumb`. First launch: *System Settings → Privacy &amp; Security → Open Anyway* (unsigned ad-hoc build) and grant **Local Network** permission. |
| **iOS 26+** (ARM64) | `Nearlane-<ver>-ios.ipa` | Unsigned `.ipa` ready for AltStore, SideStore, TrollStore, or Xcode re-signing. Includes Share Extension &amp; Live Activity Widget Extension. |
| **Windows 11 / 10** (x64) | `Nearlane-<ver>-windows-x64-setup.exe`<br>`Nearlane-<ver>-windows-x64.zip` | Self-contained WinUI 3 desktop app (`Nearlane.exe`, auto-starts bundled `nearlaned.exe`, zero .NET/WinAppSDK prerequisites), plus CLI (`cli\nearlane.exe`), `Nearlane.Agent.exe`, `Nearlane.ShellExt.dll`, and firewall script. |
| **Linux** (x86_64 &amp; ARM64) | `Nearlane-<ver>-linux-x86_64.tar.gz` · `linux-arm64.tar.gz` | Includes `nearlaned`, `nearlane`, `nearlane-thumb`, GTK4/Libadwaita `nearlane-linux` (x86_64), `nearlaned.service`, `.desktop`, Nautilus &amp; Dolphin extensions. |
| **Android 11+** (API 30+) | `Nearlane-<ver>-android.apk` | Sideloadable APK embedding `libnearlane_ffi.so` (`arm64-v8a`), `connectedDevice` Foreground Service, Direct Share, and Quick Settings Tile. |

---

## Quick Start (CLI & Daemon)

```bash
# 1. Start the background user-session daemon
nearlaned

# 2. Inspect daemon status (English, Simplified Chinese, or machine JSON)
nearlane status
nearlane --lang zh-Hans status
nearlane --json status

# 3. Pair a Fleet device via 120-second QR URI (ECDSA P-256 SPKI pinning)
nearlane pair open                       # on Device B -> prints nearlane://pair?v=1&...
nearlane pair join "nearlane://pair?..." # on Device A

# 4. Send files, folders, or text
nearlane send --to 192.168.1.42:53318 --fleet-spki <SPKI_HEX> ./project-folder/
nearlane send-text --to 192.168.1.42:53318 "Build 2026.12 ready"

# 5. Diagnose local network links or export a redacted local diagnostics bundle
nearlane doctor
nearlane diag export ./nearlane-diag.json
```

---

## Architecture

```mermaid
flowchart LR
    subgraph Native["Native Platform Surfaces (Zero WebView)"]
        MAC["macOS SwiftUI + NSPanel Agent + ShareExt"]
        IOS["iOS SwiftUI + ShareExt + Live Activity"]
        WIN["Windows WinUI 3 + C++23 Agent/ShellExt"]
        LIN["Linux GTK4/Libadwaita + Nautilus/Dolphin"]
        AND["Android Jetpack Compose + connectedDevice"]
        CLI["nearlane CLI (en / zh-Hans / --json)"]
    end

    subgraph IPC["Unified Local Boundary"]
        CABI["nearlane-ipc (Unix Socket / Named Pipe + C ABI)"]
        FFI["nearlane-ffi (Mobile XCFramework / JNI)"]
    end

    subgraph Core["Shared Rust Core (Edition 2024)"]
        ENG["nearlane-core (redb · Policy · Offline Queue · Link Doctor)"]
        ID["nearlane-identity (ECDSA P-256 · SPKI Pin · Fleet Roster)"]
        DISC["nearlane-discovery (L1 DNS-SD/mDNS · L2 Unicast · L3 BLE)"]
        TRANS["nearlane-transport (Multi-Path QUIC · Arena · ChunkScheduler)"]
        STOR["nearlane-storage (Path Rules · openat · F_FULLFSYNC · Atomic Commit)"]
        PROTO["nearlane-proto (Varint Envelope · Critical Bit · Forward Compat)"]
    end

    MAC & WIN & LIN & CLI --> CABI --> ENG
    IOS & AND --> FFI --> ENG
    ENG --> ID & DISC & TRANS & STOR
    TRANS --> PROTO
    STOR --> PROTO
```

### Workspace Crates

| Crate | Responsibility |
| --- | --- |
| `crates/nearlane-proto` | Wire frame envelope, critical-bit skipping, bounded postcard codec, finalized v1 frame registry |
| `crates/nearlane-identity` | ECDSA P-256 identity keys, TLS 1.3 mTLS SPKI pinning (no 0-RTT), QR/SAS pairing, signed Fleet roster &amp; tombstones |
| `crates/nearlane-discovery` | L1 `_nearlane._udp` DNS-SD/mDNS, `Everyone` / `FleetOnly` (8B rotating HMAC) / `Stealth`, L2 fingerprinted unicast cache |
| `crates/nearlane-transport` | `quinn` multi-path `MultiPathLink`, `PathAttach` HMAC binding, `ControlResume` failover, EMA `ChunkScheduler`, Arena &amp; 4 MiB chunks |
| `crates/nearlane-storage` | Unified cross-platform path validation, `openat(O_NOFOLLOW)`, bidi escaping, quarantine, session commit &amp; crash recovery |
| `crates/nearlane-core` | `NearlaneEngine`, schema-versioned `redb`, receiver-side routing whitelist, Guest rate limiter, 7-day offline queue, Link Doctor, 50 MiB redacted ring log |
| `crates/nearlane-ipc` | Local IPC (`v0`/`v1` negotiation, `LOCAL_PEERCRED`/`SO_PEERCRED` UID check, 10 Hz progress) + C ABI (`include/nearlane_ipc.h`) |
| `crates/nearlane-daemon` | `nearlaned` background daemon and `nearlane` bilingual CLI |
| `crates/nearlane-ffi` | Mobile C/JNI FFI (`include/nearlane_ffi.h`) + lock-free iOS App Group Fleet snapshot &amp; `Outbox/` handoff |
| `crates/nearlane-thumb` | Isolated pure-Rust JPEG thumbnail subprocess (`<= 256×256`, `<= 32 KiB`) |
| `crates/nearlane-updater` | Standalone manual-only updater with ECDSA P-256 manifest signatures &amp; BLAKE3 artifact verification |
| `crates/nearlane-webportal` | Opt-in ephemeral LAN Web Portal (`#fragment` 256-bit ChaCha20-Poly1305 encryption, 10 min / 1-session TTL) |
| `crates/nearlane-compat-ls` | Opt-in LocalSend v2.1 Guest-only compatibility gateway (Fleet fallback strictly forbidden) |

---

## Security & Threat Model

- **Cryptography**: ECDSA P-256 device keys (hardware-backed on Secure Enclave / TPM / Android Keystore StrongBox, with explicit UI badge on software fallback); mandatory mTLS 1.3 (`AES-256-GCM` / `ChaCha20-Poly1305` via `aws-lc-rs`); 0-RTT disabled to prevent replay.
- **Trust Separation**:
  - **My Fleet**: Paired via QR SPKI pinning + 128-bit one-time token (120 s window, 3-attempt lockout) or 6-digit TLS exporter SAS. Signed roster propagation emits visible notifications on all devices; revoking any member creates a signed tombstone and rotates the Fleet presence key immediately.
  - **Nearby Guest**: Ephemeral 24-hour in-memory P-256 key, 6-digit SAS code, max 3 pending offers per peer, 60-second auto-decline, permanent blocklist, separate extension badge + executable warning.
- **Defense in Depth**: Unified path sanitization rejects `..`, absolute paths, Windows device names (`CON`, `NUL`, `COM1`...), colons, trailing dots/spaces, and Unicode NFC + case-fold collisions on all platforms; `openat(O_NOFOLLOW)` blocks symlink escape; `com.apple.quarantine` / `Zone.Identifier` is enforced and never exempted for executables; thumbnails decode in an isolated short-lived subprocess.

---

## Measured Benchmarks (macOS Apple Silicon, `--release`)

Measured on Apple Silicon macOS (APFS NVMe SSD) via `cargo run --release -p nearlane-daemon --example phase0_bench`:

| Metric | Measured | Target |
| --- | ---: | ---: |
| `nearlaned` release idle RSS | **6.95 MiB** | ≤ 25 MiB (macOS) / ≤ 20 MiB (Linux, Win) |
| 10,000 × 4 KiB small files (stage + quarantine + `fsync` + `F_FULLFSYNC` + atomic commit) | **2.311 s** | ≤ 6.0 s (macOS APFS) |
| 128 MiB large file QUIC mTLS 1.3 end-to-end (incl. disk R/W, BLAKE3, `F_FULLFSYNC`) | **176.66 MiB/s (1.48 Gbit/s)** | Cubic default |
| ECDSA P-256 SHA-256 signing latency (1,000 iterations) | **P50 0.13 ms · P95 0.28 ms** | < 50 ms |

---

## Build & Verify from Source

```bash
# 1. Validate & export bilingual Fluent i18n catalogs (en + zh-Hans -> Apple/Android/Windows)
cargo xtask i18n export
cargo xtask i18n check

# 2. Run all unit, property, wire-compat, power-loss, multi-daemon chaos, LocalSend & egress-audit gates
cargo test --workspace

# 3. Build release binaries
cargo build --release -p nearlane-daemon -p nearlane-ipc -p nearlane-ffi -p nearlane-thumb

# 4. Build native macOS & iOS Xcode projects (macOS with Xcode & XcodeGen)
(cd platforms/macos && xcodegen generate && xcodebuild -project Nearlane.xcodeproj -scheme NearlaneApp -configuration Release CODE_SIGNING_ALLOWED=NO build)
(cd platforms/ios && xcodegen generate && xcodebuild -project NearlaneiOS.xcodeproj -scheme NearlaneiOS -configuration Release -sdk iphoneos CODE_SIGNING_ALLOWED=NO build)
```

---

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
