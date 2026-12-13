# Installs or updates camless from the latest release: downloads camless-setup.exe, checks its
# SHA-256 and runs it silently. The setup asks for administrator rights, and the app asks again
# when it starts the service.
#   irm https://raw.githubusercontent.com/kleju13/camless/main/scripts/install.ps1 | iex
$ErrorActionPreference = 'Stop'
# Windows PowerShell downloads many times slower while it draws a progress bar.
$ProgressPreference = 'SilentlyContinue'
$github = 'kleju13/camless'

$release = Invoke-RestMethod "https://api.github.com/repos/$github/releases/latest" -Headers @{ 'User-Agent' = 'camless-install' } -UseBasicParsing
if ($release.tag_name -isnot [string] -or $release.tag_name -notmatch '^v?[0-9A-Za-z._-]+\z' -or $release.tag_name -match '\.\.') {
  throw "unexpected release tag: $($release.tag_name)"
}
$asset = $release.assets | Where-Object { $_.name -eq 'camless-setup.exe' } | Select-Object -First 1
$sum = $release.assets | Where-Object { $_.name -eq 'camless-setup.exe.sha256' } | Select-Object -First 1
if (-not $asset -or -not $sum) { throw "release $($release.tag_name) has no camless-setup.exe" }
$allowedPrefix = "https://github.com/$github/releases/download/"
if ($asset.browser_download_url -isnot [string] -or
    $sum.browser_download_url -isnot [string] -or
    -not $asset.browser_download_url.StartsWith($allowedPrefix, [System.StringComparison]::Ordinal) -or
    -not $sum.browser_download_url.StartsWith($allowedPrefix, [System.StringComparison]::Ordinal) -or
    $asset.browser_download_url -match '\.\.|[%\\?#\s]' -or
    $sum.browser_download_url -match '\.\.|[%\\?#\s]') {
  throw "release $($release.tag_name) has a download URL outside $allowedPrefix"
}

Write-Host "Downloading camless $($release.tag_name)..."
$dir = Join-Path $env:TEMP "camless-$($release.tag_name)"
New-Item -ItemType Directory -Force $dir | Out-Null
$setup = Join-Path $dir 'camless-setup.exe'
Invoke-WebRequest $asset.browser_download_url -OutFile $setup -UseBasicParsing
# Saved to a file: .Content of an octet-stream download is bytes, not text.
Invoke-WebRequest $sum.browser_download_url -OutFile "$setup.sha256" -UseBasicParsing
$want = ((Get-Content "$setup.sha256" -Raw) -split '\s+')[0]
$have = (Get-FileHash $setup -Algorithm SHA256).Hash
if ($have -ne $want) { Remove-Item $setup; throw "download does not match its checksum ($have, expected $want)" }
Unblock-File $setup

Write-Host 'Installing: answer Yes when Windows asks for administrator rights.'
# Not -Wait: that also waits for the app, which setup opens at the end and which keeps running.
$p = Start-Process $setup '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -PassThru
$null = $p.Handle  # without it, Windows PowerShell loses the exit code
$p.WaitForExit()
if ($p.ExitCode -ne 0) { throw "setup failed with exit code $($p.ExitCode)" }
Remove-Item $dir -Recurse -ErrorAction SilentlyContinue

Write-Host "Installed camless $($release.tag_name) in $env:ProgramFiles\camless, with a Start menu entry."
Write-Host 'The app is opening: answer Yes when Windows asks again, for the service, so CPU temperature works.'
