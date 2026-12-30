[CmdletBinding()]
param([string]$Publisher="CN=QingBox",[string]$Thumbprint)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $sdk=(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
    $tool=Get-ChildItem -Path "$sdk\bin\*\x64\makeappx.exe" | Sort-Object FullName -Descending | Select-Object -First 1
    if (!$tool) { throw 'Windows SDK MakeAppx required.' }
    $version=(Get-Item -LiteralPath target/release/qingbox.exe).VersionInfo.ProductVersion
    $stage=Join-Path $root ('target\identity-'+[guid]::NewGuid().ToString('N'))
    $assets=New-Item -ItemType Directory -Path (Join-Path $stage Assets)
    $doc=[xml](Get-Content -Raw -Encoding utf8 platform/shell/AppxManifest.xml)
    $ns='http://schemas.microsoft.com/appx/manifest/uap/windows10/10'
    $doc.Package.SetAttribute('xmlns:uap10',$ns)
    $doc.Package.IgnorableNamespaces+=' uap10'
    $doc.Package.Identity.Name='QingBox.Explorer'
    if (!$Thumbprint) { $Publisher+=', OID.2.25.311729368913984317654407730594956997722=1' }
    $doc.Package.Identity.Publisher=$Publisher
    $doc.Package.Identity.Version="$version.0"
    $external=$doc.CreateElement('uap10','AllowExternalContent',$ns)
    $external.InnerText='true'
    $null=$doc.Package.Properties.AppendChild($external)
    $app=$doc.Package.Applications.Application
    $app.RemoveAttribute('EntryPoint')
    $null=$app.SetAttribute('TrustLevel',$ns,'mediumIL')
    $null=$app.SetAttribute('RuntimeBehavior',$ns,'win32App')
    $app.VisualElements.SetAttribute('AppListEntry','none')
    $cap=$doc.CreateElement('rescap','Capability','http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities')
    $cap.SetAttribute('Name','unvirtualizedResources')
    $null=$doc.Package.Capabilities.AppendChild($cap)
    $assoc=$doc.SelectSingleNode("//*[@Category='windows.fileTypeAssociation']")
    $null=$assoc.ParentNode.RemoveChild($assoc)
    $doc.Save((Join-Path $stage 'AppxManifest.xml'))
    Add-Type -AssemblyName System.Drawing
    $source=[System.Drawing.Image]::FromFile((Resolve-Path assets/qingbox.png).Path)
    try {
        foreach($item in @{StoreLogo=50;SmallLogo=44;Logo=150}.GetEnumerator()){
            $icon=[System.Drawing.Bitmap]::new($source,$item.Value,$item.Value)
            $icon.Save((Join-Path $assets.FullName "$($item.Key).png"),[System.Drawing.Imaging.ImageFormat]::Png)
            $icon.Dispose()
        }
    } finally { $source.Dispose() }
    $work=Join-Path $root 'target\QingBox.Explorer.msix'
    & $tool.FullName pack /o /nv /d $stage /p $work
    if ($LASTEXITCODE -ne 0) {throw 'Explorer identity package failed'}
    if ($Thumbprint) {
        $sign=Join-Path $tool.DirectoryName 'signtool.exe'
        & $sign sign /fd SHA256 /sha1 $Thumbprint $work
        if ($LASTEXITCODE) {throw 'Explorer signing failed'}
        & $sign verify /pa $work
        if ($LASTEXITCODE) {throw 'Explorer verification failed'}
    }
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        $resolved=(Resolve-Path -LiteralPath $stage).Path
        if ((Split-Path -Parent $resolved) -eq (Resolve-Path -LiteralPath 'target').Path -and
            (Split-Path -Leaf $resolved) -match '^identity-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $resolved -Recurse -Force
        }
    }
    Pop-Location
}
