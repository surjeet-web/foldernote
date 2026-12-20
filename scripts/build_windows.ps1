# Build FolderNote for Windows (x64 and ARM64): agent, CLI, Explorer shell DLL,
# Tauri UI, NSIS installer and WiX MSI. Run from a Developer PowerShell on Windows.
#
# Usage:
#   pwsh ./scripts/build_windows.ps1                 # both x64 and arm64
#   pwsh ./scripts/build_windows.ps1 -Arch x64       # single architecture
#
# Requirements: Rust stable (MSVC toolchain), cargo-tauri 2.13+, WiX 3.x and
# NSIS (cargo-tauri downloads both automatically), WebView2 bootstrapper.
param(
  [ValidateSet("x64", "arm64", "all")]
  [string]$Arch = "all"
)

$ErrorActionPreference = "Stop"
if (-not $IsWindows) { throw "build_windows.ps1 must run on Windows." }

$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
New-Item -ItemType Directory -Force -Path "build/win", "release" | Out-Null

$Targets = @{
  "x64"   = "x86_64-pc-windows-msvc"
  "arm64" = "aarch64-pc-windows-msvc"
}
$Selected = if ($Arch -eq "all") { @("x64", "arm64") } else { @($Arch) }

foreach ($a in $Selected) {
  $triple = $Targets[$a]
  Write-Host "==> [$a] Installing Rust target $triple"
  rustup target add $triple | Out-Null

  Write-Host "==> [$a] Building fn-agent, fnote and fn_shell_win"
  cargo build --release --target $triple -p fn-agent -p fn-cli --bin fn-agent --bin fnote
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed for $triple" }
  cargo build --release --target $triple -p fn-shell-win
  if ($LASTEXITCODE -ne 0) { throw "shell DLL build failed for $triple" }

  $outDir = "build/win/$a"
  New-Item -ItemType Directory -Force -Path $outDir | Out-Null
  Copy-Item "target/$triple/release/fn-agent.exe" "$outDir/fn-agent.exe" -Force
  Copy-Item "target/$triple/release/fnote.exe" "$outDir/fnote.exe" -Force
  # cdylib is emitted as fn_shell_win.dll (crate name fn-shell-win).
  $dll = Get-ChildItem "target/$triple/release" -Filter "fn_shell_win*.dll" | Select-Object -First 1
  if (-not $dll) { $dll = Get-ChildItem "target/$triple/release" -Filter "fn-shell-win*.dll" | Select-Object -First 1 }
  if (-not $dll) { throw "fn_shell_win.dll was not produced" }
  Copy-Item $dll.FullName "$outDir/fn_shell_win.dll" -Force

  # Per-architecture Tauri overlay: bundles helper binaries into the installer
  # resources and keeps the WiX upgrade code stable across releases.
  $overlay = @{
    bundle = @{
      resources = @{
        "../../build/win/$a/fn-agent.exe" = "bin/fn-agent.exe"
        "../../build/win/$a/fnote.exe"    = "bin/fnote.exe"
        "../../build/win/$a/fn_shell_win.dll" = "shell/fn_shell_win.dll"
      }
      windows = @{
        wix = @{ language = "en-US" }
        nsis = @{ installMode = "currentUser"; languages = @("English") }
      }
    }
  } | ConvertTo-Json -Depth 8
  $overlayPath = "build/win/$a/tauri.overlay.json"
  Set-Content -Path $overlayPath -Value $overlay -Encoding UTF8

  Write-Host "==> [$a] Building Tauri app + NSIS + MSI"
  cargo tauri build --target $triple --bundles nsis,msi --config $overlayPath
  if ($LASTEXITCODE -ne 0) { throw "cargo tauri build failed for $triple" }

  $bundleRoot = "fn-ui/src-tauri/target/$triple/release/bundle"
  $setup = Get-ChildItem "$bundleRoot/nsis" -Filter "*-setup.exe" | Select-Object -First 1
  $msi   = Get-ChildItem "$bundleRoot/msi" -Filter "*.msi" | Select-Object -First 1
  if (-not $setup -or -not $msi) { throw "Expected NSIS and MSI bundles were not produced." }

  Copy-Item $setup.FullName "release/FolderNote-windows-$a-setup.exe" -Force
  Copy-Item $msi.FullName   "release/FolderNote-windows-$a.msi" -Force
  Copy-Item "$outDir/fn_shell_win.dll" "release/FolderNote-shell-$a.dll" -Force
}

# Checksums for Windows artifacts.
$lines = Get-ChildItem release -File | Where-Object { $_.Name -match "^FolderNote-(windows|shell)-" } |
  Sort-Object Name | ForEach-Object {
    $h = (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower()
    "$h  $($_.Name)"
  }
Set-Content -Path "release/SHA256SUMS-windows.txt" -Value ($lines -join "`n") -Encoding ASCII
Write-Host "Windows artifacts written to release/"
Get-ChildItem release -Filter "*windows*" | Format-Table Name, Length
