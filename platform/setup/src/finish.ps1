$ErrorActionPreference='Stop'
$env:PSModulePath="$PSHOME\Modules"
$exe=$env:QINGBOX_SOURCE
$folder=[IO.Path]::GetDirectoryName($exe)
if ([IO.Path]::GetFileName($exe) -ne 'Uninstall.exe' -or [IO.Path]::GetFileName($folder) -ne 'QingBox') {exit 1}
# The wizard can exit while Windows PowerShell is starting. Wait-Process can
# throw while reading the name of a process that has just exited.
$wizardId=[int]$env:QINGBOX_PID
if ($wizardId -le 0 -or $wizardId -eq $PID) {exit 1}
try {
    $wizard=[Diagnostics.Process]::GetProcessById($wizardId)
} catch [ArgumentException] {
    $wizard=$null
}
if ($null -ne $wizard) {
    try { $wizard.WaitForExit() } finally { $wizard.Dispose() }
}
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) {exit 0}
if (((Get-Item -LiteralPath $folder).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    ((Get-Item -LiteralPath $exe).Attributes -band [IO.FileAttributes]::ReparsePoint)) {exit 1}
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $env:QINGBOX_HASH) {exit 1}
Remove-Item -LiteralPath $exe
if ([IO.Directory]::GetFileSystemEntries($folder).Length -eq 0) { [IO.Directory]::Delete($folder,$false) }
