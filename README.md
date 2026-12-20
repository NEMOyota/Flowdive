# Flowdive v0.2.0

Windows 10/11 x64 悬浮助手。采集选定窗口，按语音或文字指令执行操作，并用新截图复查结果。

[下载 Windows x64 便携版](https://github.com/NEMOyota/Flowdive/releases/download/v0.2.0/Flowdive-Windows-x64.zip) · [发布说明与校验文件](https://github.com/NEMOyota/Flowdive/releases/tag/v0.2.0) · [详细使用说明](docs/desktop.md)

1. 解压便携包，连接 Tailscale。运行 `Connect-nemo.cmd`，登录后保留命令行窗口。
2. 运行 `Start-Flowdive.cmd`，输入 Strata API 密钥。包内不含登录凭据。
3. 在浏览器中打开 `Practice.html`，选择该窗口并开始预览。确认画面后开启监测，切到悬浮条。
4. 「指令」在本机转写语音，操作时按「我来」接管，按 **F8** 完全停止。「对话」使用 MiniCPM-o，麦克风音频发往服务器，对话不会触发操作。

启用模型分析后，客户端会向配置的模型服务发送指令和窗口截图。请避开敏感信息，在场核对操作。Windows 真机输入、窗口焦点和音频设备尚未验证。
