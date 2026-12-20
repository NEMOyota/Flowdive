# Flowdive 语音指令服务

这是 Linux 服务器组件。Windows 便携版不需要安装它。服务器通过 CPU 运行 [Paraformer 中文 INT8](https://huggingface.co/csukuangfj/sherpa-onnx-paraformer-zh-2023-09-14/tree/def027084691107096b5ebba69785756d63de6c5) 和 [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)，两者使用 Apache-2.0 许可。

在有 Python 3.10 和 systemd 用户会话的 Linux 主机上，从源代码根目录执行以下命令。

```bash
set -eu
dir="$HOME/experiments/flowdive-command-021"
mkdir -p "$dir" "$HOME/.config/systemd/user"
cp server/{command_asr.py,prepare.py,requirements.txt,flowdive-command.service} "$dir/"
cd "$dir"
/usr/bin/python3 -m pip install --only-binary=:all: --target backend -r requirements.txt
/usr/bin/python3 prepare.py
install -m 600 flowdive-command.service "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user enable --now flowdive-command.service
curl -fsS http://127.0.0.1:18724/health
```

只在服务器回环地址监听 18724。用 SSH 转发，不要公开此端口。识别请求只接受单声道 16 kHz IMA ADPCM 语音（每段重置编码器状态，服务器解码成 PCM16），按 20 毫秒对齐，上限 20 秒。服务不保存录音和转写日志。它只返回文本，操作权限、目标窗口、打断和确认由 Windows 端核对。
