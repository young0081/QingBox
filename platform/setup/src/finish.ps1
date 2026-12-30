$ErrorActionPreference='Stop'
$env:PSModulePath="$PSHOME\Modules"
$exe=$env:QINGBOX_SOURCE
$folder=[IO.Path]::GetDirectoryName($exe)
if ([IO.Path]::GetFileName($exe) -ne 'Uninstall.exe' -or [IO.Path]::GetFileName($folder) -ne 'QingBox') {exit 1}
Wait-Process -Id ([int]$env:QINGBOX_PID) -ErrorAction SilentlyContinue
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) {exit 0}
if (((Get-Item -LiteralPath $folder).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    ((Get-Item -LiteralPath $exe).Attributes -band [IO.FileAttributes]::ReparsePoint)) {exit 1}
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $env:QINGBOX_HASH) {exit 1}
Remove-Item -LiteralPath $exe
if ([IO.Directory]::GetFileSystemEntries($folder).Length -eq 0) { [IO.Directory]::Delete($folder,$false) }
