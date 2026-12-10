# 隐私模式手工验收

所有涉及抹除的测试都使用独立的临时 `data` 目录，EXE 放在该目录外。使用普通版构建即可手工验收。如果需要观察 WebView2 状态，可以使用 README 中启用 `desktop-test` 的构建。

## 验收步骤

| 场景 | 操作与预期 |
| --- | --- |
| 首次开启与修改 | 打开「设置 → 隐私模式」，确认初始为关闭、默认 5 分钟，页面说明忘记密码无法找回和数据不会被加密。尝试输入全角数字、少于四位数字和两次不同的密码。正确设置后当前实例保持解锁。改密、关闭隐私模式、开关抹除模式各用一次错误密码和正确密码，确认只有正确密码能修改。 |
| 启动与会话恢复 | 开启隐私模式后退出。分别恢复会话、用 `--open` 打开、用 `--url` 打开。恢复会话时先收起，首次呼出显示锁屏。检查四个圆点、数字键盘、物理数字键和退格。错误密码应清空并更新提示，正确密码应回到当前页。 |
| 收起计时 | 分别设为「立即」和「1 分钟」。分别从托盘和老板键收起，验证立即锁定、超时前能唤回、到点后窗口仍收起且已锁定。停用老板键媒体暂停，再验证超时仍暂停。另测持续显示超过 1 分钟、Windows 睡眠或休眠超过时限后唤回，以及收起期间回拨时钟。 |
| 锁屏布局和媒体 | 浅色和深色各试一次，关闭动画后错误输入不抖动。用窄窗口和极简模式确认状态提示与键盘完整可见，顶部可拖动，边缘可缩放。准备两个网页标签并播放音视频，分别记录其原静音状态。锁定后全部静音并暂停，解锁后恢复原静音状态，媒体保持暂停。 |
| Rust 侧入口 | 打开设置、书签、历史和 App 组窗口，并保持主窗口的更多菜单或查找栏打开。锁定后它们应关闭，主窗口不显示标题、地址、书签、查找词或状态栏。测试 F12、Ctrl+L、Ctrl+T、Ctrl+H、点击穿透键等快捷键。右键托盘只显示「显示 / 收起窗口」与「退出」，左键和老板键仍能唤回。退出无需输入密码。 |
| 网页原生交互 | 用本地测试页面触发 `window.open`、网页右键、HTTP 认证、网页脚本对话框、浏览器权限提示、下载和外部协议。锁定时这些入口都不能弹出可操作的窗口。锁定前另开一个 DevTools 窗口，记录锁定后它是否仍存在。 |
| 抹除与恢复 | 在专用测试目录中开启抹除，核对警告和实际清理路径。在两个实例交替输错，第三次开始提示还剩 2 次，重启后次数应保留。第五次触发后，等所有实例和 WebView2 退出，核对数据目录存在且为空、EXE 未被删除、目录外文件仍在。为只读文件、junction、危险目录、待判定标记和清理进程中途终止分别做一次隔离复测。 |
| App 组与同步 | 使用同一数据目录启动 App 组，各实例应完成就绪握手并保持锁定。只解锁其中一个，其他实例仍保持锁定。改密和关闭隐私模式都要从另一个实例观察结果。锁定期间用另一个实例尝试修改当前实例的标签配置，应被拒绝。 |
| 抹除关闭 | 关闭抹除模式后连续输错超过五次。应保持可继续尝试，无剩余次数警告和清理，正确密码可以解锁。 |

清理遇到长期占用的文件时，失败报告保存在 `%LOCALAPPDATA%\TrayChromePrivacy` 下，后缀为 `.log`。清理中断后，下次启动会先处理待清理状态。

## 本次实测

- Windows 桌面测试使用隔离数据目录。验证了隐私设置、双输确认、改密、恢复会话后首次呼出、`--open` / `--url` 锁定启动、托盘菜单、点击穿透快捷键拦截、管理器关闭、Chrome 渲染数据脱敏，以及正确和错误密码反馈。验证了设置表单的 Input OTP 遮蔽密码、抹除确认显示实际目录、锁屏数字键盘的真实鼠标点击，以及锁定启动时拦截 HTTP 认证弹窗。
- 验证了托盘收起立即锁定、老板键关闭媒体暂停时一分钟后仍在后台暂停媒体，以及解锁后页面重新可见、暂停的媒体保持暂停。实测一次定时触发约 60.5 秒。
- 验证了浅色、深色、150% 缩放下的 280×220 极简窗口、实体键盘、退格、窗口拖动和缩放。
- 验证了跨实例独立解锁、共享改密和关闭、锁定的 App 组完成实际启动握手，以及网页的 `window.open` 在锁定时被拒绝。
- 验证了关闭抹除时输错超过五次、开启后的跨实例共享计数、重启保留、第三次警告、第五次清理、只读文件、junction 目标保留和危险 junction 根目录拒绝。另以待判定的第五次尝试触发清理，终止已清理部分文件的子进程后重新启动，确认剩余文件被清除。
- WebView2 已打开且无主窗口归属的独立 DevTools 窗口，在本机仍可见。锁定期间禁用新的 DevTools 入口，属于主窗口的原生弹窗会收到关闭消息。
- 实体睡眠和休眠、系统时钟实际回拨、权限和下载弹窗的所有 WebView2 版本差异仍需手工验证。单元测试覆盖了时间回拨判定。

## 变更文件

| 范围 | 文件 |
| --- | --- |
| 密码、计数及清理 | `src/privacy.rs`、`src/privacy_wipe.rs`、`src/preferences.rs`、`src/data.rs`、`src/diagnostics.rs`、`src/instances.rs` |
| 窗口和入口 | `src/main.rs`、`src/window_settings.rs`、`src/window_mouse.rs`、`src/chrome.rs`、`src/manager.rs`、`src/library.rs`、`src/tray_menu.rs` |
| 网页控制器和原生交互 | `src/browser.rs`、`src/basic_auth.rs`、`src/userscripts.rs`、`src/userscripts/native.rs` |
| 锁屏和共用输入 | `frontend/src/components/ui/input-otp.tsx`、`frontend/src/chrome/privacy-lock.tsx`、`frontend/src/chrome/main.tsx`、`frontend/src/chrome/chrome.css`、`frontend/src/chrome/navigation.tsx`、`frontend/src/chrome/sheet.tsx`、`frontend/src/lib/chrome.ts` |
| 设置页 | `frontend/src/manager/privacy-settings.tsx`、`frontend/src/manager/settings.tsx`、`frontend/src/lib/manager.ts` |
| 依赖与文档 | `Cargo.toml`、`Cargo.lock`、`frontend/package.json`、`frontend/package-lock.json`、`README.md`、`PRIVACY-ACCEPTANCE.md` |
