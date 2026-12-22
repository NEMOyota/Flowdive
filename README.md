# Flowdive · 0.3.0-alpha.4

Windows 10 22H2 / Windows 11 x64 的悬浮桌面助手。本版可在明确指令下操作当前前台窗口。请先阅读 [体验说明和安全验收步骤](docs/alpha4.md)，使用 [离线练习页](docs/practice.html)。顶部原生悬浮条负责共享与急停，Tauri v2 和 React 提供登录、范围选择、近期动态与中文输入。客户端不含模型。

## 开始使用

1. 确保系统装有 WebView2 Evergreen，解压完整目录后运行 `Flowdive.exe`。在「控制」中选择自动、耳机或外放。只在可信来源的客户端输入登录信息。
2. 首次输入 SSH 主机名、用户名和密码。可选保存到 Windows 凭据管理器。已保存时输入相同用户名并勾选保存，密码留空即可。客户端核对 ED25519 主机公钥，通过 SFTP 从当前账户的相对路径读取服务密钥。
3. 初始为 Waiting。默认来源是整个主显示器，切换应用会把新画面也共享给服务器。可先通过悬浮条的「桌面」选择其他显示器或单个窗口。关闭隐私内容后点击 **Flow** 开始共享。
4. 按键盘图标结合画面提问或下达明确操作指令。麦克风默认关闭，打开后会传输语音。扬声器按钮独立控制 MiniCPM 实时回答，关闭后仍向 MiniCPM 传入声音与关键帧并保留语音转写。实时回答初始化可能需要数秒。
5. 点击左侧状态查看最近动态。再次点击 Flow 或按全局 **F8** 停止屏幕和音频传输、清空近期记录。关闭面板仅隐藏面板，通过面板顶部或悬浮条、托盘右键菜单退出。

在「记忆」查看会话、水位、队列和重连。点击「新任务 / 清空记忆」将撤销旧动作并重置语音上下文。重连会发送摘要，服务器可能记录内容。

**安全边界**　Waiting 禁止操作。Flow 无任务时仅观察。打开「控制」可关闭电脑操作。默认对敏感或不明确的动作要求本机确认。「控制」中的临时免确认开关仅在本轮 Flow 生效，开启后包括发送、删除和支付在内的动作也可能直接执行。请在可控环境下使用，勿无人值守。服务器会处理共享画面与声音，切勿在共享中打开凭据或敏感资料。

## 开发与检查

需要 Rust、Node.js 24 和 npm。Windows 构建还需要 MSVC、Windows SDK 与 WebView2。CI 工具链版本见 [Windows 工作流](.github/workflows/windows.yml)。

```sh
cargo fmt --all --check
cargo test --locked
cargo test --locked -p flowdive --tests
npm ci --prefix apps/desktop
npm test --prefix apps/desktop
npm run build --prefix apps/desktop
node scripts/check.mjs self-test
node scripts/check.mjs source
```

Windows 下执行 `cargo build --locked --release -p flowdive`。默认 SSH 端口 53837。主机名只在运行时输入，公开构建不得注入个人地址或凭据。部署自定义服务器时，用独立可信渠道核实的 ED25519 公开指纹配置编译变量 `FLOWDIVE_HOST_PIN`。

参考 [早期只读架构归档](docs/phase0.md) 与 [本次升级和测试边界](docs/alpha4.md)。
