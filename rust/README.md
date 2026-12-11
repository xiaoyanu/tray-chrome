# TrayChrome Rust 重构版

Windows x64 重构版。Tauri 2 托管 React 界面，Vite 构建浏览器外壳和管理页，两个入口共用 shadcn/ui 组件与 Tailwind CSS 主题。Rust 按实际经过时间驱动窗口淡入淡出，网页和工具栏由 Windows 合成器一起过渡。Win32 负责托盘、全局快捷键、整窗透明度和点击穿透。工具栏和网页标签共用机器上安装的 Microsoft Edge WebView2 Runtime。Rust 程序无需 .NET Desktop Runtime。开发构建可能依赖 Visual C++ x64 运行库。

## 启动和操作

在 `rust` 目录构建后，运行 `target\release\traychrome-rust.exe`。双击启动后驻留托盘，单击托盘图标或按显示 / 隐藏快捷键唤出窗口。命令行用 `--open` 直接显示窗口，显式指定网址或标签也会显示窗口。导航栏默认在底部，包含窗口拖动柄、后退、前进、地址栏、刷新和「更多」。在「更多」中可以把地址栏移到顶部，或打开「设置 → 外观设置」调整位置和快捷项。新标签使用内置起始页。没有保存位置时，在鼠标所在屏幕的右下角打开 360×640 的窄窗（按 DPI 换算）。

设置和命令行中的窗口宽高对应可见内容，程序会按 DPI 加上绘制阴影所需的透明边距。

- `Ctrl+L` 或 `Ctrl+Shift+L` 聚焦地址栏。输入网址或搜索词后，按 `Enter` 在当前标签打开，按 `Alt+Enter` 在新标签打开并切换过去。用 `Ctrl+F` 打开 WebView2 页内查找。
- 在「设置 → 浏览器设置」选择默认搜索引擎（Google、Bing、百度或 DuckDuckGo），点击「应用」或「保存并关闭」后立即生效。内置起始页也可以临时切换搜索引擎。
- `Ctrl+T` 新建标签，`Ctrl+W` 关闭，`Ctrl+Shift+T` 重新打开最近关闭的网页。多标签时显示标签栏和 `+`，可悬停查看完整标题和网址，或拖动排序、中键关闭、右键刷新、复制和关闭标签。用 `Ctrl+Tab` 和 `Ctrl+Shift+Tab` 切换。
- 网页弹窗在当前实例的新标签页打开。按住 `Ctrl+Shift` 并左键点击 HTTP/HTTPS 链接可用系统默认浏览器打开。
- `Alt+←` / `Alt+→` 前进后退。右击导航栏的后退或前进按钮，可从当前标签页的历史列表直接跳转。`Ctrl+R` / `F5` 刷新。
- `F12` 打开当前网页的开发者工具。
- 从「更多 → 手机模式」切换手机和桌面浏览，默认使用手机模式。鼠标拖动或按住 Shift 拖动可以模拟触控手势。
- 点「更多 → 网页缩放」，可用 − / + 和百分比输入框调整网页缩放。支持 30–300%，默认 80%，按网站主机名记忆，同站点的标签会一起更新。「设置 → 浏览器设置」里的网站缩放会随底部「应用」或「保存并关闭」一起保存。也可用 `Ctrl++`、`Ctrl+-` 和 `Ctrl+0`。
- 从「更多 → 代理」启用代理或打开代理设置。填写主机和端口，保存后选「重启实例（使代理生效）」。重启会重新载入当前标签并继续使用原 WebView2 数据目录。若其他实例占用同一目录，需先关闭这些实例。
- 从「更多 → 深色模式」或「设置 → 外观设置」切换主题。默认浅色，主窗口和管理器会一起切换，支持主题的网页也会跟随。
- 托盘右键「广告拦截」可即时启停。到「设置 → 广告拦截」编辑每行一条的拦截规则和允许规则，也可加载内置规则。允许规则优先，初始关闭。
- HTTP Basic Auth 登录框的「记住」按协议、主机和端口保存账号，密码由当前 Windows 用户的 DPAPI 加密。再次打开站点时自动填充，保存的密码失效时重新提示输入。网页右键「Tray Chrome 选项 → 清除本站保存的登录」可删除记忆。
- `Ctrl+Shift+B` 切换极简模式，上下工具栏和标签栏一起收起。按 `Ctrl+L` 或 `Ctrl+T` 可恢复工具栏。拖动顶部边缘中间可移动极简窗口。
- 在「更多 → 窗口透明度」打开滑块。支持 1–100%，滑到 0% 时收起窗口，再唤回则恢复本次调节之前的不透明度。
- `Ctrl+Alt+L` 切换点击穿透。锁定会置顶并将鼠标输入传给下层窗口，也可从托盘右键菜单解锁。
- `Alt+X` 是老板键。隐藏时静音每个网页标签，并暂停顶层页面和同源 iframe 中的 HTML 音视频。唤回时恢复原静音状态，暂停的媒体由用户重新播放。
- 默认快捷键被占用时，分别尝试 `Ctrl+Alt+Shift+L` 和 `Ctrl+Alt+Shift+B`。也可以用 `--instance-hotkey` 和 `--lock-hotkey` 配置固定组合键。
- 使用同一数据目录的运行中实例会自动同步已保存的不透明度、显示 / 隐藏键、锁定键及老板键媒体设置。实例专用快捷键优先。全局组合键被占用时，实例保留当前绑定，等新组合键空出后重试。
- 从「更多 → 收起窗口」回到托盘。点托盘图标显示或收起，从托盘右键菜单选「退出」结束进程。
- 在「设置 → 隐私模式」设置 4 位数字密码。启用后，每次启动进入隐私锁定，窗口收起满设定时长也会锁定。锁定时可以照常从托盘或老板键呼出窗口，然后输入密码。忘记密码无法找回。隐私模式保护界面，数据仍以原有方式存储。
- 抹除模式可单独启用，连续输错 5 次会退出使用同一数据目录的实例并永久清空该目录的内容。先核对确认窗口显示的数据路径。清理失败的报告位于 `%LOCALAPPDATA%\TrayChromePrivacy\*.log`。[隐私模式验收清单](PRIVACY-ACCEPTANCE.md)

