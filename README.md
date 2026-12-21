# Flowdive · 0.3.0 Phase 0

Windows 10 22H2 / Windows 11 x64 的悬浮桌面助手。当前分支是**只读联调版**。顶部原生悬浮条负责共享与急停，Tauri v2 和 React 提供登录、范围选择、近期动态与中文输入。客户端不含模型。

## 开始使用

1. 确保系统装有 WebView2 Evergreen，解压完整目录后运行 `Flowdive.exe`。使用耳机。只在可信来源的客户端输入登录信息。
2. 在已配置服务器的构建中，输入用户名和密码。可选保存到 Windows 凭据管理器。已保存时输入相同用户名并勾选保存，密码留空即可。客户端核对 ED25519 主机公钥，通过 SFTP 从当前账户的相对路径读取服务密钥。
3. 初始为 Waiting。默认来源是整个主显示器，切换应用会把新画面也共享给服务器。可先通过悬浮条的「桌面」选择其他显示器或单个窗口。关闭隐私内容后点击 **Flow** 开始共享。
4. 按键盘图标结合画面提问。麦克风默认关闭，打开后会传输语音。扬声器按钮独立控制 MiniCPM 实时回答，关闭后保留语音转写。实时回答初始化可能需要数秒。
5. 点击左侧状态查看最近动态。再次点击 Flow 或按全局 **F8** 停止屏幕和音频传输、清空近期记录。关闭面板仅隐藏面板，断开连接和退出请用设置页。

**安全边界**　Phase 0 只能分析。键鼠注入、敏感操作确认界面和多步执行均未开放。服务器会处理共享画面与声音，服务端临时文件的清理需要单独核验。不要在共享中打开凭据或敏感资料。

## 开发与检查

需要 Rust、Node.js 24 和 npm。Windows 构建还需要 MSVC、Windows SDK 与 WebView2。CI 工具链版本见 [Windows 工作流](.github/workflows/windows.yml)。

```sh
cargo fmt --all --check
cargo test --locked
npm ci --prefix apps/desktop
npm test --prefix apps/desktop
npm run build --prefix apps/desktop
node scripts/check.mjs self-test
node scripts/check.mjs source
```

Windows PowerShell 通过编译环境指定部署主机。下面是保留域名示例。主机名不可含协议、用户名或端口。自定义主机还要设置独立可信渠道获得的 ED25519 指纹。

```powershell
$env:FLOWDIVE_SSH_HOST = 'workstation.example.invalid'
# 自定义服务部署需设置 FLOWDIVE_HOST_PIN
cargo build --locked --release -p flowdive
```

默认端口为 53837，默认主机指纹在 Rust 连接模块。地址缺失时登录禁用。编译变量只用于地址和公开指纹，**不要配置账户名、口令、私钥或 API Key**。地址在可执行文件中可见，即使通过 Actions 注入也不保密。公开构建物应当按可公开读取处理。

更多信息见 [Phase 0 架构与验证](docs/phase0.md)。
