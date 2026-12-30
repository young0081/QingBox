[CmdletBinding()]
param(
    [string]$Publisher="CN=QingBox",
    [string]$Thumbprint,
    [switch]$UseExistingBuild
)
$ErrorActionPreference="Stop"
$oldPath=$env:Path
$oldFlags=$env:CARGO_ENCODED_RUSTFLAGS
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    # Avoid embedding the build machine's user and repository paths in Rust diagnostics.
    $cargoHome=if($env:CARGO_HOME){[IO.Path]::GetFullPath($env:CARGO_HOME)}else{Join-Path $HOME ".cargo"}
    $flags=if($oldFlags){$oldFlags}else{($env:RUSTFLAGS -split '\s+' -ne '') -join [char]31}
    $env:CARGO_ENCODED_RUSTFLAGS=(@(
        $flags
        "--remap-path-prefix=$cargoHome=cargo"
        "--remap-path-prefix=$($PWD.Path)=qingbox"
    ) | Where-Object { $_ }) -join [char]31
    if (!(Get-Command cargo -ErrorAction SilentlyContinue)) {
        $rustup=if($env:RUSTUP_HOME){$env:RUSTUP_HOME}else{Join-Path $HOME ".rustup"}
        $found=Get-ChildItem -Path "$rustup\toolchains\*-x86_64-pc-windows-msvc\bin\cargo.exe" |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if (!$found) {throw "Install Rust 1.94+ x64 MSVC first."}
        $env:Path="$($found.DirectoryName);$env:Path"
    }
    if (!$UseExistingBuild) {
        foreach ($task in "check","interop","release") {
            & "$PSScriptRoot\dev.ps1" $task
            if ($LASTEXITCODE) {throw "Failed developer checks for $task"}
        }
    }
    $version=(Get-Item dist/QingBox.exe).VersionInfo.ProductVersion
    $metadata=cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($version -ne ($metadata.packages | Where-Object name -eq "qingbox").version -or
        $version -ne (Get-Item dist/qingbox-cli.exe).VersionInfo.ProductVersion) {throw "Build versions do not match"}
    python -X utf8 scripts/notices.py
    if ($LASTEXITCODE) {throw "Dependency notice generation failed"}
    if ($Thumbprint) {
        if ($Thumbprint -notmatch '^[a-fA-F0-9]{40}$') {throw 'Invalid signing certificate thumbprint'}
        $certificate=Get-Item -LiteralPath "Cert:\CurrentUser\My\$Thumbprint"
        if (!$certificate.HasPrivateKey -or $certificate.Subject -ne $Publisher) {throw "The signing certificate and publisher must match"}
        $sdk=(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
        $sign=Get-ChildItem -Path "$sdk\bin\*\x64\signtool.exe" | Sort-Object FullName -Descending | Select-Object -First 1
        foreach($file in 'dist\QingBox.exe','dist\qingbox-cli.exe','target\release\qingbox_shell.dll'){
            & $sign.FullName sign /fd SHA256 /sha1 $Thumbprint $file
            if ($LASTEXITCODE) {throw "Signing failed for $file"}
            & $sign.FullName verify /pa $file
            if ($LASTEXITCODE) {throw "Signature verification failed for $file"}
        }
    }
    # A later Cargo build for Setup may relink the cdylib. Freeze the final signed bytes.
    New-Item -ItemType Directory -Path target/shipping -Force | Out-Null
    Copy-Item -LiteralPath target/release/qingbox_shell.dll -Destination target/shipping/qingbox_shell.dll
    & "$PSScriptRoot\package.ps1" -ShellDll target/shipping/qingbox_shell.dll -Publisher $Publisher -Thumbprint $Thumbprint
    if ($LASTEXITCODE) {throw "MSIX packaging failed"}
    & "$PSScriptRoot\setup.ps1" -Publisher $Publisher -Thumbprint $Thumbprint
    if ($LASTEXITCODE) {throw "Standalone setup creation failed"}
    if($Thumbprint) {python -B -X utf8 scripts/deliver.py --signed}
    else {python -B -X utf8 scripts/deliver.py}
    if ($LASTEXITCODE) {throw "Delivery verification failed"}
    Get-Content -LiteralPath dist/SHA256SUMS.txt
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS=$oldFlags
    $env:Path=$oldPath
    Pop-Location
}
