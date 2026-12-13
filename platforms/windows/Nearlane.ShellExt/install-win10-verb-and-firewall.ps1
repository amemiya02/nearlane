# Windows Installer Helper (§4.1, §7.2, D4):
# 1. Adds Windows Firewall inbound rules for QUIC (UDP 53318) and mDNS (UDP 5353) on Private networks only.
# 2. Registers static context-menu verb for Windows 10 22H2 fallback (best-effort D4).

param(
    [string]$InstallDir = "$env:LOCALAPPDATA\Programs\Nearlane"
)

New-NetFirewallRule -DisplayName "Nearlane QUIC Transfer (UDP 53318)" `
    -Direction Inbound -Protocol UDP -LocalPort 53318 -Profile Private -Action Allow -ErrorAction SilentlyContinue

New-NetFirewallRule -DisplayName "Nearlane Local Discovery mDNS (UDP 5353)" `
    -Direction Inbound -Protocol UDP -LocalPort 5353 -Profile Private -Action Allow -ErrorAction SilentlyContinue

# Windows 10 22H2 static context-menu verb fallback (calling `cli\nearlane.exe send`)
$verbPath = "HKCU:\Software\Classes\*\shell\NearlaneSend"
New-Item -Path "$verbPath\command" -Force | Out-Null
Set-ItemProperty -Path $verbPath -Name "(Default)" -Value "Send with Nearlane"
Set-ItemProperty -Path "$verbPath\command" -Name "(Default)" -Value "`"$InstallDir\cli\nearlane.exe`" send `"%1`""
