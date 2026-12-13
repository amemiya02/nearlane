<div align="center">

<img src="assets/icon.png" width="112" height="112" alt="Nearlane 图标">

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/nearlane-wordmark-white.svg">
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/nearlane-wordmark-black.svg">
  <img src="assets/brand/nearlane-wordmark-black.svg" height="44" alt="Nearlane">
</picture>

<br>

**零账号、离线近场直连、五端原生集成的文件流转工具。**

基于多路径 QUIC mTLS 1.3、会话级原子持久落盘与五端纯原生界面，覆盖 macOS、iOS、Windows、Linux 与 Android。

[![CI](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml/badge.svg)](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/amemiya02/nearlane?color=d93b18)](https://github.com/amemiya02/nearlane/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-14161a)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024-d93b18?logo=rust&logoColor=white)](Cargo.toml)
[![QUIC](https://img.shields.io/badge/QUIC-mTLS%201.3-14161a)](crates/nearlane-transport)
[![Swift](https://img.shields.io/badge/Swift-macOS%20%C2%B7%20iOS-14161a?logo=swift&logoColor=white)](platforms/macos)
[![Kotlin](https://img.shields.io/badge/Kotlin-Android-14161a?logo=kotlin&logoColor=white)](platforms/android)
[![Native Desktop](https://img.shields.io/badge/C%2B%2B23%20%C2%B7%20GTK4-Windows%20%C2%B7%20Linux-14161a)](platforms/linux)

[English](README.md) · **简体中文**

<br>

<img src="assets/screenshots/macos-dashboard.png" width="840" alt="Nearlane macOS 界面：自有设备列表、多路径 QUIC 实时传输、悬浮舱与访客 6 位比对码安全确认">

</div>

---

## 核心特性

Nearlane 围绕四条硬性工程不变量构建：

1. **零公网连接** — 核心引擎、守护进程、传输、发现、存储、IPC、FFI 与缩略图模块均不发起任何公网连接、不做公网 DNS 解析、不含任何遥测 SDK。CI 静态出网审计（`deny.toml` + `tests/egress-audit`）禁止 HTTP 客户端依赖进入 `nearlane-updater` 以外的任何 crate；更新检查仅在用户手动触发时运行并强制校验签名。
2. **高频操作不打开主窗口** — 五端均采用系统原生技术栈（零 Electron / Tauri / Flutter / WebView）：macOS 预热非抢焦**悬浮舱（Drop Dock）**与分享扩展、Windows 11 一级**资源管理器右键菜单（`IExplorerCommand`）**与 DirectComposition 悬浮舱、Linux **Nautilus / Dolphin** 扩展、Android **Direct Share** 与 iOS **Share Extension**。
3. **吃满局域网链路** — 基于 `quinn` 的多路径 QUIC 链路支持显式网卡绑定（`IP_BOUND_IF` / `SO_BINDTODEVICE`）、EMA 吞吐加权块调度、64 块（256 MiB）有界乱序窗口、主控断链即时故障转移（`ControlResume`）与尾部冗余；`< 512 KiB` 小文件聚合为 `4 MiB` Arena 批次传输，消除逐文件握手开销。
4. **原子性与掉电持久性** — 接收端在目标卷暂存目录 `.nearlane-staging-<transfer_id>/` 内完成内存 BLAKE3 校验与写入，经平台批量刷盘（`syncfs` / `F_FULLFSYNC` / `FlushFileBuffers`）后再以非替换语义（`RENAME_EXCL` / `RENAME_NOREPLACE`）顶层原子提交，并支持启动崩溃恢复。残缺文件绝不出现在最终路径。

---

## 使用截图

<table>
  <tr>
    <td align="center" width="66%">
      <img src="assets/screenshots/cli-bilingual.png" width="100%" alt="Nearlane 中英文双语命令行与链路诊断 Link Doctor">
      <br><sub><b>双语命令行与链路诊断</b> — 原生支持 <code>en</code> / <code>zh-Hans</code> 与机器可读 <code>--json</code></sub>
    </td>
    <td align="center" width="34%">
      <img src="assets/screenshots/ios-app.png" width="230" alt="Nearlane iOS 26 原生客户端，内置简体中文、可见性切换与硬件密钥保护">
      <br><sub><b>iOS 26+ 原生应用</b> — SwiftUI、<code>NWBrowser</code>、<code>BGContinuedProcessingTask</code>、灵动岛 Live Activity</sub>
    </td>
  </tr>
</table>

---

## 五端能力矩阵

如实呈现各操作系统的原生边界，不做无法兑现的后台承诺：

| 能力 | macOS 15+ | iOS 26+ | Windows 11 23H2+ | Linux（原生包） | Android 11+（API 30+） |
| --- | :---: | :---: | :---: | :---: | :---: |
| **原生界面技术栈** | Swift 6.4 · SwiftUI + AppKit | Swift 6.4 · SwiftUI + WidgetKit | C# 15 / .NET 11 WinUI 3 + C++23 | Rust · GTK4 + Libadwaita | Kotlin 2.5 · Jetpack Compose |
| **后台常驻接收** | 是（`SMAppService`） | 仅前台（无 APNs） | 是（`StartupTask`） | 是（`systemd --user`） | 可选开启（`connectedDevice`） |
| **自有设备免确认落盘** | 是 | App 在前台时是 | 是 | 是 | 可接收时是 |
| **离开应用后继续发送** | 是 | 是（`BGContinuedProcessingTask`） | 是 | 是 | 是（`connectedDevice` 前台服务） |
| **系统入口直发** | 分享扩展 · 服务菜单 | Share Extension（≤ 1 GiB / 200 项直发，大任务 APFS 克隆交接） | Win11 `IExplorerCommand` · Win10 静态动词 | Nautilus / Dolphin 扩展 | Direct Share（Sharing Shortcuts） |
| **拖拽悬浮舱** | 是（`NSPanel`） | 不适用 | 是（DirectComposition） | 否（Wayland 无全局输入监听） | 不适用 |
| **离线队列（7 天引用）** | 是 | 是 | 是 | 是 | 是 |

> 当接收设备暂时不可达（如 iPhone 未打开 Nearlane）时，发送端将源文件引用加入**离线队列**（不复制内容），对方上线后自动校验证书与文件未变更并投递。

---

## 下载与安装

所有平台的预构建发布包均托管于 [**GitHub Releases**](https://github.com/amemiya02/nearlane/releases/latest)：

| 平台 | 发布产物 | 安装说明 |
| --- | --- | --- |
| **macOS**（Apple Silicon） | `Nearlane-<ver>-macos-arm64.dmg` / `.zip` | 内含 `Nearlane.app`（含常驻 Agent 与分享扩展）及 `nearlaned`、`nearlane`、`nearlane-thumb`。首次启动未公证版本需在 *系统设置 → 隐私与安全性 → 仍要打开* 放行并授予**本地网络**权限。 |
| **iOS 26+**（ARM64） | `Nearlane-<ver>-ios.ipa` | 未签名 `.ipa` 安装包（内含主程序、Share Extension 与灵动岛小组件扩展），支持 AltStore / SideStore / TrollStore 或 Xcode 自签安装。 |
| **Windows 11 / 10**（x64） | `Nearlane-<ver>-windows-x64-setup.exe`<br>`Nearlane-<ver>-windows-x64.zip` | 独立自包含 WinUI 3 桌面客户端（`Nearlane.exe`，双击即用、自动启动内置 `nearlaned.exe`，无需预装 .NET / WinAppSDK），另含命令行工具（`cli\nearlane.exe`）、`Nearlane.Agent.exe`、`Nearlane.ShellExt.dll` 与防火墙配置脚本。 |
| **Linux**（x86_64 &amp; ARM64） | `Nearlane-<ver>-linux-x86_64.tar.gz` · `linux-arm64.tar.gz` | 内含 `nearlaned`、`nearlane`、`nearlane-thumb`、GTK4/Libadwaita 图形客户端 `nearlane-linux`（x86_64）、`systemd --user` 单元与 Nautilus / Dolphin 扩展。 |
| **Android 11+**（API 30+） | `Nearlane-<ver>-android.apk` | 内置 `libnearlane_ffi.so`（`arm64-v8a`）、`connectedDevice` 前台服务、Direct Share 与快捷设置磁贴，可直接侧载安装。 |

---

## 快速上手（命令行与守护进程）

```bash
# 1. 启动用户态后台守护进程
nearlaned

# 2. 查看状态（支持简体中文、英文与 --json）
nearlane --lang zh-Hans status
nearlane --lang en status
nearlane --json status

# 3. 通过 120 秒一次性二维码配对自有设备（ECDSA P-256 SPKI 钉扎）
nearlane pair open                       # 在设备 B 打开配对窗口并生成二维码 URI
nearlane pair join "nearlane://pair?..." # 在设备 A 扫码或粘贴 URI 加入名册

# 4. 发送文件、目录或纯文本
nearlane send --to 192.168.1.42:53318 --fleet-spki <SPKI_HEX> ./project-folder/
nearlane send-text --to 192.168.1.42:53318 "版本 2026.12 已就绪"

# 5. 运行链路诊断或导出本地脱敏诊断包
nearlane doctor
nearlane diag export ./nearlane-diag.json
```

---

## 架构总览

```mermaid
flowchart LR
    subgraph Native["五端原生交互层（零 WebView）"]
        MAC["macOS SwiftUI + NSPanel 悬浮舱 + ShareExt"]
        IOS["iOS SwiftUI + ShareExt + Live Activity"]
        WIN["Windows WinUI 3 + C++23 Agent/ShellExt"]
        LIN["Linux GTK4/Libadwaita + Nautilus/Dolphin"]
        AND["Android Jetpack Compose + connectedDevice"]
        CLI["nearlane 命令行（en / zh-Hans / --json）"]
    end

    subgraph IPC["统一本地边界"]
        CABI["nearlane-ipc（Unix 套接字 / 命名管道 + C ABI）"]
        FFI["nearlane-ffi（移动 XCFramework / JNI）"]
    end

    subgraph Core["共享 Rust 核心（Edition 2024）"]
        ENG["nearlane-core（redb · 策略 · 离线队列 · Link Doctor）"]
        ID["nearlane-identity（ECDSA P-256 · SPKI 钉扎 · 名册）"]
        DISC["nearlane-discovery（L1 DNS-SD/mDNS · L2 单播 · L3 BLE）"]
        TRANS["nearlane-transport（多路径 QUIC · Arena · 块调度器）"]
        STOR["nearlane-storage（路径规则 · openat · F_FULLFSYNC · 原子提交）"]
        PROTO["nearlane-proto（变长信封 · critical 位 · 前向演进）"]
    end

    MAC & WIN & LIN & CLI --> CABI --> ENG
    IOS & AND --> FFI --> ENG
    ENG --> ID & DISC & TRANS & STOR
    TRANS --> PROTO
    STOR --> PROTO
```

---

## 安全模型与防护

- **传输与密钥**：设备身份统一使用 ECDSA P-256（优先硬件密钥库 Secure Enclave / TPM / StrongBox，无硬件底座时明确回退并在界面标注）；强制双向认证 TLS 1.3（`aws-lc-rs`），移除 0-RTT 消除重放面。
- **信任隔离**：
  - **自有设备（My Fleet）**：通过二维码 SPKI 钉扎 + 128 位一次性密钥（120 秒有效，失败 3 次关闭）或 6 位 TLS 导出器比对码建立信任；名册新增在全员设备触发可见通知；吊销即签发墓碑并立即轮换存在性密钥。
  - **访客（Nearby Guest）**：24 小时内存轮换临时密钥 + 6 位比对码，单对端最多 3 个待处理请求，60 秒自动拒绝，支持屏蔽；扩展名独立高亮展示。
- **纵深防御**：跨平台统一拒绝 `..`、绝对路径、Windows 保留设备名（`CON`、`NUL` 等）、冒号、尾随空格/句点及 Unicode NFC+大小写折叠重名；`openat(O_NOFOLLOW)` 防符号链接越界；可执行文件强制附加隔离标记（`com.apple.quarantine` / `Zone.Identifier`）且不可豁免；预览缩略图在独立短命子进程 `nearlane-thumb` 中隔离解码。

---

## 实测性能（macOS Apple Silicon，`--release`）

在 Apple Silicon macOS（APFS NVMe SSD）运行 `cargo run --release -p nearlane-daemon --example phase0_bench` 测得：

| 指标 | 实测值 | 设计目标 |
| --- | ---: | ---: |
| `nearlaned` Release 空闲内存（RSS） | **6.95 MiB** | ≤ 25 MiB（macOS）/ ≤ 20 MiB（Linux、Win） |
| 10,000 个 4 KiB 小文件（暂存 + 隔离标记 + `fsync` + `F_FULLFSYNC` + 原子提交） | **2.311 s** | ≤ 6.0 s（macOS APFS） |
| 128 MiB 大文件 QUIC mTLS 1.3 端到端（含磁盘读写、BLAKE3 与 `F_FULLFSYNC`） | **176.66 MiB/s（1.48 Gbit/s）** | 默认 Cubic |
| ECDSA P-256 SHA-256 签名延迟（1,000 次） | **P50 0.13 ms · P95 0.28 ms** | < 50 ms |

---

## 从源码构建与测试

```bash
# 1. 校验并导出双语 Fluent 文案至 Apple / Android / Windows 原生格式
cargo xtask i18n export
cargo xtask i18n check

# 2. 运行全部单元、属性、跨版本兼容、掉电恢复、混沌、LocalSend 与出网审计门禁
cargo test --workspace

# 3. 编译 Release 核心二进制与本地库
cargo build --release -p nearlane-daemon -p nearlane-ipc -p nearlane-ffi -p nearlane-thumb

# 4. 编译 macOS 与 iOS 原生 Xcode 工程（需 Xcode 与 XcodeGen）
(cd platforms/macos && xcodegen generate && xcodebuild -project Nearlane.xcodeproj -scheme NearlaneApp -configuration Release CODE_SIGNING_ALLOWED=NO build)
(cd platforms/ios && xcodegen generate && xcodebuild -project NearlaneiOS.xcodeproj -scheme NearlaneiOS -configuration Release -sdk iphoneos CODE_SIGNING_ALLOWED=NO build)
```

---

## 开源协议

本项目基于 [Apache License 2.0](LICENSE) 协议开源。
