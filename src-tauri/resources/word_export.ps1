
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class WordWindow {
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
}
'@
$previous = @(Get-Process WINWORD -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
$word = $null
$document = $null
$probe = $null
$owned = $false
$links = $null
$noSave = 0
try {
    $word = New-Object -ComObject Word.Application
    $probe = $word.Documents.Add()
    [uint32]$wordProcess = 0
    [WordWindow]::GetWindowThreadProcessId([IntPtr]$probe.Windows.Item(1).Hwnd, [ref]$wordProcess) | Out-Null
    if ($wordProcess -eq 0 -or $previous -contains $wordProcess) {
        throw 'Could not create an independent Word instance.'
    }
    $owned = $true
    $probe.Close([ref]$noSave)
    [Runtime.InteropServices.Marshal]::FinalReleaseComObject($probe) | Out-Null
    $probe = $null
    $process = Get-Process -Id $wordProcess
    @{ pid = $wordProcess; started = $process.StartTime.ToUniversalTime().Ticks.ToString() } |
        ConvertTo-Json -Compress | Set-Content -LiteralPath $env:DBA_WORD_PID_FILE -Encoding UTF8
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $word.AutomationSecurity = 3
    $links = $word.Options.UpdateLinksAtOpen
    $word.Options.UpdateLinksAtOpen = $false
    $password = [Guid]::NewGuid().ToString('N')
    $missing = [Type]::Missing
    $document = $word.Documents.Open($env:DBA_WORD_SOURCE, $false, $true, $false,
        $password, $password, $false, $password, $password, $missing, $missing, $false)
    $document.ExportAsFixedFormat($env:DBA_WORD_OUTPUT, 17, $false, 0)
} finally {
    if ($null -ne $probe) {
        try { $probe.Close([ref]$noSave) } finally {
            [Runtime.InteropServices.Marshal]::FinalReleaseComObject($probe) | Out-Null
        }
    }
    if ($null -ne $document) {
        try { $document.Close([ref]$noSave) } finally {
            [Runtime.InteropServices.Marshal]::FinalReleaseComObject($document) | Out-Null
        }
    }
    if ($owned -and $null -ne $word) {
        try {
            if ($null -ne $links) { $word.Options.UpdateLinksAtOpen = $links }
        } finally { $word.Quit([ref]$noSave) }
    }
    if ($null -ne $word) {
        [Runtime.InteropServices.Marshal]::FinalReleaseComObject($word) | Out-Null
    }
}
