#requires -Version 7.4
using namespace System.IO
using namespace System.IO.Compression

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Jar,
    [Parameter(Mandatory)][string]$Javac,
    [Parameter(Mandatory)][string]$WorkDir
)
$ErrorActionPreference = 'Stop'
$jarPath = (Resolve-Path -LiteralPath $Jar).Path
$root = [Path]::GetDirectoryName($jarPath)
$work = [Directory]::CreateDirectory($WorkDir)
$scratch = $work.CreateSubdirectory("office-$([guid]::NewGuid())").FullName
$manager = 'BOOT-INF/classes/cn/keking/service/OfficePluginManager.class'
$indices = 'BOOT-INF/classpath.idx','BOOT-INF/layers.idx'
$removed = [Collections.Generic.List[string]]::new()
$retained = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
$pending = "$jarPath.$([guid]::NewGuid()).tmp"

function Get-EntryFingerprint([ZipArchiveEntry]$Entry) {
    # Nested Spring Boot jars must retain their original storage method.
    # .NET normalizes empty entries, including BOOT.SF, to the stored format.
    if (!$Entry.Length) { return "empty" }
    return "$($Entry.Crc32):$($Entry.Length):$($Entry.CompressedLength):$($Entry.CompressionMethod)"
}
function Set-EntryBytes([ZipArchiveEntry]$Entry, [byte[]]$Bytes) {
    $stream = $Entry.Open()
    try {
        $stream.SetLength(0)
        $stream.Write($Bytes, 0, $Bytes.Length)
    } finally { $stream.Dispose() }
}

try {
    [File]::Copy($jarPath, $pending)
    $archive = [ZipFile]::Open($pending, [ZipArchiveMode]::Update)
    try {
        if (!$archive.GetEntry($manager)) { throw 'Missing OfficePluginManager.class' }
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName
            if ($name -match '^META-INF/.*\.(SF|RSA|DSA|EC)$' -and $entry.Length) {
                throw 'Cannot modify a signed executable JAR'
            }
            if ($name -cmatch '^BOOT-INF/lib/(opencv|openblas|ffmpeg)-[0-9][\w.-]*-linux-x86_64\.jar$') {
                if (!$archive.GetEntry($name.Replace('-linux-x86_64.jar','-windows-x86_64.jar'))) {
                    throw "Missing Windows library for $name"
                }
                $removed.Add($name)
                continue
            }
            if ($name -cmatch '^BOOT-INF/lib/(jodconverter-core|jodconverter-local|jakarta.annotation-api|spring-boot|spring-core|spring-beans|spring-context)-[^/\\]+\.jar$') {
                [ZipFileExtensions]::ExtractToFile($entry, (Join-Path $scratch $entry.Name))
            }
            if ($name -ne $manager -and $name -notin $indices) {
                $retained.Add($name, (Get-EntryFingerprint $entry))
            }
        }
        $classes = Join-Path $scratch 'classes'
        & $Javac --release 17 -encoding UTF-8 -cp (Join-Path $scratch '*') -d $classes (Join-Path $PSScriptRoot 'OfficePluginManager.java')
        if ($LASTEXITCODE) { throw 'OfficePluginManager compilation failed' }
        $replacement = [File]::ReadAllBytes((Join-Path $classes 'cn/keking/service/OfficePluginManager.class'))
        Set-EntryBytes $archive.GetEntry($manager) $replacement
        foreach ($name in $removed) { $archive.GetEntry($name).Delete() }
        foreach ($index in $indices) {
            $entry = $archive.GetEntry($index)
            if (!$entry -or !$removed.Count) { continue }
            $reader = [StreamReader]::new($entry.Open())
            try { $text = $reader.ReadToEnd() } finally { $reader.Dispose() }
            foreach ($name in $removed) {
                $text = $text -creplace ('(?m)^.*'+[regex]::Escape($name)+'.*(\n|$)'), ''
            }
            Set-EntryBytes $entry ([Text.Encoding]::UTF8.GetBytes($text))
        }
        $count = $archive.Entries.Count
    } finally { $archive.Dispose() }

    $check = [ZipFile]::OpenRead($pending)
    try {
        if ($check.Entries.Count -ne $count) { throw 'Unexpected change in archive inventory' }
        foreach ($name in $retained.Keys) {
            $entry = $check.GetEntry($name)
            if (!$entry -or (Get-EntryFingerprint $entry) -ne $retained[$name]) {
                throw "Retained library or asset changed: $name"
            }
        }
        if ($check.GetEntry($manager).Length -ne $replacement.Length) { throw 'Invalid Office patch' }
    } finally { $check.Dispose() }
    [File]::Move($pending, $jarPath, $true)
    [File]::WriteAllText((Join-Path $root '.dba-isolated-office-v1'), "Isolated Office manager; no process-name termination.")
    $notice = Join-Path $root 'THIRD-PARTY-NOTICES.txt'
    if ([File]::Exists($notice) -and ![File]::ReadAllText($notice).Contains('DBA Workbench Windows adaptation:')) {
        Add-Content -LiteralPath $notice -Encoding utf8 -Value "`nDBA Workbench Windows adaptation: Linux JavaCPP classifiers omitted; OfficePluginManager replaced to honor the configured Office home and manage isolated instances without process-name termination. Source: packaging/windows/OfficePluginManager.java (Apache-2.0)."
    }
    Write-Output "Removed $($removed.Count) Linux libraries. Verified $($retained.Count) unchanged entries."
} finally {
    if ([File]::Exists($pending)) { [File]::Delete($pending) }
    if ((Resolve-Path -LiteralPath $scratch).Path -eq $scratch -and [Path]::GetDirectoryName($scratch) -eq $work.FullName) {
        Remove-Item -LiteralPath $scratch -Recurse -Force
    }
}