默认在 EXE 所在目录创建 `data` 文件夹。设置、会话、收藏夹、历史、脚本、App 组、自定义图标和日志都保存在这里，网页 Cookie、缓存等由 WebView2 保存在 `data\WebView2`。移动程序时可把 EXE 和 `data` 一起带走。命令行指定 `--data-directory <路径>` 时使用指定目录。

通过托盘菜单退出时，浏览器将窗口位置、尺寸、极简模式、HTTP(S) 标签顺序和选中项保存到 `data\session.json`，下次启动时恢复。并行运行的普通实例中，最先取得会话文件锁的实例保存会话。用 `--url` 或 `--tab` 启动的临时实例也可以保存共享设置。共享不透明度随设置即时保存，旧会话的不透明度仍可在首次读取时恢复。最近关闭列表保留本次运行内最多 20 个网页标签。

## 书签、历史、脚本和 App 组

- 「更多 → 收藏夹」和 `Ctrl+Shift+O` 在主窗口打开收藏面板，可收藏当前页、浏览文件夹或打开书签管理器。书签支持右键编辑和删除，也可用中键确认删除。管理器支持文件夹树、搜索、增加、编辑、拖动和删除，也可用记事本打开配置文件并刷新列表。支持浏览器书签 HTML 导入与导出，以及 Chrome 格式 JSON 导入。
- 「更多 → 历史记录」或 Ctrl+H 打开历史。所有同数据目录的 Rust 实例共享最近七天成功访问的 HTTP/HTTPS 页面。支持搜索、在当前标签打开和确认后清空。
- 点「更多 → 设置」或按 Ctrl+Shift+, 打开设置，再选「脚本」。支持启用、停用、新建、编辑、Ctrl+S 保存、URL 预览确认安装、回收站删除及打开脚本目录。网页右键菜单提供「管理脚本」和脚本命令。常见匹配规则、运行时机和 GM 值、样式、资源等 API 已接入。脚本变更后刷新网页生效。原生跨域请求支持 GM_xmlhttpRequest 回调和 GM.xmlHttpRequest Promise。调用须声明对应的 @grant。设置 @connect 后，每次请求及重定向均按域名校验。默认附带目标站点的 WebView2 Cookie，anonymous: true 时不自动附带。匹配的 iframe 也可发起请求。请求使用 Windows 自带的 curl.exe。
- 托盘右键有「App 组管理」和「加载 App 组」，设置里也能打开管理器。可以在「当前运行中」查看、显示、编辑和关闭实例，或把整组保存下来。管理器会记住上次选中的组。导入会创建独立副本，可以复制成新组、在资源管理器中定位所选文件，或将所选组另存到指定路径。支持 PNG/ICO 图标和桌面快捷方式。加载组时先验证条目并等待新实例进入托盘。失败时只清理本次启动的子实例并恢复当前实例的快捷键。
- 从旧 Rust 版升级时，先从托盘退出所有实例。首次运行新版前，可把 `%LOCALAPPDATA%\TrayChromeRustPrototype` 整个复制到 EXE 旁并命名为 `data`，即可继续用原来的设置、收藏夹和网页数据。

