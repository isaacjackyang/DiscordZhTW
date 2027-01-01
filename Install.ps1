param(
    [string] $LlamaBin,
    [ValidateSet('Auto','CPU','CUDA')][string] $Engine = 'Auto',
    [switch] $NoShortcut
)
$ErrorActionPreference = 'Stop'
$target = Join-Path $env:LOCALAPPDATA 'DiscordZhTW'
$appPath = Join-Path $target 'App'
$exe = Join-Path $appPath 'DiscordZhTW.exe'
if (!(Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml'))) {
    # GitHub Release packages carry the compiled application.
    $source = Join-Path $PSScriptRoot 'DiscordZhTW.exe'
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw 'Extract the entire release ZIP before installing.' }
} else {
    $build = Join-Path $env:LOCALAPPDATA 'DiscordZhTW-cargo'
    cargo build --locked --release --target-dir $build --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
    $source = Join-Path $build 'release\DiscordZhTW.exe'
}
function Confirm-AppClosed {
    if (Get-Process -Name 'DiscordZhTW' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }) {
        throw 'Please exit DiscordZhTW before reinstalling.'
    }
}
Confirm-AppClosed
& (Join-Path $PSScriptRoot 'Get-Model.ps1')
Confirm-AppClosed
& (Join-Path $PSScriptRoot 'Get-Runtime.ps1') -Engine $Engine -LlamaBin $LlamaBin
Confirm-AppClosed
$notices = Join-Path $appPath 'OpenCC'
New-Item -ItemType Directory -Path $notices -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'OpenCC\LICENSE.txt'),(Join-Path $PSScriptRoot 'OpenCC\NOTICE.txt') -Destination $notices -Force
$licenses = Join-Path $PSScriptRoot 'ThirdParty'
if (Test-Path -LiteralPath $licenses) { Copy-Item -LiteralPath $licenses -Destination $appPath -Recurse -Force }
Copy-Item -LiteralPath $source -Destination $exe -Force
Write-Output $exe
if ($NoShortcut) { return }
$desktop = [Environment]::GetFolderPath('DesktopDirectory')
$title = [Diagnostics.FileVersionInfo]::GetVersionInfo($exe).ProductName
$path = Join-Path $desktop ($title + '.lnk')
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($path)
if ($link.TargetPath -and $link.TargetPath -ne $exe) { throw "A different desktop shortcut exists at $path" }
$link.TargetPath = $exe
$link.WorkingDirectory = $appPath
$link.IconLocation = "$exe,0"
$link.Description = $title
$link.Save()
Write-Output $path
