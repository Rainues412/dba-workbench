[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$HostPath,[switch]$OnLogon)
$ErrorActionPreference='Stop'
$source=(Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$hostExe=(Resolve-Path -LiteralPath $HostPath).Path
if([IO.Path]::GetExtension($hostExe) -ne '.exe'){throw 'HostPath 必须是原生工作台 EXE。'}
$arguments=@('--source-root',('"'+$source+'"'))
if($OnLogon){$arguments+='--on-logon'}
Start-Process -FilePath $hostExe -ArgumentList $arguments -WorkingDirectory $source -WindowStyle Hidden
