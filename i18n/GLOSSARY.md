# Nearlane Localization Glossary (i18n/GLOSSARY.md)

Authoritative bilingual terminology mapping between English (`en`) and Simplified Chinese (`zh-Hans`).
Both languages have equal first-class status across all 5 platforms, CLI, notifications, share extensions, and Web Portal.

| English (`en`) | Simplified Chinese (`zh-Hans`) | Notes |
| --- | --- | --- |
| Nearlane | Nearlane | Brand name; never translated |
| My Fleet | 自有设备 | Paired personal devices with pinned SPKI keys |
| Nearby Guest | 访客 | Unpaired nearby peer using 24-hour ephemeral key |
| Drop Dock | 悬浮舱 | macOS/Windows pre-warmed floating drop target |
| Link Doctor | 链路诊断 | Built-in plain-language transport & discovery diagnostics |
| Offline Queue | 离线队列 | Outbound pending queue when target is unreachable |
| Offline Staged | 离线暂存 | Status label for unreachable Fleet targets |
| Delivery Root | 投递根目录 | Whitelisted destination root folder on receiver |
| Drop-Folder Overwrite Mode | 投递夹覆盖模式 | Opt-in desktop folder mode that moves replaced files to Trash |
| Quarantine Attribute | 隔离标记 | `com.apple.quarantine` (macOS) / `Zone.Identifier` (Windows) |
| Visibility Mode | 可见性模式 | Everyone / Fleet Only / Stealth |
| Everyone | 所有人可见 | Broadcasts device name + ephemeral Guest ID |
| Fleet Only | 仅自有设备可见 | Broadcasts rotating 8-byte HMAC presence token without device name |
| Stealth | 隐身 | Does not broadcast; initiate-only |
| Verification Code | 比对码 | 6-digit SAS code derived from TLS 1.3 exporter |
| Hardware Keystore | 硬件密钥库 | Secure Enclave / TPM 2.0 / Android Keystore StrongBox |
| Software Key Fallback | 软件密钥回退 | Warning badge when hardware keystore is unavailable |
| Web Portal | 访客网页 | Ephemeral LAN browser transfer page (Phase 4) |
| LocalSend Compatibility | LocalSend 兼容 | LocalSend v2.1 Guest-only gateway (Phase 4) |
| Diagnostics Bundle | 诊断包 | Redacted local-only archive created by `nearlane diag export` |
