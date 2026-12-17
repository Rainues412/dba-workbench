#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$', Options='None')][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^[\w.-]+/[\w.-]+$')][string]$Repository,
    [Parameter(Mandatory)][string]$OutputPath,
    [string]$Changelog = (Join-Path $PSScriptRoot '../../CHANGELOG.md'),
    [ValidatePattern('^[a-fA-F0-9]{64}$')][string]$Sha256,
    [switch]$NoAssets
)
$ErrorActionPreference='Stop'
$number=$Version.TrimStart('v')
$text=Get-Content -LiteralPath $Changelog -Raw -Encoding utf8
$entries=[regex]::Matches($text,'(?m)^## (\d+\.\d+\.\d+) - (\d{4}-\d{2}-\d{2})[ \t]*\r?$')
$indices=@(for ($i=0; $i -lt $entries.Count; $i++) {
    if ($entries[$i].Groups[1].Value -eq $number) { $i }
})
if ($indices.Count -ne 1) { throw "Expected one CHANGELOG.md entry for $number" }
$i=$indices[0]
$start=$entries[$i].Index
$end=if ($i+1 -lt $entries.Count) {$entries[$i+1].Index} else {$text.Length}
$body=$text.Substring($start+$entries[$i].Length,$end-$start-$entries[$i].Length).Trim()
if (!$body) { throw "Empty CHANGELOG.md entry for $number" }
$repo="https://github.com/$Repository"
$notes=@(
    $entries[$i].Value.Trim()
    ''
    $body
    if (!$NoAssets) {
        $file="DBA-Workbench-Setup-$number-x64.exe"
        $base="$repo/releases/download/v$number/$file"
        ''
        '---'
        ''
        '### 下载与安装'
        ''
        '| 平台 | 安装程序 | 校验文件 |'
        '| --- | --- | --- |'
        "| Windows 10/11 x64 | [下载安装程序]($base) | [SHA-256]($base.sha256) |"
        ''
        '下载 EXE 后双击安装，可选择安装目录和桌面快捷方式。请先退出正在运行的工作台，再覆盖安装。'
        ''
        '校验安装包：'
        ''
        '```powershell'
        "Get-FileHash '.\$file' -Algorithm SHA256"
        '```'
        ''
        '将结果与同名 `.sha256` 文件中的值核对一致后再安装。'
    }
    if ($Sha256) {
        ''
        '本次发布安装包 SHA-256：'
        ''
        '```text'
        $Sha256.ToUpperInvariant()
        '```'
    }
    ''
    "[完整更新日志]($repo/blob/main/CHANGELOG.md) · [所有版本]($repo/releases)"
    ''
)
$path=[IO.Path]::GetFullPath($OutputPath,$PWD.Path)
[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path)) | Out-Null
[IO.File]::WriteAllText($path,($notes -join [char]10))
