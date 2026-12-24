<#
.SYNOPSIS
  Copies Sonari's own code to a checkout of trymakos/sonari, as it is in a commit of Mako.
.DESCRIPTION
  Only what is Sonari's: the rest of Mako stays here, and that repository's build.ps1 fetches it from
  the same commit. It writes files there and nothing else: it neither commits nor pushes.
.EXAMPLE
  .\scripts\export-sonari.ps1 -To ..\sonari
#>
param(
    [Parameter(Mandatory = $true)][string]$To,
    [string]$Commit = "HEAD"
)
$ErrorActionPreference = "Stop"

$folders = "shell/platform-windows/src/sonari", "shell/shell-core/src/sonari", "shell/sonari-bin"
$files = "installer/sonari.nsi", "scripts/package-sonari.ps1", "scripts/sonari-update-key.ps1"

$Commit = (git rev-parse --verify "$Commit^{commit}").Trim()
if ($LASTEXITCODE) { throw "There is no such commit." }
if (-not (Test-Path (Join-Path $To "build.ps1"))) { throw "$To is not a checkout of trymakos/sonari." }
$To = (Resolve-Path $To).Path

$pack = Join-Path ([IO.Path]::GetTempPath()) "sonari-$PID.zip"
try {
    git archive --format=zip -o $pack $Commit -- @folders @files
    if ($LASTEXITCODE) { throw "git could not read that commit." }
    # What was deleted here goes there too.
    foreach ($folder in $folders) {
        $there = Join-Path $To $folder
        if (Test-Path $there) { Remove-Item $there -Recurse -Force }
    }
    Expand-Archive $pack -DestinationPath $To -Force
} finally {
    if (Test-Path $pack) { Remove-Item $pack }
}
[IO.File]::WriteAllText((Join-Path $To "MAKO_COMMIT"), "$Commit`n")
"Sonari's code of $Commit is in $To"
