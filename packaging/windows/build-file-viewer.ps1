#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$SourceDirectory,
    [Parameter(Mandatory)][string]$Destination,
    [string]$ViewerDirectory
)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path -LiteralPath $SourceDirectory).Path
$expectedCommit = '3b82689a676e8a7e7d3ec4cc0c74de0676b0dac9'
if (!(Test-Path -LiteralPath "$source\server\src\main\resources\static") -or
    (& git -C $source rev-parse HEAD) -ne $expectedCommit) {
    throw "请执行 git submodule update --init --recursive，预览资源须使用 kkFileView v5.0.3 ($expectedCommit)。"
}
# Only reuse the portable converter. Never copy a previous server, JRE or cache.
$officeRoot = if ($ViewerDirectory) { (Resolve-Path -LiteralPath $ViewerDirectory).Path } else { "$source\server" }
$office = Join-Path $officeRoot 'LibreOfficePortable'
if (!(Test-Path -LiteralPath "$office\App\libreoffice\program\soffice.com")) { throw '缺少 LibreOffice Portable。' }
if (Test-Path -LiteralPath $Destination) { throw '请指定尚不存在的预览组件输出目录。' }
$assets = Join-Path $Destination 'static'
New-Item -ItemType Directory -Path $assets,"$assets\js","$assets\bootstrap\css" -Force | Out-Null
Copy-Item -LiteralPath $office -Destination $Destination -Recurse
$static = Join-Path $source 'server\src\main\resources\static'
foreach ($name in 'pdfjs','xlsx','excel','highlight','js\jquery-3.6.1.min.js','bootstrap\css\bootstrap.min.css') {
    Copy-Item -LiteralPath (Join-Path $static $name) -Destination (Join-Path $assets $name) -Recurse
}
Copy-Item -LiteralPath "$source\LICENSE" -Destination "$Destination\LICENSE-kkFileView.txt"
@"
预览静态资源来自 kkFileView v5.0.3 ($expectedCommit)，阅读页面已适配工作台本地服务。
https://github.com/kekingcn/kkFileView （Apache License 2.0，见 LICENSE-kkFileView.txt）
PDF.js 许可见 static/pdfjs/LICENSE。Luckysheet、LuckyExcel、jQuery、Bootstrap 和 highlight.js 保留随附版权及许可声明。
文档转换使用随附的 LibreOffice Portable，许可见 LibreOfficePortable/App/libreoffice/LICENSE.html 与 NOTICE。
"@ | Set-Content -LiteralPath "$Destination\THIRD-PARTY-NOTICES.txt" -Encoding utf8
