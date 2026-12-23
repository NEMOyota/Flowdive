# Windows 操作助手开发指南

本目录保留 alpha.4 的版本号。当前工作分支默认打开本机模式，旧版的 GNU 双文件打包和必须先登录的启动流程仅适用于历史构建。实际机器上的构建、服务状态和验收记录应放在仓库外。普通使用请先看 [README](../README.md)。

## 两条执行路径

| 项目 | 本机操作 | 连接工作站后开启共享 Flow |
| --- | --- | --- |
| 输入范围 | 明确选择一个普通权限的前台窗口 | 所选窗口或显示器，动作仍需核对前台 |
| 观察 | 收到指令后读取相应窗口的无障碍控件 | Windows Graphics Capture 持续采集所选画面并发送给工作站 |
| 任务理解 | 有限中文语法和精确控件名 | Qwen 规划与复查，GUI-Owl 对像素目标定位 |
| 语音 | Windows SAPI 中文识别 | 默认 Paraformer 分段识别，额外的实时陪看默认关闭 |
| 结果证据 | 焦点、控件状态、文本、计数、标签集合等 | 新画面和模型复查。缺少证据会停止，模型也会判断错误 |

### 本机一次操作怎样完成

1. `shell.rs` 绑定用户所选窗口句柄、PID 和进程创建时间。等待状态不执行动作。进入本机 Flow 不启动 WGC、工作站连接或后台视图分析。悬浮条输入框隐藏后，最多等待约一秒让所选窗口重新成为前台，不主动抢焦点。
2. `crates/core/src/local.rs` 只从用户当前指令生成动作。`点击“确定”按钮` 要求按钮的无障碍名称为“确定”。`点击蓝色按钮` 中“蓝色按钮”是练习页给控件设置的名称，没有做颜色识别。`输入「原文」` 需要目标框已获焦点。`点击练习姓名框并输入「小雨」` 会拆成聚焦和输入两步。
3. `access.rs` 在单独的 COM MTA 线程上工作。从指定 HWND 对应的 UIA 元素开始有界查询，初次控件树未就绪可以有限重读。重名、失效、遮挡或超时会停止。参考微软的 [UIA 线程模型](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading)、[获取指定范围内的元素](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-obtainingelements) 和 [IUIAutomation2](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nn-uiautomationclient-iuiautomation2)。
4. `local_driver.rs` 调用与视觉路径共享的本地确认流程。确认有效期 20 秒。执行前重新读取控件身份、位置、焦点和待修改值，检查前台进程、DPI、客户区和落点。移动鼠标后、按下前再核对悬停位置，防止同一窗口内出现覆盖层。
5. `native_input.rs` 集中派发输入，组合键反序释放，文字按 Unicode 原文输入，无需剪贴板。进程权限不可验证、系统管理窗口、密码框或已选中的非空文本会阻止相应本机操作。Windows 对输入派发还有权限限制，见 [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)。
6. 执行后只重读结果，不补点。练习页单击要求计数恰好增加 1。输入要求同一个编辑框获得焦点并精确增加指定字符串。一般按钮、右键菜单或自绘控件可能缺乏可验证状态，即使动作生效也可能提示“效果未核实”。此时先检查目标再决定下一步。

### 浏览器加号

- 新建标签页指令要求已选择 Chrome、Edge 或 Firefox 的普通浏览器窗口。浏览器进程名与窗口类须匹配。Firefox 会走相同的保护逻辑，界面语言、垂直标签栏、浏览器版本和标签分组都可能影响可用性。
- 只采用网页文档之外的浏览器控件。先读出已有标签的运行时 ID 和唯一活动标签。优先定位浏览器自身的加号，网页里的同名按钮和模拟标签无权替代它。只有在首次派发前、找不到可用加号但能核实活动标签时才考虑 `Ctrl+T`。也可明确说 `按下 Ctrl+T`。快捷键方案会在确认区显示。
- `点击➕号，新开一个浏览器` 沿用早期验收含义，目标是新增一个标签页。仅说 `点击加号` 会要求说明目标。只有旧标签全部保留、集合恰好多一个 ID 且新增项已激活才算成功。效果不明时，不再尝试另一种方式。
- 已连接工作站且选中单个窗口时，明确的标签指令也会使用本机控件路径。此时共享仍在进行。共享整个显示器时使用视觉路径，无法用同一组标签 ID 证明结果。

## 中断与语音

**F8** 结束 Flow。鼠标或键盘接管、新指令、窗口变化、用户开口均会使待执行动作失效。确认时可移动鼠标到悬浮条，只有本次实体点击能确认。临时免确认不会绕过焦点、身份、有效期、原文和目标检查。切换目标、关闭电脑操作、清空会话或结束 Flow 会撤销免确认。已经发出的事件无法撤回。

默认语音流为 WASAPI → 16 kHz 单声道 → 每帧 20 ms 的活动检测 → 分段识别 → 转写。支持至少 16 kHz 的 F32、I16、I24、I32、U16 输入。约 400 ms 安静后结束一段，含缓冲超过 20 秒则整段忽略。仅转写时，结果只保留为本机预览，不加入任务队列或后续模型请求的会话历史。开启操作后，迟到的转写也不能恢复已被接管的任务。

本机需要 Windows 可用的中文 SAPI 识别引擎。使用内存语音流、通用听写和短指令词表，无法识别时可继续用文字。实现可参考 [SAPI 音频输入](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ee431813%28v%3Dvs.85%29) 和 [加载听写](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ee413304%28v%3Dvs.85%29)。默认模式不会启动 MiniCPM WebSocket 或扬声器。语音可能误识别，请保留人工确认并避免口述敏感内容。

## 工作站协议

