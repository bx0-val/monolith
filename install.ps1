# Monolith — One-line Windows Installer
# Usage: irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex

$ErrorActionPreference = 'Stop'
$url = 'https://github.com/bx0-val/monolith/releases/latest/download/monolith.exe'
$tmp = Join-Path $env:TEMP 'monolith-installer.exe'

Write-Host 'Downloading Monolith...' -ForegroundColor White
Invoke-WebRequest -Uri $url -OutFile $tmp -UseBasicParsing

Write-Host 'Installing Monolith Ring-0 Focus Guard (UAC prompt will appear)...' -ForegroundColor White
Start-Process -FilePath $tmp -ArgumentList 'install' -Verb RunAs -Wait
Remove-Item $tmp -Force -ErrorAction SilentlyContinue

Start-Sleep -Seconds 2
if (Test-Path 'C:\Program Files\Monolith\monolith.exe') {
    Write-Host 'Monolith is active. Opening window...' -ForegroundColor Green
    Start-Process -FilePath 'C:\Program Files\Monolith\monolith.exe' -ArgumentList 'ui'
} else {
    Write-Host 'Installation did not complete. Run again and accept the UAC prompt.' -ForegroundColor Yellow
}
