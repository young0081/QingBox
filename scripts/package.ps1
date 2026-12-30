[CmdletBinding()]
param([string]$Publisher="CN=QingBox", [string]$Thumbprint, [string]$ShellDll="target/release/qingbox_shell.dll")
$ErrorActionPreference="Stop"
$root=Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $sdkRoot=(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
    $tool=Get-ChildItem -Path "$sdkRoot\bin\*\x64\makeappx.exe" | Sort-Object FullName -Descending | Select-Object -First 1
    if (!$tool) { throw 'Windows SDK MakeAppx required.' }
    $stage=Join-Path $root ("target\msix-" + [guid]::NewGuid().ToString('N'))
    $assets=New-Item -ItemType Directory -Path (Join-Path $stage Assets) -Force
    $version=(Get-Item dist/QingBox.exe).VersionInfo.ProductVersion
    $manifest=[xml](Get-Content -Raw -Encoding utf8 platform/shell/AppxManifest.xml)
    $manifest.Package.Identity.Publisher=$Publisher
    $manifest.Package.Identity.Version=(Get-Item dist/QingBox.exe).VersionInfo.FileVersion
    $supported=$manifest.SelectSingleNode("//*[local-name()='SupportedFileTypes']")
    $supported.RemoveAll()
    $extensions=[regex]::Match((Get-Content -Raw platform/shell/src/lib.rs),'(?s)const EXTENSIONS: .*?= &\[(.+?)\];').Groups[1].Value
    foreach($m in [regex]::Matches($extensions,'"(\w+)"')) {
        $type=$manifest.CreateElement('uap','FileType',$supported.NamespaceURI)
        $type.InnerText='.'+$m.Groups[1].Value
        $null=$supported.AppendChild($type)
    }
    if ($supported.ChildNodes.Count -lt 19) { throw "Missing file types." }
    $manifest.Save((Join-Path $stage 'AppxManifest.xml'))
    Copy-Item -LiteralPath dist/QingBox.exe,$ShellDll -Destination $stage
    if(Test-Path -LiteralPath dist/Notices) { Copy-Item -LiteralPath dist/Notices -Destination $stage -Recurse }
    Add-Type -AssemblyName System.Drawing
    $source=[System.Drawing.Image]::FromFile((Resolve-Path assets/qingbox.png).Path)
    try {
        foreach($item in @{StoreLogo=50;SmallLogo=44;Logo=150}.GetEnumerator()){
            $icon=[System.Drawing.Bitmap]::new($source,$item.Value,$item.Value)
            $icon.Save((Join-Path $assets.FullName "$($item.Key).png"),[System.Drawing.Imaging.ImageFormat]::Png)
            $icon.Dispose()
        }
    } finally { $source.Dispose() }
    $name="QingBox-$version-x64"
    $work=Join-Path $root "target\$name.msix"
    & $tool.FullName pack /o /d $stage /p $work
    if ($LASTEXITCODE -ne 0) { throw "MakeAppx failed" }
    if ($Thumbprint) {
        if ($Thumbprint -notmatch '^[a-fA-F0-9]{40}$') {throw 'Invalid signing certificate thumbprint'}
        $sign=Join-Path $tool.DirectoryName 'signtool.exe'
        & $sign sign /fd SHA256 /sha1 $Thumbprint $work
        if ($LASTEXITCODE -ne 0) { throw "Signing failed" }
        & $sign verify /pa $work
        if ($LASTEXITCODE -ne 0) {throw "Signature check failed"}
    } else {$name+='-unsigned'}
    Copy-Item -LiteralPath $work -Destination "dist\$name.msix"
    Get-FileHash -LiteralPath "dist\$name.msix"
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        $resolved=(Resolve-Path -LiteralPath $stage).Path
        if ((Split-Path -Parent $resolved) -eq (Resolve-Path -LiteralPath 'target').Path -and
            (Split-Path -Leaf $resolved) -match '^msix-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $resolved -Recurse -Force
        }
    }
    Pop-Location
}
