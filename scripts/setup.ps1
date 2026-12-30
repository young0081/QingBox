[CmdletBinding()]
param([string]$Publisher="CN=QingBox",[string]$Thumbprint)
$ErrorActionPreference="Stop"
$root=Split-Path -Parent $PSScriptRoot
Push-Location $root
$previous=$env:QINGBOX_PAYLOAD
try {
    $env:QINGBOX_PAYLOAD=$null
    & "$PSScriptRoot\menu-package.ps1" -Publisher $Publisher -Thumbprint $Thumbprint
    if ($LASTEXITCODE){throw 'Failed to create Explorer identity'}
    foreach($name in 'Uninstall','Setup') {
        if($name -eq 'Setup'){
            python -B -X utf8 scripts/setup-payload.py
            if ($LASTEXITCODE) {throw 'Invalid setup payload'}
            $env:QINGBOX_PAYLOAD=(Resolve-Path -LiteralPath target/setup-payload.zip).Path
        }
        $bin='qingbox-'+$name.ToLowerInvariant()
        cargo build --release --locked -p qingbox-setup --bin $bin
        if ($LASTEXITCODE){throw "Failed to compile $bin"}
        $file="dist\QingBox-$name.exe"
        Copy-Item -LiteralPath "target\release\$bin.exe" -Destination $file
        if($Thumbprint) {
            if ($Thumbprint -notmatch '^[a-fA-F0-9]{40}$') {throw 'Invalid signing certificate'}
            $sdk=(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
            $sign=Get-ChildItem -Path "$sdk\bin\*\x64\signtool.exe" | Sort-Object FullName -Descending | Select-Object -First 1
            & $sign.FullName sign /fd SHA256 /sha1 $Thumbprint $file
            if ($LASTEXITCODE) {throw "Failed to sign $file"}
            & $sign.FullName verify /pa $file
            if ($LASTEXITCODE) {throw "Failed to verify $file"}
        }
        if ((Get-Item $file).VersionInfo.ProductVersion -ne (Get-Item dist/QingBox.exe).VersionInfo.ProductVersion) {throw 'Setup version mismatch'}
        Get-Item -LiteralPath $file | Select-Object Name,Length
    }
} finally {
    $env:QINGBOX_PAYLOAD=$previous
    Pop-Location
}
