<#
.SYNOPSIS
  Builds twins.exe in release mode and packs dist\twins-windows-x64.zip
  (twins.exe + README.md). Used by CI; also works locally.

.DESCRIPTION
  The C runtime is linked statically (see .cargo\config.toml), so the exe
  runs on a clean Windows 10/11 PC with nothing else installed.
  Check the zip with scripts\smoke-test.ps1.
#>
param([string]$OutDir = 'dist')
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$stage = Join-Path $OutDir 'twins-windows-x64'
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item 'target\release\twins.exe', 'README.md' -Destination $stage

$zip = Join-Path $OutDir 'twins-windows-x64.zip'
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
Remove-Item -LiteralPath $stage -Recurse -Force

$item = Get-Item -LiteralPath $zip
"Packed {0} ({1:N0} KiB)" -f $item.FullName, ($item.Length / 1KB)
