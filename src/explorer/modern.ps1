$ErrorActionPreference='Stop'
# Do not inherit PowerShell 7 or user module paths in the inbox Windows host.
$env:PSModulePath="$PSHOME\Modules"
$ProgressPreference='SilentlyContinue'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$dir=$env:QINGBOX_MENU_DIR
$op=$env:QINGBOX_MENU_OP
$identity='QingBox.Explorer'
$msix=Join-Path $dir 'QingBox.Explorer.msix'
function Find-QingBoxMenu {
    $found=@(Get-AppxPackage -Name $identity)
    if ($found.Count -eq 0) { return $null }
    if ($found.Count -ne 1) { throw '检测到多个轻匣菜单包，请先在原安装位置移除。' }
    $item=$found[0]
    $manager=[Windows.Management.Deployment.PackageManager,Windows.Management.Deployment,ContentType=WindowsRuntime]::new()
    $app=$manager.FindPackageForUser('',$item.PackageFullName)
    if (!$app.EffectiveExternalPath -or $app.EffectiveExternalPath.TrimEnd('\') -ne $dir.TrimEnd('\')) {
        if ($op -eq 'Remove') { return $null }
        throw '一级菜单已经绑定到另一份轻匣，请从原安装位置管理。'
    }
    $manifest=Get-AppxPackageManifest -Package $item.PackageFullName
    if (!$manifest.SelectSingleNode("//*[local-name()='Class' and @Id='6671e3a8-0ad9-48bc-a320-95411b4ab023' and @Path='qingbox_shell.dll']")) {
        throw '发现同名的其他菜单包，已保留原设置。'
    }
    # Keep recognizing legacy packages for upgrades and removal, but require
    # a single icon-bearing parent on both selection types for the new layout.
    $group='6671e3a8-0ad9-48bc-a320-95411b4ab025'
    $script:hasGroup = $null -ne $manifest.SelectSingleNode("//*[local-name()='Class' and @Id='$group' and @Path='qingbox_shell.dll']")
    $script:hasGroup = $script:hasGroup -and $null -ne $manifest.SelectSingleNode("//*[local-name()='Class' and @Id='6671e3a8-0ad9-48bc-a320-95411b4ab026' and @Path='qingbox_shell.dll']")
    foreach ($type in @('*','Directory')) {
        $verbs=$manifest.SelectNodes("//*[local-name()='ItemType' and @Type='$type']/*[local-name()='Verb']")
        $script:hasGroup=$script:hasGroup -and $verbs.Count -eq 1 -and $verbs[0].Clsid -eq $group
    }
    return $item
}
try {
    if ([Environment]::OSVersion.Version.Build -lt 22000) {
        if ($op -eq 'Remove') { 'disabled'; exit 0 }
        throw '此菜单需要 Windows 11，可使用经典菜单。'
    }
    $item=Find-QingBoxMenu
    $outdated=$false
    $renumber=$false
    if ($op -ne 'Remove') {
        $info=(Get-Item -LiteralPath (Join-Path $dir 'QingBox.exe')).VersionInfo
        $appVersion=$info.ProductVersion
        $target=[version]$info.FileVersion
    }
    if ($item -and $op -ne 'Remove') {
        # Only migrate the three original package versions bound to this installation.
        $renumber=$target.Major -eq 1 -and $target.Minor -eq 0 -and $target.Build -ge 2 -and
            $item.Version.ToString() -in @('1.1.0.0','1.1.1.0','1.1.2.0')
        $outdated=$renumber -or !$script:hasGroup -or [version]$item.Version -lt $target
    }
    if ($op -eq 'Remove' -and $item) {
        Remove-AppxPackage -Package $item.PackageFullName
        if (Find-QingBoxMenu) { throw 'Windows 仍在使用菜单包，请稍后重试。' }
        $item=$null
    }
    if ($op -eq 'Enable' -and (!$item -or $outdated)) {
        if (!(Test-Path -LiteralPath $msix -PathType Leaf) -or !(Test-Path -LiteralPath (Join-Path $dir 'qingbox_shell.dll') -PathType Leaf)) {
            throw '缺少一级菜单组件，请运行轻匣安装程序。'
        }
        $unsigned=(Get-AuthenticodeSignature -LiteralPath $msix).Status -eq 'NotSigned'
        $deploy=@{}
        $extra=''
        if ($renumber) {
            # Only allow a lower version for the exact package shipped by this installer.
            $record=Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\QingBox'
            if ($record.'QingBox.Owner' -ne 'QingBox.Setup.v1' -or $record.InstallLocation -ne $dir -or
                $record.DisplayVersion -ne $appVersion -or
                $record.'Hash.QingBox.Explorer.msix' -ne (Get-FileHash -LiteralPath $msix -Algorithm SHA256).Hash) {
                throw '菜单包与当前安装记录不符，未更改已注册的版本。'
            }
            $deploy.ForceUpdateFromAnyVersion=$true
            $extra=' -ForceUpdateFromAnyVersion'
        }
        try {
            Add-AppxPackage -Path $msix -ExternalLocation $dir -AllowUnsigned:$unsigned @deploy
        } catch {
            if (!$unsigned -or $_.Exception.Message -notmatch '0x80073D2B|0x80070005|0x800702e4') { throw }
            # The only elevated operation is the exact identity package deployment.
            # Keep all user paths in single-quoted literals. No executable from the app folder runs elevated.
            $safePath=$msix.Replace("'","''")
            $safeDir=$dir.Replace("'","''")
            $digest=(Get-FileHash -LiteralPath $msix -Algorithm SHA256).Hash
            $command="if ((Get-FileHash -LiteralPath '$safePath' -Algorithm SHA256).Hash -ne '$digest') {exit 3}; Add-AppxPackage -Path '$safePath' -ExternalLocation '$safeDir' -AllowUnsigned$extra -ErrorAction Stop"
            $proc=Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -WindowStyle Hidden -Verb RunAs -Wait -PassThru -ArgumentList ('-NoProfile -NonInteractive -Command "'+$command+'"')
            if ($proc.ExitCode -ne 0) { throw 'Windows 拒绝了未签名的一级菜单包。经典菜单可通过 Shift+F10 使用。' }
        }
        $item=Find-QingBoxMenu
        if (!$item -or !$script:hasGroup) {throw '未能确认新版一级菜单注册，请检查系统授权。'}
        $outdated=[version]$item.Version -ne $target
    }
    if (!$item) { 'disabled' }
    elseif ($outdated) { 'outdated' }
    elseif ($item.Status -eq 'Ok' -and (Test-Path -LiteralPath (Join-Path $dir 'qingbox_shell.dll') -PathType Leaf)) { 'enabled' }
    else {throw '菜单包状态异常，请移除后重新安装。'}
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
