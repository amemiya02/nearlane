# Nearlane 显示的全部中文文案。规范见 i18n/STYLE.md。
# 由 `cargo xtask i18n export` 生成各平台的代码。

app-name = Nearlane

# 操作
action-accept = 接受
action-back = 返回
action-cancel = 取消
action-change = 更改…
action-clear-finished = 清除已结束的记录
action-close = 关闭
action-copy = 拷贝
action-copied = 已拷贝
action-decline = 拒绝
action-dismiss = 移除记录
action-done = 完成
action-open = 打开
action-quit = 退出 Nearlane
action-remove = 移除
action-retry = 重试
action-send = 发送
action-settings = 设置
action-share = 共享
action-show-in-folder = 在文件夹中显示
action-show-received = 显示收到的文件

# 设备
devices = 设备
devices-mine = 我的设备
devices-mine-none = 配对你的其他设备，互传文件无需确认。
devices-nearby = 附近
devices-nearby-none = 正在查找设备…
devices-nearby-hint = 请在同一网络中的另一台设备上打开 Nearlane。
device-online = 在线
device-offline = 离线
device-offline-hint = { $name } 上线后会自动发送。
device-pair = 配对…
device-remove = 移除…
device-remove-title = 移除 { $name }？
device-remove-body = 它再向你的任何设备发送内容时，都需要先征得同意。

# 撰写
compose-to = 发送给 { $name }
compose-choose = 选择接收设备
compose-choose-hint = 选中一台设备，然后拖入文件或输入消息。
compose-drop = 将文件或文件夹拖到这里
compose-drop-on = 松开即可发送给 { $name }
compose-add-files = 文件
compose-add-folder = 文件夹
compose-add-photos = 照片
compose-paste = 粘贴
compose-message = 输入消息
compose-remove = 移除 { $name }

# 传输
activity = 传输记录
activity-none = 还没有收发过内容
activity-none-hint = 文件和消息会显示在这里。
items = { $count } 个项目
items-more = { $name } 和另外 { $count } 个项目
transfer-message = 消息
transfer-from = 来自 { $name }
transfer-to = 发送给 { $name }
transfer-progress = { $done } / { $total }
transfer-rate = { $size }/秒
transfer-seconds-left = 剩余 { $count } 秒
transfer-minutes-left = 剩余 { $count } 分钟
transfer-hours-left = 剩余 { $count } 小时
transfer-skipped = { $count } 个项目无法读取，未发送
transfer-rejected = { $count } 个项目无法保存
transfer-compare = 对方设备应显示 { $code }

# 传输状态
status-queued = 等待设备上线
status-connecting = 正在连接…
status-waiting = 等待对方接受
status-sending = 正在发送
status-receiving = 正在接收
status-finishing = 正在保存…
status-sent = 已发送
status-received = 已收到
status-failed = 未完成
status-cancelled = 已取消

# 需要用户决定
approval-files = { $name } 想发送 { $count } 个项目
approval-text = { $name } 想发送一条消息
approval-pairing = { $name } 想与本机配对
approval-pairing-body = 配对后，设备之间互传文件无需确认。请只接受你自己的设备。
approval-code = 验证码
approval-code-hint = 两台设备显示的验证码必须一致。如果不同，说明有人在中间拦截。
approval-no-code = 对方设备的 Nearlane 版本较旧，没有可核对的验证码，无法排除有人在中间。
approval-programs = 其中包含可执行程序。请仅在信任对方时接受。
approval-decline-block = 拒绝并屏蔽

# 通知
notify-received = 收到 { $name } 发来的 { $count } 个项目
notify-message = { $name } 发来一条消息
notify-ready = 可以接收文件
notify-channel-requests = 接收请求
notify-channel-transfers = 传输进度

# 配对
pair-title = 配对设备
pair-intro = 配对后互传文件无需确认；对方不在线时，会在上线后自动发送。
pair-show = 出示二维码
pair-show-hint = 用另一台设备上的 Nearlane 扫描。
pair-expired = 二维码已失效。
pair-renew = 重新生成
pair-copy-link = 拷贝链接
pair-enter = 输入链接
pair-enter-hint = 粘贴另一台设备上的配对链接，或输入它的地址。
pair-enter-field = 链接或地址
pair-scan = 扫描二维码
pair-scan-hint = 将相机对准另一台设备上的二维码。
pair-camera-denied = Nearlane 无法使用相机。请在「设置」中允许，或改为粘贴链接。
pair-start = 配对
pair-compare = { $name } 显示的验证码相同吗？
pair-compare-match = 验证码一致
pair-compare-differ = 不一致
pair-connecting = 正在连接…
pair-waiting = 请在 { $name } 上确认
pair-done = { $name } 已成为你的设备。

# 设置
settings = 设置
settings-name = 名称
settings-name-hint = 其他设备看到的本机名称。
settings-folder = 收到的文件保存到
settings-visibility = 谁可以发现本机
visibility-everyone = 附近所有人
visibility-fleet-only = 仅我的设备
visibility-stealth = 任何人都不能
visibility-stealth-hint = 你仍然可以向他人发送。
settings-login = 登录时打开
settings-login-hint = 让本机随时可以接收。
settings-background = 关闭后继续接收
settings-background-hint = 本机可以接收时会显示一条通知。
settings-address = 地址
settings-report = 导出诊断报告…
settings-report-hint = 用于反馈问题，不包含名称、内容和地址。
settings-report-saved = 诊断报告已保存
settings-version = 版本 { $version }

# 妨碍设备互相发现的问题
problem-network = 没有网络。请与其他设备连接到同一 Wi-Fi 或有线网络。
problem-vpn = VPN 已开启，可能无法发现附近的设备。
problem-engine = Nearlane 的后台服务已停止。
problem-engine-restart = 重新启动

# 从其他 App 共享
share-title = 用 Nearlane 发送
share-open = 请打开 Nearlane 发送。

# 失败原因，与引擎的错误代码一一对应。
error-invalid-request = 此处无法执行该操作。
error-not-found = 该设备已不在附近。
error-not-running = Nearlane 未在后台运行。
error-newer-data = 数据由更新的版本写入，请更新 Nearlane。
error-already-running = Nearlane 已在运行。
error-not-permitted = Nearlane 无法访问本地网络，请在「设置」中允许。
error-discovery-failed = 无法查找附近的设备，请改为输入地址。
error-unreachable = 设备没有响应，可能处于睡眠状态或被防火墙阻挡。
error-connection-lost = 连接已中断。
error-timed-out = 对方设备停止响应。
error-identity-mismatch = 该地址上的设备并非预期的设备。
error-version-mismatch = 版本不兼容，请在两台设备上更新 Nearlane。
error-declined = 对方已拒绝。
error-busy = 对方设备正忙。
error-blocked = 对方设备不接受来自本机的内容。
error-cancelled-by-peer = 对方已停止传输。
error-insufficient-space = 接收设备的空间不足。
error-file-too-large = 有文件超出接收磁盘支持的大小。
error-storage-failed = 无法保存文件。
error-source-changed = 有文件在发送过程中被修改。
error-source-unreadable = 有文件无法读取，可能已被移动或删除。
error-nothing-to-send = 没有可发送的内容。
error-text-too-long = 消息过长，请改为以文件发送。
error-pairing-expired = 未在时限内确认。
error-internal = 发生意外错误。
