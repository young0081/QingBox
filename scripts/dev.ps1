[CmdletBinding()]
param(
  [ValidateSet("run","check","test","interop","release","bench","bench-7z")]
  [string] $Task = "run",
  [string] $SevenZip = (Join-Path $env:ProgramFiles "7-Zip\7z.exe")
)
$ErrorActionPreference = "Stop"
$previousPath = $env:Path
$previousSevenZip = $env:QINGBOX_7Z
$previousFixtures = $env:QINGBOX_RAR_FIXTURES
function Invoke-QingBoxCargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE" }
}
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (!(Get-Command cargo -ErrorAction SilentlyContinue)) {
        $rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else {Join-Path $HOME ".rustup"}
        $found = Get-ChildItem -Path "$rustup\toolchains\*-x86_64-pc-windows-msvc\bin\cargo.exe" -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if (!$found) {throw "Install Rust 1.94+ x64 MSVC with rustfmt and clippy."}
        $env:Path = "$($found.DirectoryName);$env:Path"
    }
    if ($Task -in "interop","bench","bench-7z") {
        if (!(Test-Path -LiteralPath $SevenZip -PathType Leaf)) { throw "Provide -SevenZip with a local path to 7z.exe" }
        $env:QINGBOX_7Z = (Resolve-Path -LiteralPath $SevenZip).Path
    }
    switch ($Task) {
        "run" { Invoke-QingBoxCargo run --locked }
        "check" {
            Invoke-QingBoxCargo fmt --all '--' --check
            Invoke-QingBoxCargo clippy --workspace --all-targets --locked '--' -D warnings
            Invoke-QingBoxCargo test --workspace --locked
        }
        "test" { Invoke-QingBoxCargo test --locked }
        "interop" {
            $graph = (Invoke-QingBoxCargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc) | ConvertFrom-Json
            $manifest = ($graph.packages | Where-Object name -eq "rars").manifest_path
            $env:QINGBOX_RAR_FIXTURES = Join-Path (Split-Path -Parent $manifest) "tests\fixtures"
            Invoke-QingBoxCargo test --locked --test packages '--' --ignored --nocapture
            Invoke-QingBoxCargo test --locked --test interop '--' --ignored --nocapture
        }
        "bench" { Invoke-QingBoxCargo run --locked --release --example benchmark }
        "bench-7z" { Invoke-QingBoxCargo run --locked --release --example benchmark '--' '--7z' }
        "release" {
            Invoke-QingBoxCargo build --release --locked --bins
            Invoke-QingBoxCargo build --release --locked -p qingbox-shell
            $target = (Invoke-QingBoxCargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
            New-Item -ItemType Directory -Path "dist" -Force | Out-Null
            Copy-Item -LiteralPath (Join-Path $target "release\qingbox.exe") -Destination "dist\QingBox.exe"
            Copy-Item -LiteralPath (Join-Path $target "release\qingbox-cli.exe") -Destination "dist\qingbox-cli.exe"
            Get-Item -LiteralPath "dist\QingBox.exe","dist\qingbox-cli.exe" | Select-Object FullName,Length
            Write-Output "SHA256 $((Get-FileHash -Algorithm SHA256 -LiteralPath 'dist\QingBox.exe').Hash)"
        }
    }
} finally {
    $env:Path = $previousPath
    $env:QINGBOX_7Z = $previousSevenZip
    $env:QINGBOX_RAR_FIXTURES = $previousFixtures
    Pop-Location
}
