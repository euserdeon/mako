<#
.SYNOPSIS
    Checks what you changed, and only that.

.DESCRIPTION
    Finds the files that changed since it last passed in this worktree (the first time, since the last
    commit) and runs the tests of the crates they are in, and those of `platform-windows` when it uses
    one of them: it is where nearly all that Mako shows is drawn and tested. The other crates that use
    them only have to compile, which Clippy tells.

    A few tests take longer than all the others together. They are in `slow-tests.txt`, each with the
    folders it is about, and run only when something in one of those changed. The others always run:
    all of them together take seconds.

    Builds at low priority with half of the processor, and one at a time among all the worktrees: it
    waits for its turn. Everything cargo says is in `target/check.log`; here is only what matters.

    `-All` is what CI runs, for before a push. Do not run it after each change.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/check.ps1

.EXAMPLE
    .\scripts\check.ps1 -Since main

    What changed since `main`. Any commit or tree does.
#>
[CmdletBinding()]
param(
    # Compares with this commit or tree, and not with the last time it passed. From then on it is what
    # the next runs compare with, until one passes: say it once, if you did not start from a commit.
    [string]$Since = "",
    # Every crate and every test, as CI does.
    [switch]$All,
    # Tests alone, while you are still at it. Does not count as having passed.
    [switch]$NoLint,
    # Says what it would do, and does nothing.
    [switch]$Plan
)

$ErrorActionPreference = "Stop"
# What can change a program. The rest (documents, the site) has nothing to be checked.
$Watched = @("Cargo.toml", "Cargo.lock", ".cargo", "assets", "crates", "shell", "tools")
$Passed = "refs/worktree/mako-checked"

$root = (git rev-parse --show-toplevel)
if (-not $root) { throw "not in a git worktree" }
Set-Location $root
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
$clock = [Diagnostics.Stopwatch]::StartNew()
# By its whole path: not every shell has it at hand.
$cargo = Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
$cargo = if ($cargo) { $cargo.Source } else { Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
if (-not (Test-Path $cargo)) { throw "cargo is not installed" }

# The files as they are now, as a tree: in an index of its own, so that yours stays as it is.
function Get-WorkTree {
    $index = Join-Path ([IO.Path]::GetTempPath()) "mako-check-$PID.index"
    $before = $env:GIT_INDEX_FILE
    try {
        $own = git rev-parse --git-path index
        if (Test-Path $own) { Copy-Item $own $index }
        $env:GIT_INDEX_FILE = $index
        $there = @($Watched | Where-Object { Test-Path $_ })
        git -c core.safecrlf=false add -A -- $there
        if ($LASTEXITCODE) { throw "git could not read the files" }
        git write-tree
    } finally {
        $env:GIT_INDEX_FILE = $before
        Remove-Item $index, "$index.lock" -ErrorAction SilentlyContinue
    }
}

$now = Get-WorkTree
$base = $Since
if (-not $base) { $base = git rev-parse --quiet --verify $Passed }
if (-not $base) { $base = "HEAD" }
$changed = @(git -c core.quotepath=false diff --name-only --no-renames $base $now -- $Watched)
if ($LASTEXITCODE) { throw "git does not know '$base'" }

# The crates, and which of them each one uses.
$metadata = cmd /c "`"$cargo`" metadata --no-deps --format-version 1 --offline 2>nul" | Out-String | ConvertFrom-Json
if (-not $metadata.packages) { throw "cargo could not list the crates" }
$crates = @{}
foreach ($package in $metadata.packages) {
    $folder = (Split-Path $package.manifest_path -Parent).Replace("\", "/")
    $crates[$package.name] = @{
        Folder = $folder.Substring($root.Replace("\", "/").Length).TrimStart("/") + "/"
        Uses   = @($package.dependencies | ForEach-Object { $_.name })
    }
}

$test = New-Object Collections.Generic.HashSet[string]
$everywhere = $All.IsPresent
foreach ($file in $changed) {
    $own = $crates.Keys | Where-Object { $file.StartsWith($crates[$_].Folder) }
    if ($own) { [void]$test.Add($own) } else { $everywhere = $true }
}
if ($everywhere) { $crates.Keys | ForEach-Object { [void]$test.Add($_) } }
$check = New-Object Collections.Generic.HashSet[string] (,[string[]]@($test))
do {
    $before = $check.Count
    foreach ($name in $crates.Keys) {
        if ($crates[$name].Uses | Where-Object { $check.Contains($_) }) { [void]$check.Add($name) }
    }
} while ($check.Count -ne $before)
if ($check.Contains("platform-windows")) { [void]$test.Add("platform-windows") }

if ($check.Count -eq 0) {
    Write-Output "Nothing to check: no program changed."
    exit 0
}

# The slow tests that nothing changed for.
$skip = @()
if (-not $All) {
    $needed = $true
    foreach ($line in Get-Content (Join-Path $PSScriptRoot "slow-tests.txt")) {
        if ($line -match "^\s*(#|$)") { continue }
        if ($line -match "^\[(.+)\]") {
            $about = $Matches[1] -split "\s+"
            $needed = [bool]($changed | Where-Object { $file = $_; $about | Where-Object { $file.StartsWith($_) } })
        } elseif (-not $needed) {
            $skip += $line.Trim()
        }
    }
}

Write-Output "$($changed.Count) changed files. Tests: $(@($test | Sort-Object) -join ', '). Clippy: $($check.Count) of $($crates.Count) crates"
if ($skip) { Write-Output "$($skip.Count) slow tests left out: nothing they are about changed" }
if ($Plan) {
    $skip | ForEach-Object { Write-Output "  $_" }
    exit 0
}

if ($Since) { git update-ref $Passed (git rev-parse --verify "$Since^{tree}") }

# What it starts inherits this.
(Get-Process -Id $PID).PriorityClass = "BelowNormal"
if (-not $env:RUST_TEST_THREADS) { $env:RUST_TEST_THREADS = "8" }
$log = Join-Path $target "check.log"
New-Item -ItemType Directory -Force $target | Out-Null
Set-Content $log "" -Encoding utf8

# Runs cargo into the log. In cmd, as Windows PowerShell takes what a program says on stderr for errors.
function Invoke-Cargo([string]$arguments) {
    cmd /c "`"$cargo`" $arguments >> `"$log`" 2>&1"
    $LASTEXITCODE
}

