# Builds the installer meant for other people: C runtime built in, no paths from this PC inside the exe.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$($env:USERPROFILE)=user --remap-path-prefix=$root=ff"
Set-Location $root
cargo build --release --target-dir target_share
if ($LASTEXITCODE) { throw 'build failed' }
$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
& $iscc /Q "$PSScriptRoot\fractal_forge.iss"
if ($LASTEXITCODE) { throw 'installer failed' }
