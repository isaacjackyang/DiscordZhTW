$ErrorActionPreference = 'Stop'
$target = Join-Path $env:LOCALAPPDATA 'DiscordZhTW\Models'
New-Item -ItemType Directory -Path $target -Force | Out-Null
$root = 'https://huggingface.co/tencent/HY-MT1.5-1.8B-GGUF/resolve/265b2e615a7dc9b06c435dc878829ad99a512ba2'
$file = 'HY-MT1.5-1.8B-Q6_K.gguf'
$expected = 'c3819200ab9a79cb29b9a05ce8920e2eb01ae7ce520094fc5b57356494f3c641'
$destination = Join-Path $target $file
if (Test-Path -LiteralPath $destination) {
    if ((Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash -eq $expected) { return }
    throw "Unexpected existing model. Check $destination"
}
Invoke-WebRequest -Uri "$root/License.txt" -OutFile (Join-Path $target 'License.txt') -UseBasicParsing
$partial = "$destination.partial"
if (!(Test-Path -LiteralPath $partial) -or (Get-Item -LiteralPath $partial).Length -lt 1474785216) {
    curl.exe -fsSL -C - --speed-time 60 --speed-limit 500 --retry 3 --connect-timeout 20 -o $partial "$root/$file"
    if ($LASTEXITCODE -ne 0) { throw "Model download interrupted. Run Get-Model.ps1 again to resume." }
}
if ((Get-FileHash -LiteralPath $partial -Algorithm SHA256).Hash -ne $expected) {
    throw "Invalid checksum. Discard $partial before retrying."
}
Rename-Item -LiteralPath $partial -NewName $file
Write-Output "Verified $destination"
