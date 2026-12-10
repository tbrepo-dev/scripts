# Brings this History Filler folder up to date from GitHub. Run it by
# double-clicking "Update History Filler.bat". Your profile is stored in the
# browser, not in this folder, so it isn't touched.
param(
  [string]$Zip,                    # use a ZIP already on disk (for testing)
  [string]$Folder = $PSScriptRoot  # the folder to update
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$source = 'https://github.com/tbrepo-dev/scripts/archive/HEAD.zip'

# The build number in filler.js, such as 2026-11-10.20, in a form that sorts.
function Get-Build($dir) {
  $hit = Select-String -LiteralPath (Join-Path $dir 'filler.js') -Pattern 'const BUILD = "(\d{4}-\d{2}-\d{2})\.(\d+)"' | Select-Object -First 1
  if (-not $hit) { throw "No build number found in $dir\filler.js" }
  $date = $hit.Matches[0].Groups[1].Value
  $number = [int]$hit.Matches[0].Groups[2].Value
  [pscustomobject]@{ Name = "$date.$number"; Order = '{0}.{1:D6}' -f $date, $number }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ('hf-update-' + [guid]::NewGuid())
try {
  if (-not (Test-Path -LiteralPath (Join-Path $Folder 'manifest.json'))) { throw 'Run this from inside the History Filler folder.' }
  New-Item -ItemType Directory -Path $work | Out-Null
  if (-not $Zip) {
    Write-Host 'Downloading the latest version from GitHub...'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $Zip = Join-Path $work 'latest.zip'
    Invoke-WebRequest -Uri $source -OutFile $Zip -UseBasicParsing
  }
  $unpacked = Join-Path $work 'files'
  Expand-Archive -LiteralPath $Zip -DestinationPath $unpacked
  $new = Get-ChildItem -LiteralPath $unpacked -Recurse -Directory -Filter 'history-filler' |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'manifest.json') } | Select-Object -First 1
  if (-not $new) { throw 'The download has no history-filler folder in it.' }

  $have = Get-Build $Folder
  $latest = Get-Build $new.FullName
  # Never replace a newer copy (changes not uploaded yet) with an older one.
  if ($latest.Order -le $have.Order) {
    Write-Host "Nothing to update. You have build $($have.Name); GitHub has $($latest.Name)."
  } else {
    Get-ChildItem -LiteralPath $new.FullName -Force | Copy-Item -Destination $Folder -Recurse -Force
    Write-Host "Updated from build $($have.Name) to $($latest.Name)."
    Write-Host 'Now click "Reload extension and this page" in the History Filler popup.'
  }
} catch {
  Write-Host "Update failed: $($_.Exception.Message)" -ForegroundColor Red
  exit 1
} finally {
  if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
