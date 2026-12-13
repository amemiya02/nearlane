# Nearlane 共享本地化文案 — 简体中文 (zh-Hans)
# 仅使用 Fluent 受限子集：具名占位符与单数字复数选择器。

app-name = Nearlane
app-tagline = 零账号、离线近场直连的文件流转工具

# 信任模态与可见性
mode-fleet = 自有设备
mode-guest = 访客
mode-webportal = 访客网页
visibility-everyone = 所有人可见
visibility-fleet-only = 仅自有设备可见
visibility-stealth = 隐身

# 设备状态
device-online = 在线
device-offline-staged = 离线暂存
device-ios-open-required = 需打开 Nearlane 接收
device-key-hardware = 硬件密钥保护
device-key-software-warning = 软件密钥回退（当前无硬件密钥库）

# 传输状态
transfer-status-offered = 等待接收确认
transfer-status-transferring = 传输中
transfer-status-verifying = 完整性校验中
transfer-status-syncing = 正在同步落盘
transfer-status-completed = 已完成
transfer-status-paused = 已暂停，可续传
transfer-status-queued = 已进入离线队列
transfer-status-cancelled = 已取消
transfer-status-failed = 传输失败
transfer-progress-summary = { $count ->
    [one] 正在向 { $peer } 发送 { $count } 个项目（{ $bytes }）
   *[other] 正在向 { $peer } 发送 { $count } 个项目（{ $bytes }）
}
transfer-receive-summary = { $count ->
    [one] 正在接收来自 { $peer } 的 { $count } 个项目（{ $bytes }）
   *[other] 正在接收来自 { $peer } 的 { $count } 个项目（{ $bytes }）
}
transfer-completed-report = { $committed ->
    [one] 已保存 { $committed } 项（拒收 { $rejected } 项，跳过 { $skipped } 项）
   *[other] 已保存 { $committed } 项（拒收 { $rejected } 项，跳过 { $skipped } 项）
}

# 访客通知与比对码
guest-offer-title = 来自 { $peer } 的传入传输
guest-offer-body = { $count ->
    [one] { $count } 个项目，共 { $bytes }。比对码：{ $code }
   *[other] { $count } 个项目，共 { $bytes }。比对码：{ $code }
}
guest-verify-warning = 如不核对 6 位比对码，将无法防范局域网内的主动中间人攻击。
guest-executable-warning = 该文件为可执行类型（{ $ext }），落盘后将始终保留隔离标记。
guest-accept = 接受
guest-decline = 拒绝
guest-block = 屏蔽设备

# 配对与自有设备名册
pair-title = 配对新设备
pair-qr-hint = 请在 { $seconds } 秒内使用另一台 Nearlane 设备扫描此二维码。
pair-sas-hint = 请在两台设备上确认 6 位比对码一致：{ $code }
pair-window-expired = 配对窗口已超时，请重新打开配对界面。
pair-window-locked = 失败次数过多，配对入口已自动关闭。
fleet-member-added-title = 自有设备新增成员
fleet-member-added-body = { $device } 已由 { $introducer } 引入自有设备名册。
fleet-member-revoked-title = 已移除自有设备
fleet-member-revoked-body = { $device } 已被吊销，无法再免确认连接。

# 存储与错误代码
err-insufficient-space = 目标卷剩余空间不足（还缺少 { $missing }）。
err-file-too-large = 存在超过目标文件系统单文件大小上限的文件。
err-declined = 对方拒绝了本次传输。
err-busy = 接收方正忙或触发限流，请稍后重试。
err-protocol-version = 协议版本不兼容，请升级 { $side } 的 Nearlane。
err-unauthorized = 无法验证对方设备身份。
err-quota-exceeded = 传输超出安全配额，已终止会话。
err-storage-io = 目标卷写入或同步失败。
err-path-rejected = 文件路径不符合安全规则，已拒收。
err-source-changed = 离线队列中的源文件在投递前已变更或消失：{ $name }
err-db-newer-version = 状态数据库由更高版本的 Nearlane 创建，当前版本无法打开。
storage-non-native-warning = 该目标位置不支持原子提交与掉电持久性保证。

# 链路诊断
doctor-title = 链路诊断
doctor-path-active = 活跃链路：{ $iface }（{ $kind }），速率 { $rate }
doctor-no-peers = 本地网卡上暂未发现附近设备。
doctor-issue-ap-isolation = 当前网络可能开启了设备间隔离（如访客 Wi-Fi）。
doctor-issue-firewall = 本地防火墙可能拦截了 UDP 端口 { $port } 或 mDNS（UDP 5353）。
doctor-issue-vpn = 已启用的 VPN 网卡可能接管了局域网路由。
doctor-issue-local-network-permission = 尚未向 Nearlane 授予本地网络权限。
doctor-action-open-permission = 打开本地网络权限设置

# 访客网页与 Phase 4 提示
webportal-security-banner = 访客网页模式，安全级别较低（仅防被动嗅探，不防主动攻击者）。
webportal-expires = 一次性链接将在 { $minutes } 分钟后或完成一次传输后失效。
localsend-guest-notice = LocalSend v2.1 兼容模式仅按访客规则处理传入文件。

# 通用操作与无障碍标签
action-send = 发送
action-cancel = 取消
action-retry = 重试
action-open-folder = 在文件夹中显示
action-export-diag = 导出诊断包
action-check-updates = 检查更新
action-open-nearlane = 请打开 Nearlane 继续传输
a11y-drop-dock = Nearlane 悬浮舱
a11y-peer-card = 目标设备 { $peer }，状态 { $status }
