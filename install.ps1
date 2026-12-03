# Monolith — One-line Windows Installer
# Default (with HTTPS browser takeover):
#   irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex
# Block-only mode (no local Root CA installed):
#   $env:MONOLITH_NO_CA='1'; irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex

$ErrorActionPreference = 'Stop'
$noCa = ($env:MONOLITH_NO_CA -eq '1') -or ($args -contains '--no-ca')
$url = 'https://github.com/bx0-val/monolith/releases/latest/download/monolith.exe'
$tmp = Join-Path $env:TEMP 'monolith-installer.exe'

Write-Host ''
Write-Host 'Monolith will install:' -ForegroundColor White
Write-Host '  - Hardened NT AUTHORITY\SYSTEM Windows Service (MonolithGuard)'
Write-Host '  - Windows Filtering Platform (WFP) kernel firewall rules + hosts entries'
if ($noCa) {
    Write-Host '  - Mode: --no-ca (block-only, no Root CA installed; solve at http://127.0.0.1:47391)'
} else {
    Write-Host '  - Local per-machine Root CA (Monolith Local CA) for HTTPS browser tab takeover'
}
Write-Host '  - Full security details & recovery: https://github.com/bx0-val/monolith/blob/main/SECURITY.md'
Write-Host ''

Write-Host 'Downloading Monolith...' -ForegroundColor White
Invoke-WebRequest -Uri $url -OutFile $tmp -UseBasicParsing

$installArgs = if ($noCa) { 'install --no-ca' } else { 'install' }
Write-Host 'Installing Monolith (UAC prompt will appear)...' -ForegroundColor White
Start-Process -FilePath $tmp -ArgumentList $installArgs -Verb RunAs -Wait
Remove-Item $tmp -Force -ErrorAction SilentlyContinue

Start-Sleep -Seconds 2
if (Test-Path 'C:\Program Files\Monolith\monolith.exe') {
    Write-Host 'Monolith is active. Opening window...' -ForegroundColor Green
    Start-Process -FilePath 'C:\Program Files\Monolith\monolith.exe' -ArgumentList 'ui'
} else {
    Write-Host 'Installation did not complete. Run again and accept the UAC prompt.' -ForegroundColor Yellow
}
