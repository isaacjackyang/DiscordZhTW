param(
    [string] $LlamaBin,
    [ValidateSet('Auto','CPU','CUDA')][string] $Engine = 'Auto'
)
$ErrorActionPreference = 'Stop'
$base = Join-Path $env:LOCALAPPDATA 'DiscordZhTW'
$runtime = Join-Path $base 'Runtime'
if (!$LlamaBin -and $Engine -eq 'Auto' -and (Test-Path -LiteralPath (Join-Path $runtime 'llama-server.exe'))) {
    return
}

# Verify the pinned upstream archives before extracting anything.
function Get-EngineArchive([string] $Name, [string] $Digest, [string] $Directory) {
    $uri = "https://github.com/ggml-org/llama.cpp/releases/download/b13837/$Name"
    $archive = Join-Path $Directory $Name
    Write-Output "Downloading $Name"
    curl.exe -fSL --retry 3 --connect-timeout 20 --speed-time 60 --speed-limit 500 -o $archive $uri
    if ($LASTEXITCODE -ne 0) { throw "Failed to download $Name" }
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $Digest) {
        throw "Invalid checksum for $Name"
    }
    Expand-Archive -LiteralPath $archive -DestinationPath $Directory -Force
}

$stage = Join-Path $base ('install-' + [guid]::NewGuid().ToString('N'))
$next = Join-Path $stage 'Runtime'
New-Item -ItemType Directory -Path $next -Force | Out-Null
try {
    if ($LlamaBin) {
        $cuda = Test-Path -LiteralPath (Join-Path $LlamaBin 'ggml-cuda.dll')
    } else {
        $cuda = $Engine -eq 'CUDA' -or ($Engine -eq 'Auto' -and (Get-Command nvidia-smi.exe -ErrorAction SilentlyContinue))
        $LlamaBin = $stage
        if ($cuda) {
            Get-EngineArchive 'llama-b13837-bin-win-cuda-13.5-x64.zip' '565b7095dcf6aa1154ea77426acefb35ebf25437a4ea297b58ffe38ccb31dfc8' $stage
            Get-EngineArchive 'cudart-llama-bin-win-cuda-13.5-x64.zip' 'c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba' $stage
        } else {
            Get-EngineArchive 'llama-b13837-bin-win-cpu-x64.zip' '34849d991854bd5c1fe021415e14e872ff58152adc56b51ac91d1e5d3fbe7883' $stage
        }
    }
    $required = @('llama-server.exe','llama-server-impl.dll','llama.dll','llama-common.dll','mtmd.dll',
        'ggml.dll','ggml-base.dll','ggml-cpu-x64.dll','libomp.dll')
    if ($cuda) { $required += @('ggml-cuda.dll','cublas64_13.dll','cublasLt64_13.dll','cudart64_13.dll') }
    foreach ($name in $required) {
        Copy-Item -LiteralPath (Join-Path $LlamaBin $name) -Destination $next
    }
    Get-ChildItem -LiteralPath $LlamaBin -File | Where-Object {
        $_.Name -like 'ggml-cpu-*.dll' -or $_.Name -like 'LICENSE*'
    } | Copy-Item -Destination $next -Force

    # Keep an existing runtime intact until the new one is ready.
    $previous = Join-Path $base ('Runtime-backup-' + [guid]::NewGuid().ToString('N'))
    if (Test-Path -LiteralPath $runtime) {
        Move-Item -LiteralPath $runtime -Destination $previous
    }
    try {
        Move-Item -LiteralPath $next -Destination $runtime
    } catch {
        if ((Test-Path -LiteralPath $previous) -and !(Test-Path -LiteralPath $runtime)) {
            Move-Item -LiteralPath $previous -Destination $runtime
        }
        throw
    }
} finally {
    $folder = Get-Item -LiteralPath $stage
    if ($folder.Parent.FullName -eq (Get-Item -LiteralPath $base).FullName -and
        $folder.Name -match '^install-[0-9a-f]{32}$' -and !($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $folder.FullName -Recurse -Force
    }
}
