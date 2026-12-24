<#
.SYNOPSIS
    Makes the key Sonari's releases are signed with.

.DESCRIPTION
    Writes the public half into `shell/platform-windows/src/sonari/update-key.txt`, where Sonari has
    it from then on, and the private half into a file of yours, outside the repository.

    Keep the private half: a Sonari that people have only takes updates signed with it. Lost, those
    can never be updated again; in other hands, someone else can sign for you. GitHub keeps it as a
    secret but never shows it again, so have a copy somewhere safe.

.EXAMPLE
    .\scripts\sonari-update-key.ps1 -PrivateKeyFile "$env:USERPROFILE\sonari-update-key.txt"
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PrivateKeyFile,
    [string]$PublicKeyFile = "",
    # Another key in place of the one there: the Sonaris with that one take no more updates.
    [switch]$Replace
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if (-not $PublicKeyFile) {
    $PublicKeyFile = Join-Path $repo "shell\platform-windows\src\sonari\update-key.txt"
}
$private = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PrivateKeyFile)
if ($private.StartsWith($repo + "\", [StringComparison]::OrdinalIgnoreCase)) {
    throw "The private half never goes into the repository. Choose a file outside $repo."
}
if (Test-Path $private) {
    throw "There is a file at $private already. It may be a key in use: nothing was changed."
}
$lines = @(if (Test-Path $PublicKeyFile) { Get-Content $PublicKeyFile })
$comments = @($lines | Where-Object { $_.StartsWith("#") })
if (@($lines | Where-Object { $_.Trim() -and -not $_.StartsWith("#") }).Count -and -not $Replace) {
    throw "Sonari has a key already. With -Replace, the Sonaris that people have take no more updates."
}

$how = New-Object System.Security.Cryptography.CngKeyCreationParameters
$how.ExportPolicy = [System.Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
# Without a name Windows keeps no copy of it. PowerShell would make `$null` an empty name, which is one.
$key = [System.Security.Cryptography.CngKey]::Create([System.Security.Cryptography.CngAlgorithm]::ECDsaP256, [NullString]::Value, $how)
try {
    # What it is and a length, 8 bytes, then x, y and d.
    $blob = $key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
} finally {
    $key.Dispose()
}
$hex = -join ($blob[8..103] | ForEach-Object { $_.ToString("x2") })
$plain = New-Object System.Text.UTF8Encoding $false
[System.IO.File]::WriteAllText($private, "$hex`n", $plain)
[System.IO.File]::WriteAllText($PublicKeyFile, (($comments + $hex.Substring(0, 128)) -join "`n") + "`n", $plain)

Write-Host "Public half:  $PublicKeyFile (commit it)"
Write-Host "Private half: $private (keep a copy somewhere safe, never in a repository)"
Write-Host ""
Write-Host "For GitHub to sign the releases:"
Write-Host "  Get-Content `"$private`" | gh secret set SONARI_UPDATE_KEY --repo euserdeon/sonari"
