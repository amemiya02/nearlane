<div align="center">

<img src="assets/icon.png" width="112" height="112" alt="">

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/nearlane-wordmark-white.svg">
  <img src="assets/brand/nearlane-wordmark-black.svg" height="44" alt="Nearlane">
</picture>

<br>

**在附近的设备之间收发文件和消息。无需账号，不经云端，不用互联网。**

[![CI](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml/badge.svg)](https://github.com/amemiya02/nearlane/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/amemiya02/nearlane?color=d93b18)](https://github.com/amemiya02/nearlane/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-14161a)](LICENSE)

[English](README.md) · **简体中文**

<br>

<img src="assets/screenshots/macos-zh.png" width="820" alt="Mac 上的 Nearlane：左侧是我的设备和附近的设备，右侧是消息输入框和最近的传输记录">

</div>

## 能做什么

- **自己的设备**扫码配对一次，之后互传无需确认。对方不在线时，文件会等它上线后自动发送。
- **附近的其他人**需要先征得同意。双方会看到相同的六位验证码，有人在中间拦截就会被发现。
- **文件夹要么完整到达，要么不出现。** 文件经过校验、可靠写入磁盘后才会放到目标位置。传输中断后可以从断点继续。
- **每个系统都是原生应用**：macOS 和 iOS 用 SwiftUI，Windows 用 WinUI，Linux 用 GTK，Android 用 Jetpack Compose，另有命令行。支持简体中文和英文。

## 下载

所有文件都在[发布页面](https://github.com/amemiya02/nearlane/releases/latest)。

| 系统 | 文件 | 说明 |
| --- | --- | --- |
| macOS 15 及以上 | `Nearlane-…-macos-arm64.dmg` | 未经公证。首次打开时在「系统设置 → 隐私与安全性」中允许，然后允许访问本地网络 |
| iOS 26 及以上 | `Nearlane-…-ios.ipa` | 未签名。请用自己的证书或 AltStore 等工具安装 |
| Windows 10 版本 2004 及以上 | `Nearlane-…-windows-x64-setup.exe` 或 `.zip` | zip 版不会添加「发送到」菜单，也无法从其他应用打开配对链接 |
| Linux | `Nearlane-…-linux-x86_64.tar.gz` 或 `-arm64.tar.gz` | 运行 `./install.sh`。应用需要 GTK 4.14 和 libadwaita 1.5，后台服务和命令行不需要 |
| Android 11 及以上 | `Nearlane-…-android.apk` | |

各系统允许的功能：

| | macOS | Windows | Linux | Android | iOS |
| --- | --- | --- | --- | --- | --- |
| 关闭窗口后仍可接收 | 可以 | 可以 | 可以 | 可以，除非手动关闭 | 不可以 |
| 在后台完成发送 | 可以 | 可以 | 可以 | 可以 | 可以 |
| 从其他应用发送 | 共享菜单、服务 | 发送到 | 文件、Dolphin | 分享菜单 | 共享菜单 |

## 命令行

`nearlane` 与各应用使用同一个后台服务。没有桌面环境的电脑上，请自行启动 `nearlaned`，或交给 systemd 管理。

```bash
nearlane devices                          # 有哪些设备
nearlane send --to "Studio Mac" photos/   # 用名称、标识或地址指定设备
echo "三点开会" | nearlane send-text --to iPhone
nearlane pair open                        # 显示给另一台设备用的二维码和链接
nearlane pair join "nearlane://pair?…"
nearlane status                           # 也会说明为什么找不到其他设备
```

`--json` 输出名称固定的数据，便于脚本使用；`--lang zh-Hans` 切换语言；`nearlane help` 列出其余命令。

## 速度

与 0.1.4 版交替运行四次取中位数。测试在一台负载较高的 Mac 上进行，两台“设备”都在本机，实际速度还取决于网络。

| | 0.1.4 | 现在 |
| --- | --- | --- |
| 10,000 个 4 KiB 的文件 | 15.3 秒 | 5.8 秒 |
| 一个 1 GiB 的文件 | 24.6 秒 | 17.9 秒 |
| 一个 1 KiB 的文件 | 367 毫秒 | 191 毫秒 |
| 以 600 kB/s 传输 24 MiB | 30 秒后失败 | 正常送达 |

代价是传输大量小文件时，内存占用约为原来的两倍，每端约 50 MiB。可以用 `tests/versions/compare.py` 自行测量。

## 安全

- 设备通过 P-256 密钥识别彼此。所有连接都使用 QUIC 上的 TLS 1.3，双方都会核对配对时记下的密钥，不依赖证书机构，也不查询任何服务器。密钥保存在只有你能读取的文件中。
- 用二维码或链接配对时会核对一次性密钥，两分钟内有效。用验证码配对时，两台设备都需要确认。
- 0.1.4 及更早版本的验证码可能被中间人伪造。与这些设备通信时没有可核对的验证码，应用会在询问时说明这一点，配对需要使用二维码或链接。
- 陌生设备看到的密钥每天更换，同时等待答复的请求最多八个。选择「仅我的设备」后，Nearlane 的广播不包含名称和身份，但在 Apple 系统上仍会指向设备的网络名称。0.1.4 及更早版本的设备在此模式下无法认出你的设备。
- 对方发来的名称不能决定文件的位置：绝对路径、`..`、链接、保留名称和易混淆的名称都会被拒绝，已有文件不会被替换。在 macOS 和 Windows 上，收到的文件会标记为来自网络，系统会在运行前检查；在 Linux 上，收到的文件没有执行权限。
- Nearlane 只连接本地网络中的地址。只有一个函数可以建立连接，它会检查地址；其他代码如果尝试连接，CI 会失败。

不支持的情况：只有 IPv6 的网络、互相隔离设备的网络（许多访客网络和酒店网络如此），以及通过互联网传输。

## 结构

```mermaid
flowchart LR
    mac[macOS] & win[Windows] & lin[Linux] & cli[命令行] -->|套接字上的 JSON| ipc[nearlane-ipc] --> core
    ios[iOS] & android[Android] -->|C 函数传递 JSON| ffi[nearlane-ffi] --> core
    core[nearlane-core] --> discovery[nearlane-discovery] & transport[nearlane-transport]
    transport --> storage[nearlane-storage] & identity[nearlane-identity] & proto[nearlane-proto]
```

各应用不含业务逻辑，只负责发送请求，并显示引擎持续更新的一份快照。全部接口见 [`api.rs`](crates/nearlane-core/src/api.rs)。

| Crate | 职责 |
| --- | --- |
| `nearlane-core` | 引擎：设备、传输、请求、配对、设置，以及需要记住的数据 |
| `nearlane-transport` | 一条 QUIC 连接，以及如何用它传输大量小文件或少量大文件 |
| `nearlane-storage` | 安全的文件名、暂存、断点续传，以及把完成的文件放到目标位置 |
| `nearlane-discovery` | 用 DNS-SD 查找设备，在 Apple 系统上使用系统自带的服务 |
| `nearlane-identity` | 密钥、配对，以及带签名的「我的设备」列表 |
| `nearlane-proto` | 设备之间传输的数据格式，以及如何保持版本兼容 |
| `nearlane-ipc`、`nearlane-ffi` | 应用与引擎之间的接口 |
| `nearlane-daemon` | 程序 `nearlaned` 和 `nearlane` |

```bash
cargo test --workspace
cargo build -p nearlane-daemon                    # nearlaned 和 nearlane，桌面应用需要它们
cargo xtask i18n export                           # 修改文案之后运行，见 i18n/README.md
python3 tests/ui-states/make.py                   # 生成界面各种状态的示例数据，供测试和截图使用

# macOS 和 iOS：完成后打开 platforms/apple/Nearlane.xcodeproj
cargo build --release --target aarch64-apple-ios-sim -p nearlane-ffi
(cd platforms/apple && xcodegen)

# Android
platforms/android/engine.sh
(cd platforms/android && ./gradlew assembleDebug)

# Linux
cargo run --manifest-path platforms/linux/Cargo.toml

# Windows：nearlaned.exe 需要与应用放在同一文件夹
dotnet build platforms/windows/Nearlane.App -p:Platform=x64
```

`tests/versions` 用于比较两个版本：能否互通，以及哪个更快。

## 许可证

[Apache License 2.0](LICENSE)
