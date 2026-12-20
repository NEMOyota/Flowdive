## Flowdive v0.2.1 · Windows x64 无模型便携版

下载 **Flowdive-Windows-x64.zip**（50.6 MiB）。客户端不含模型权重或 ONNX 推理库，启动时不会下载模型。

### 升级步骤

1. 关闭旧版助手和旧 SSH 转发窗口，将新版完整解压到一个新目录。
2. 确认 Windows 已接入 Tailscale，双击新版 `Connect-nemo.cmd`，保留命令行窗口。新版新增服务器指令转写端口 18724。
3. 启动 `Start-Flowdive.cmd`，输入 Strata API 密钥。先在 `Practice.html` 里测试。

### 语音和隐私

开启「指令」后，电脑检测说话和停顿，语音片段通过 SSH 发往 nemo-server，由 CPU 转写，可能包括环境人声。「对话」由 MiniCPM-o 独立处理，不会触发桌面操作。转写服务不可用时可输入文字，紧急停止请按 F8。

Qwen4、GUI-Owl 和 MiniCPM-o 的显卡分配保持不变。源码包包含转写服务的部署说明。客户端已经过 Linux 自动化和 Qt 离屏测试，尚未在 Windows 真机验证输入、焦点与音频设备。

Windows 包 SHA-256

```text
71ae718851d507e522e6743614251ecafa07f7cbbd65c0955a5e595feae75786
```
