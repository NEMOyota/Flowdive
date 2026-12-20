@echo off
setlocal
cd /d "%~dp0"
if exist "runtime\python.exe" (
    "runtime\python.exe" -B -X utf8 -m flowlive.desktop
    if errorlevel 1 goto failed
    exit /b 0
)
if not exist ".venv-desktop\Scripts\python.exe" (
    py -3.12 -m venv .venv-desktop
    if errorlevel 1 goto failed
)
if not exist ".venv-desktop\.ready-02" (
    ".venv-desktop\Scripts\python.exe" -m pip install --only-binary=:all: -r requirements\desktop.lock
    if errorlevel 1 goto failed
    ".venv-desktop\Scripts\python.exe" -X utf8 -m flowlive.desktop.prepare
    if errorlevel 1 goto failed
    echo installed> ".venv-desktop\.ready-02"
)
".venv-desktop\Scripts\python.exe" -B -X utf8 -m flowlive.desktop
if errorlevel 1 goto failed
exit /b 0
:failed
echo Could not start Flowdive. Check docs\desktop.md. The source package needs Python 3.12 x64.
pause
exit /b 1