$turn = New-Object Threading.Mutex($false, "Local\MakoCheck")
$mine = $false
$failed = $false
try {
    try { $mine = $turn.WaitOne(0) } catch [Threading.AbandonedMutexException] { $mine = $true }
    if (-not $mine) {
        Write-Output "Waiting for another worktree's check to end"
        try { $mine = $turn.WaitOne([TimeSpan]::FromMinutes(20)) } catch [Threading.AbandonedMutexException] { $mine = $true }
    }
    $waited = 0
    while ((Get-Process rustc -ErrorAction SilentlyContinue) -and $waited -lt 300) {
        if ($waited -eq 0) { Write-Output "Waiting for another build to end" }
        Start-Sleep 3
        $waited += 3
    }
    $clock.Restart()

    $these = { param($set) (@($set | Sort-Object) | ForEach-Object { "-p $_" }) -join " " }
    $without = (@("genie_smoke") + $skip | ForEach-Object { "--skip $_" }) -join " "
    $code = Invoke-Cargo "test $(& $these $test) -j 8 --no-fail-fast -- $without"
    $said = Get-Content $log
    $passes = 0
    foreach ($line in $said) { if ($line -match "^test result: \w+\. (\d+) passed") { $passes += [int]$Matches[1] } }
    if ($code) {
        $failed = $true
        Write-Output "TESTS FAILED ($passes passed)"
        $said | Where-Object { $_ -match "^error|^test .*FAILED$|panicked at" } | Select-Object -First 40
    } else {
        Write-Output "$passes tests passed, $([int]$clock.Elapsed.TotalSeconds) s"
    }

    if (-not $NoLint) {
        $clock.Restart()
        $from = $said.Count
        $strict = if ($All) { " -- -D warnings" } else { "" }
        $code = Invoke-Cargo "clippy $(& $these $check) --all-targets -j 8 --message-format short$strict"
        $lines = @(Get-Content $log | Select-Object -Skip $from)
        # A warning somewhere else was there before you.
        $yours = @($lines | Where-Object {
                $line = $_.Replace("\", "/")
                $line -match ": warning: " -and ($All -or ($changed | Where-Object { $line.StartsWith($_ + ":") }))
            } | Sort-Object -Unique)
        if ($code) {
            $failed = $true
            Write-Output "CLIPPY FAILED"
            $lines | Where-Object { $_ -match "error" } | Select-Object -First 40
        } else {
            Write-Output "Clippy: $($yours.Count) warnings in the files you changed, $([int]$clock.Elapsed.TotalSeconds) s"
        }
        $yours
    }
} finally {
    if ($mine) { $turn.ReleaseMutex() }
    $turn.Dispose()
}

if ($failed) {
    Write-Output "Everything it said: $log"
    exit 1
}
# From here on, only what changes after this is checked.
if (-not $NoLint) { git update-ref $Passed $now }
