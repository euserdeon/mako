<#
.SYNOPSIS
    Builds and packages a portable Windows x64 release bundle for Mako.

.DESCRIPTION
    Compiles the Mako Windows executables listed in `$binaries` in `--release` mode,
    stages them with documentation and license files, computes `SHA256SUMS.txt`, and
    creates `dist/mako-<Version>-windows-x64.zip`.

.EXAMPLE
    .\scripts\package-release.ps1 -Version "0.1.0" -StaticCrt
    .\scripts\package-release.ps1 -Version "0.1.0" -SkipBuild
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$OutputDir = "dist",
    [string]$FfmpegDir = "",
    [switch]$StaticCrt,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot

try {
    if ([string]::IsNullOrWhiteSpace($Version)) {
        $cargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
        if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
            $Version = $Matches[1]
        } else {
            $Version = "0.1.0"
        }
    }

    $cleanVersion = $Version.TrimStart('v')
    $packages = @(
        "shell-bin",
        "finder-bin",
        "settings-bin",
        "calendar-bin",
        "activity-bin",
        "space-bin",
        "notes-bin",
        "calculator-bin",
        "media-bin",
        "desktop-bin",
        "ctl-bin",
        "shell-recovery"
    )
    $binaries = @(
        "mako-shell.exe",
        "mako-finder.exe",
        "mako-settings.exe",
        "mako-calendar.exe",
        "mako-activity.exe",
        "mako-space.exe",
        "mako-notes.exe",
        "mako-calculator.exe",
        "mako-media.exe",
        "mako-desktop.exe",
        "mako-ctl.exe",
        "shell-recovery.exe"
    )

    if (-not $SkipBuild) {
        $prevRustFlags = $env:RUSTFLAGS
        try {
            if ($StaticCrt) {
                $env:RUSTFLAGS = if ([string]::IsNullOrWhiteSpace($prevRustFlags)) {
                    "-C target-feature=+crt-static"
                } else {
                    "$prevRustFlags -C target-feature=+crt-static"
                }
                Write-Host "Building portable static-CRT release binaries..." -ForegroundColor Cyan
            } else {
                Write-Host "Building release binaries..." -ForegroundColor Cyan
            }

            $cargoArgs = @("build", "--release")
            foreach ($pkg in $packages) {
                $cargoArgs += @("-p", $pkg)
            }
            & cargo @cargoArgs
            if ($LASTEXITCODE -ne 0) {
                throw "cargo build failed with exit code $LASTEXITCODE"
            }
        } finally {
            $env:RUSTFLAGS = $prevRustFlags
        }
    }

    $releaseDir = Join-Path $RepoRoot "target\release"
    $outRoot = if ([System.IO.Path]::IsPathRooted($OutputDir)) {
        $OutputDir
    } else {
        Join-Path $RepoRoot $OutputDir
    }
    $bundleName = "mako-$cleanVersion-windows-x64"
    $stageDir = Join-Path $outRoot $bundleName
    $zipPath = Join-Path $outRoot "$bundleName.zip"

    if (Test-Path $stageDir) {
        Remove-Item $stageDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

    foreach ($bin in $binaries) {
        $src = Join-Path $releaseDir $bin
        if (-not (Test-Path $src)) {
            throw "Expected release binary not found: $src"
        }
        Copy-Item $src (Join-Path $stageDir $bin) -Force
    }

    # Optionally stage FFmpeg 8.x / libass shared runtime DLLs next to mako-media.exe when supplied.
    $mediaRuntimeSource = if (-not [string]::IsNullOrWhiteSpace($FfmpegDir)) {
        $FfmpegDir
    } else {
        $env:MAKO_FFMPEG_DIR
    }
    $stagedDlls = New-Object System.Collections.Generic.List[string]
    if (-not [string]::IsNullOrWhiteSpace($mediaRuntimeSource) -and (Test-Path $mediaRuntimeSource)) {
        foreach ($dll in @("avutil-60.dll", "swresample-6.dll", "avcodec-62.dll", "avformat-62.dll", "libass-9.dll", "ass-9.dll", "libass.dll")) {
            $dllSrc = Join-Path $mediaRuntimeSource $dll
            if (Test-Path $dllSrc) {
                Copy-Item $dllSrc (Join-Path $stageDir $dll) -Force
                $stagedDlls.Add($dll)
            }
        }
    }

    foreach ($doc in @("README.md", "CHANGELOG.md", "LICENSE")) {
        $src = Join-Path $RepoRoot $doc
        if (Test-Path $src) {
            Copy-Item $src (Join-Path $stageDir $doc) -Force
        }
    }

    # The icons inside the executables come under a licence that goes with them.
    Copy-Item (Join-Path $RepoRoot "crates/mako-ui/assets/cupertino/LICENSE") (Join-Path $stageDir "LICENSE-CupertinoIcons.txt") -Force

    # Write SHA-256 checksums for every executable (and any bundled runtime DLL) in the staged bundle.
    $sumLines = New-Object System.Collections.Generic.List[string]
    foreach ($bin in $binaries) {
        $hash = (Get-FileHash -Algorithm SHA256 (Join-Path $stageDir $bin)).Hash.ToLowerInvariant()
        $sumLines.Add("$hash  $bin")
    }
    foreach ($dll in $stagedDlls) {
        $hash = (Get-FileHash -Algorithm SHA256 (Join-Path $stageDir $dll)).Hash.ToLowerInvariant()
        $sumLines.Add("$hash  $dll")
    }
    $sumsPath = Join-Path $stageDir "SHA256SUMS.txt"
    [System.IO.File]::WriteAllLines($sumsPath, $sumLines, [System.Text.UTF8Encoding]::new($false))

    if (Test-Path $zipPath) {
        Remove-Item $zipPath -Force
    }
    Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $zipPath -CompressionLevel Optimal

    $zipHash = (Get-FileHash -Algorithm SHA256 $zipPath).Hash.ToLowerInvariant()
    $zipSumsPath = Join-Path $outRoot "$bundleName.zip.sha256"
    [System.IO.File]::WriteAllText(
        $zipSumsPath,
        "$zipHash  $bundleName.zip`n",
        [System.Text.UTF8Encoding]::new($false)
    )

    Write-Host ""
    Write-Host "Packaged Mako $cleanVersion successfully:" -ForegroundColor Green
    Write-Host "  Stage:    $stageDir"
    Write-Host "  Archive:  $zipPath"
    Write-Host "  SHA-256:  $zipHash"
} finally {
    Pop-Location
}