客户端校验 Ed25519 主机指纹，使用 SSH 内部的 direct-tcpip 连接到服务器回环地址，无需额外开放公网端口或在本地新建监听。主机名和登录信息在客户端填写。自建服务如需替换主机指纹，应先通过独立可信渠道核实，再使用编译变量 `FLOWDIVE_HOST_PIN`。请勿关闭校验或把个人配置打进安装包。

| 功能 | 服务器端口和路径 | 行为 |
| --- | --- | --- |
| Qwen | `8080/v1/chat/completions` | 观察、规划、效果复查。支持图文消息和 JSON 决策 |
| GUI-Owl | `18723/v1/chat/completions` | 全图初定位、两次局部定位。粗定位坐标不会直接用于点击 |
| Paraformer | `18724/v1/transcribe` | 发送完成分段的语音，返回文字 |
| MiniCPM | `18722/backend` | 可选实时陪看，需在工作站模式明确启用 |

决策端点还承担图像输入与效果复查。若替换决策模型，需要确认新端点能接收同样的图文、返回严格 JSON 且满足当前传输和鉴权方式。纯文本端点需要先分离图像理解步骤。

规划返回值按严格字段类型解析。`review` 若被错误地写成字符串，只允许在首个动作前、同一画面和窗口条件下重新规划一次，新的提案要求确认。不会把字符串解释成授权。单动作请求复查成功即结束。控件、画面、权限或确认失效，执行后证据不足，都不会触发自动重放。每轮任务最多 10 步、16 次规划和复查，限时 90 秒。

## Windows 构建与检查

在 Git 工作区根目录运行。需要 Windows x64、Node 24、npm、Rust MSVC、rustfmt、Clippy、Visual Studio C++ 工具和 Windows SDK。`CARGO_TARGET_DIR` 使用绝对路径，便于后面验证实际 EXE。若外部脚本已经配置好路径，请保留该配置。

```powershell
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $PWD 'target' }
npm.cmd ci --prefix apps/desktop --no-audit --no-fund
npm.cmd test --prefix apps/desktop
npm.cmd run build --prefix apps/desktop
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
node scripts/check.mjs self-test
node scripts/check.mjs source
cargo build --locked --release -p flowdive --target x86_64-pc-windows-msvc
```

`scripts/check.mjs source` 用 Git 枚举受控文件和未忽略的新文件。仅有源码快照时，在独立解压目录先执行 `git init` 以便枚举。MSVC 便携目录只放 `Flowdive.exe`，不打包模型、密钥、浏览器配置或开发工具。用 `node scripts/check.mjs portable <目录>` 分别检查待打包目录和解压结果，并核对文件哈希。

### 可选的隔离测试

以下命令仅针对 Windows 二进制测试目标，包含原生窗口、Chrome 普通与 150% 缩放、Edge、已编译的客户端和 SAPI。需要安装对应的浏览器、WebView2 和中文识别及合成引擎。默认浏览器路径见 `tests/support/browser.rs`。图形测试在新建的 [Windows 桌面](https://learn.microsoft.com/en-us/windows/win32/winstation/desktops) 内使用临时配置和自建控件，不切换输入桌面。浏览器操作限于测试窗内的 UIA Invoke、SetFocus、SetValue 和文本选择。音频仅在内存合成。没有使用真实输入派发、桌面截图或麦克风。

```powershell
cargo test --locked -p flowdive --bin flowdive -- --ignored --nocapture --test-threads=1
```

前端可另用 `playwright-core` 检查合成界面。将依赖装在工作区外部的测试工具目录，将 `NODE_PATH` 指向其 `node_modules`，运行 `node scripts/ui-smoke.mjs "C:\Program Files\Google\Chrome\Application\chrome.exe"`。脚本只渲染已构建的界面，使用模拟 IPC 和临时浏览器上下文，可选的第二个参数是合成页面图像输出目录。

### 单独授权的工作站测试

这两项会通过 SSH 使用真实模型服务，仅上传程序绘制的练习画面和内存合成的短句。前者检查四个服务的健康信息、规划、定位、复查及语音识别，后者在模拟画面源、确认和派发端运行实际驱动。按需单独运行，不能将全工作区的忽略用例当作离线测试一次启动。

```powershell
cargo test --locked -p flowdive --test simulation workstation::workstation_models -- --exact --ignored --nocapture --test-threads=1
cargo test --locked -p flowdive --test simulation workstation::workstation_controller -- --exact --ignored --nocapture --test-threads=1
```

测试会在本地 Windows 交互控制台关闭回显后提示输入。将主机名、用户名和口令用空格分隔，一次输入。请勿在命令参数、文件、聊天记录或日志中提供口令。

## 真实桌面验收

请由操作者本人关闭私人内容，选择独立的非管理员练习窗口并主动开启 Flow，全程保留人工确认。

1. 按 [首页练习顺序](../README.md) 检查蓝色按钮、原文输入和浏览器加号。第二次确认前可先拒绝一次，用于检查没有写入。
2. 另发一次新建标签页指令，在确认时按 F8。确认栏应消失，标签数不能增加。重开后检查麦克风和免确认均已关闭。
3. 重复练习，分别切换窗口、遮住目标、在执行期间接管鼠标。另测主屏与副屏、不同 DPI。确认变更后不会对错误窗口操作。
4. 先关闭电脑操作，再自行开启麦克风，说“点击蓝色按钮”。应只显示识别文字，计数不变。停止 Flow 后本机记录清空。若要试语音操作，再开启电脑操作，核对每步确认，执行中开口应冻结动作。
5. 如需验证在线视觉路径，在等待状态连接工作站，选定单个练习窗口后启动共享，先验证蓝色按钮。按 F8 停止，再断开连接。只记录通过与否、系统版本、缩放和脱敏错误，不收集真实窗口标题、音频、屏幕或登录信息。