命令行支持 --url、可重复的 --tab、--hidden、--size WIDTHxHEIGHT、--position X,Y、--clean 和 --unclean。尺寸和位置以物理像素计。

## 从 C# 版迁移

从托盘退出使用旧配置的所有实例，在原电脑、同一 Windows 账号下运行下面的命令。新目录应尚未创建，父目录需要存在。迁移会复制原版设置、书签、历史、网站缩放、App 组、图标、用户脚本及其数据和 DPAPI 加密的 Basic Auth 记录。App 组索引引用的外部文件也会导入。

~~~powershell
$exe = (Resolve-Path '.\traychrome-rust.exe').Path
$legacy = 'C:\AAA\Traychrome'
$destination = Join-Path (Split-Path -Parent $exe) 'data'
$arguments = '--import-csharp "{0}" --data-directory "{1}"' -f $legacy, $destination
$import = Start-Process -FilePath $exe -ArgumentList $arguments -Wait -PassThru
if ($import.ExitCode -eq 0) { & $exe --data-directory $destination --open }
~~~

要同时带入网站 Cookie 和本地存储，在迁移参数里加上 `--import-webview2 "<旧版 WebView2 数据目录>"`。默认位于 C# 程序旁的 `TrayChrome.exe.WebView2`。该目录应包含 `EBWebView`。请等旧版 WebView2 退出，并在迁移结束前保持旧版关闭。迁移完成后用同一个 `--data-directory` 启动 Rust 版。网站是否继续登录还取决于 Cookie 是否过期及网站自身的会话规则。旧坐标在当前显示器布局下无法唯一定位时，窗口会回到鼠标所在屏幕的默认位置。 [WebView2 用户数据目录](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)

## 构建

在安装了 Node.js 24、Visual Studio C++ 工具和 Windows SDK 的环境中，从 `rust` 目录运行。修改前端后重新执行 Vite 构建，再用 Cargo 嵌入生成的资源。

~~~powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
npm --prefix frontend ci
npm --prefix frontend run check
npm --prefix frontend run build
cargo +stable-x86_64-pc-windows-msvc build --release --locked
~~~

在 `rust` 目录运行 `.\pack.ps1 -Edition Both` 生成两份 Windows x64 单文件 EXE。脚本会安装锁定的前端依赖，并将构建好的前端嵌入 EXE。

- `-Edition Lite` 生成精简版，启用体积优化，使用系统安装的 Microsoft Visual C++ x64 运行库。发行包名称以 `-lite` 结尾。
- `-Edition Full` 生成完整版，静态链接 VC++ 运行库。这是脚本的默认选项。

两版功能相同，均使用系统安装的 Microsoft Edge WebView2 Runtime。压缩包、SHA-256 文件和解包后的 EXE 位于 `target\packages`。

GitHub 发行标签使用纯版本号 `<版本>`，例如 `0.1.0`。将脚本生成的完整版 `TrayChrome-Rust-<版本>-win-x64.zip` 和精简版 `TrayChrome-Rust-<版本>-win-x64-lite.zip` 上传为发行附件。「设置 → 关于 → 检查更新」会识别带有完整版附件的正式发行，并在有新版时提供下载入口。旧版 `rust-v<版本>` 标签仍可识别。

## 复测

启动和运行错误记录在 `data\logs`。

桌面验收使用 Python 3.11+、Node.js 24 和启用 desktop-test 的构建。脚本会在解锁的 Windows 桌面发出鼠标和键盘输入，并通过测试端口读取工具栏状态。性能脚本只需要 Python 3.11+。

~~~powershell
cargo +stable-x86_64-pc-windows-msvc build --release --locked --features desktop-test --target-dir target/library-test
$rust = '.\target\library-test\release\traychrome-rust.exe'
python .\scripts\desktop_check.py $rust --output .\target\session-smoke
~~~

