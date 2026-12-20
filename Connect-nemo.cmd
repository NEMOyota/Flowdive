@echo off
setlocal
cd /d "%~dp0"
if not exist "%SystemRoot%\System32\OpenSSH\ssh.exe" (
    echo Install OpenSSH Client from Windows Optional Features.
    pause
    exit /b 1
)
echo Flowdive - Connect to nemo-server over Tailscale.
echo Enter your SSH password if prompted. Keep this window open.
echo Once connected, start Start-Flowdive.cmd and enter your Strata API key there.
echo Close this window or press Ctrl+C to disconnect.
"%SystemRoot%\System32\OpenSSH\ssh.exe" -NT -F none ^
 -o StrictHostKeyChecking=yes -o HostKeyAlgorithms=ssh-ed25519 ^
 -o UserKnownHostsFile=./nemo_known_hosts -o UpdateHostKeys=no ^
 -o ExitOnForwardFailure=yes -o ServerAliveInterval=20 -o ServerAliveCountMax=3 ^
 -o ConnectTimeout=15 ^
 -L 127.0.0.1:18080:127.0.0.1:8080 ^
 -L 127.0.0.1:18722:127.0.0.1:18722 ^
 -L 127.0.0.1:18723:127.0.0.1:18723 ^
 -L 127.0.0.1:18724:127.0.0.1:18724 nemo@nemo-server
if errorlevel 1 (
    echo Connection failed. Check Tailscale, host key, SSH login and local ports.
    pause
    exit /b 1
)
