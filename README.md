# Flowdive

Windows 桌面助手。你可以用普通话下达指令，让助手观察选定的窗口，分步点击、输入和滚动，并通过新截图核对操作结果。

[下载 Windows x64 便携版 v0.1.0](https://github.com/NEMOyota/Flowdive/releases/download/v0.1.0/FlowLive-Windows-x64.zip) · [查看发布记录](https://github.com/NEMOyota/Flowdive/releases)

适用于 Windows 10/11 x64。本版沿用 FlowLive 客户端名称，包含 Python 运行环境和离线中文语音识别模型。看图与规划动作需要自备兼容的视觉模型 API 和密钥。

1. 完整解压，进入 `FlowLive` 文件夹，双击 `Start-FlowLive.cmd`。
2. 连接可信的 Strata 视觉模型服务，HTTPS 地址以 `/v1` 结尾。
3. 用浏览器打开 `Practice.html`，选择练习页窗口并开始预览。确认画面正确后再开启语音和单窗口自主执行。
4. 试着说“帮我在姓名输入小明，在城市输入杭州”。需要停止时按住 **F8** 或点“停止共享”。

**隐私与使用范围**　语音在本机转写。发起模型请求时，客户端会将指令和选定窗口的截图发给配置的服务，授权后会产生真实键鼠输入。请避开敏感窗口。详见包内 `使用说明.txt`。

此版本为桌面预览版。已完成压缩包校验和桌面自动化测试，尚未在 Windows 真机上验证完整操作流程。

**SHA-256**  
`286232b0a2be93d88560b722a666ec66ff747355d856d6d6e0178e046d9e0d41`