C# 对照用执行任务时的 TrayChrome 工作区源码快照，包含当时尚未提交的 WinForms 窗口宿主和标准 WebView2 控件，使用原仓库 pack.ps1 重新发布两种 Windows x64 版本。为避免测到用户的登录、插件或配置，使用独立发布目录和新的 WebView2 配置目录。

把下面两个变量设为 C# 发行版可执行文件的完整路径，即可复测。比较两个 Rust 构建时，改用 --rust $rust --rust-baseline $oldRust。

~~~powershell
python .\scripts\benchmark.py --rust $rust --cs-framework $csFramework --cs-self-contained $csSelfContained --output .\results\single-tab --tabs 1 --rounds 5
python .\scripts\benchmark.py --rust $rust --cs-framework $csFramework --cs-self-contained $csSelfContained --output .\results\three-tabs --tabs 3 --rounds 3
~~~

每轮交替运行各发行版。窗口可见内容的尺寸约为 900×650 物理像素，网页来自本机 HTTP 服务。首屏时间从启动进程算到页面加载并执行两次动画帧回调。三标签另外等待两个后台页面报告加载完成。显示和老板键隐藏后的内存各取三次采样的中位数。主进程和其 WebView2 子进程的私有内存分别记录，进程树数据为两者之和。脚本也记录工作集，工作集合计可能重复计入共享页。

这是新进程与新网页配置的启动测试。操作系统缓存和 C# 独立版的解包缓存沿用正常机器状态。网页为轻量本地测试页，结果适用于本次机器、版本和测试负载。

### 移植功能验收

使用单独的 desktop-test 构建和隔离配置目录验证四个管理器及其实际浏览器操作。该测试需要 Node.js 24 和 Python 3.11。调试端口只在测试构建且显式设置测试变量时启用。

~~~powershell
cargo +stable-x86_64-pc-windows-msvc build --release --locked --features desktop-test --target-dir target/library-test
python .\scripts\library_check.py .\target\library-test\release\traychrome-rust.exe --output .\target\library-smoke
python .\scripts\browser_settings_check.py .\target\library-test\release\traychrome-rust.exe --output .\target\browser-settings-smoke
python .\scripts\ad_theme_check.py .\target\library-test\release\traychrome-rust.exe --output .\target\ad-theme-smoke
python .\scripts\basic_auth_check.py .\target\library-test\release\traychrome-rust.exe
python .\scripts\userscript_http_check.py .\target\library-test\release\traychrome-rust.exe
python .\scripts\window_parity_check.py .\target\library-test\release\traychrome-rust.exe
python .\scripts\legacy_import_check.py .\target\library-test\release\traychrome-rust.exe
~~~

### 原型实测结果

下表记录移植会话功能前的原型二进制。

Windows 10 22H2，Intel Core i7-12700H。单标签各跑五轮，三标签各跑三轮。C# 基线为 08be705 加当时工作区内的窗口宿主变更。

| 指标（中位数） | Rust | C# 框架依赖版 | C# 独立版 |
|---|---:|---:|---:|
| EXE | 230 KiB | 26.01 MiB | 77.76 MiB |
| 单标签窗口可见 | 53 ms | 748 ms | 1,050 ms |
| 单标签首屏就绪 | 0.67 s | 1.55 s | 1.86 s |
| 单标签显示，主进程私有内存 | 3.4 MiB | 92.8 MiB | 187.0 MiB |
| 单标签显示，含 WebView2 的私有内存 | 238 MiB | 332 MiB | 428 MiB |
| 单标签隐藏，含 WebView2 的私有内存 | 224 MiB | 332 MiB | 428 MiB |
| 三标签全部就绪 | 0.67 s | 1.55 s | 1.91 s |
| 三标签显示，含 WebView2 的私有内存 | 293 MiB | 390 MiB | 478 MiB |
| 三标签隐藏，含 WebView2 的私有内存 | 276 MiB | 389 MiB | 478 MiB |

EXE 大小不含机器上已安装的 WebView2 Runtime 和 Visual C++ 运行库。框架依赖版也不包含单独安装的 .NET Desktop Runtime。

- [原型桌面验收](results/desktop-check.json)
- [单标签逐次数据](results/single-tab/runs.csv) · [中位数](results/single-tab/summary.json)
- [三标签逐次数据](results/three-tabs/runs.csv) · [中位数](results/three-tabs/summary.json)
