# Builds the editor, zips the exe and signs the zip for a GitHub release. See docs/releasing.md.
#
#   powershell -File tools/release.ps1
#
# The version comes from the workspace Cargo.toml. The signing key defaults to
# %USERPROFILE%\.stitched-up-release\signing.key; set STITCHED_UP_SIGNING_KEY to use another.
# Tagging and uploading are left to you.

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw "No version in Cargo.toml" }
$key = $env:STITCHED_UP_SIGNING_KEY
if (-not $key) { $key = Join-Path $env:USERPROFILE ".stitched-up-release\signing.key" }
if (-not (Test-Path $key)) { throw "Signing key not found at $key" }
if (git status --porcelain) { throw "The working tree has changes: commit them first, so the build names a clean commit" }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
cargo build --release -p stitched-up-app
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

# The name must contain the target triple (the updater picks its asset by it), and the
# signature is salted with the file name, so the zip must be uploaded under exactly this name.
New-Item -ItemType Directory -Force dist | Out-Null
$name = "stitched-up-app-v$version-x86_64-pc-windows-msvc.zip"
$zip = Join-Path "dist" $name
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path (Join-Path $target "release\stitched-up-app.exe") -DestinationPath $zip
zipsign sign zip $zip $key
if ($LASTEXITCODE -ne 0) { throw "zipsign sign failed" }
zipsign verify zip $zip crates\app\assets\release-signing.pub
if ($LASTEXITCODE -ne 0) { throw "the signed zip doesn't verify against the app's public key" }

Write-Host ""
Write-Host "Signed $zip"
Write-Host "Now tag and publish it:"
Write-Host "  git tag v$version"
Write-Host "  git push origin main v$version"
Write-Host "  gh release create v$version $zip --title v$version --notes `"...`""
