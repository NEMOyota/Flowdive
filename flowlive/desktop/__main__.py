"""Run in the interactive Windows session, separately from the server gateway."""

import asyncio
import sys

from .session import Desktop


def main():
    if sys.platform != "win32":
        raise SystemExit("请在被操作的 Windows 10/11 电脑上启动 Flowdive 桌面助手。")
    from PySide6.QtWidgets import QApplication

    from .view import Panel
    from .windows import Windows

    surface = Windows()
    app = QApplication(sys.argv)
    app.setStyle("Fusion")
    loop = asyncio.new_event_loop()
    asyncio.set_event_loop(loop)
    desk = Desktop(surface)
    panel = Panel(desk, loop)
    surface.controller = int(panel.winId())
    surface.overlay = int(panel.bar.winId())
    panel.show()
    try:
        return app.exec()
    finally:
        panel.voice.close()
        panel.chat.close()
        desk.stop()
        pending = asyncio.all_tasks(loop)
        for task in pending:
            task.cancel()
        loop.run_until_complete(asyncio.gather(*pending, return_exceptions=True))
        if desk.model:
            loop.run_until_complete(desk.model.close())
        loop.close()


if __name__ == "__main__":
    sys.exit(main())
