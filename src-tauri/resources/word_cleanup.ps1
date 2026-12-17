
$ErrorActionPreference = 'SilentlyContinue'
$owner = Get-Content -LiteralPath $env:DBA_WORD_PID_FILE -Raw | ConvertFrom-Json
if ($null -ne $owner) {
    $process = Get-Process -Id ([int]$owner.pid)
    if ($process.ProcessName -eq 'WINWORD' -and
        $process.StartTime.ToUniversalTime().Ticks.ToString() -eq $owner.started) {
        Stop-Process -Id $process.Id
    }
}
