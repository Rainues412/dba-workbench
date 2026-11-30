[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [Parameter(Mandatory=$true)][ValidatePattern('^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$')][string]$Version,
    [switch]$SkipTests,
    [switch]$SkipBrowserComponent,
    [string]$ViewerDirectory
)
$ErrorActionPreference='Stop'
$repoRoot=(Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
if (-not $OutputDirectory) {$OutputDirectory=Join-Path (Split-Path $repoRoot -Parent) 'DBA工作台-发布'}
$outputRoot=[IO.Path]::GetFullPath($OutputDirectory)
if ($outputRoot.StartsWith($repoRoot+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw '构建输出目录必须位于源码仓库之外。'}
$buildRoot=Join-Path $outputRoot '.build'
$distDir=Join-Path $buildRoot 'native-dist'
$toolsRoot=Join-Path $buildRoot 'tools'
$releaseRoot=Join-Path $outputRoot 'installer'
$iscc=Join-Path $toolsRoot 'Inno Setup 7\ISCC.exe'
$env:TEMP=Join-Path $buildRoot 'temp'
$env:TMP=$env:TEMP
New-Item -ItemType Directory -Path $buildRoot,$toolsRoot,$releaseRoot,$env:TEMP -Force | Out-Null
$python=Join-Path $repoRoot '.runtime\.venv\Scripts\python.exe'
if (-not(Test-Path -LiteralPath $python)){$python=(Get-Command python.exe -ErrorAction Stop).Source}
$env:VITE_APP_VERSION=$Version
$env:TAURI_CONFIG=(@{version=$Version}|ConvertTo-Json -Compress)
if (-not $env:CARGO_TARGET_DIR){$env:CARGO_TARGET_DIR=Join-Path $buildRoot 'tauri-target'}
Push-Location (Join-Path $repoRoot 'frontend')
try{
    if (-not $SkipTests){& npm test -- --run;if($LASTEXITCODE -ne 0){throw '前端测试失败。'}}
    & npm run build
    if($LASTEXITCODE -ne 0){throw '前端构建失败。'}
}finally{Pop-Location}
Push-Location $repoRoot
try{
    if (-not $SkipTests){
        & $python -m pytest -q --basetemp (Join-Path $env:TEMP 'pytest') -o "cache_dir=$(Join-Path $env:TEMP 'pytest-cache')"
        if($LASTEXITCODE -ne 0){throw '后端测试失败。'}
        & cargo test --locked --manifest-path src-tauri/Cargo.toml
        if($LASTEXITCODE -ne 0){throw 'Rust 测试失败。'}
    }
    & cargo build --release --locked --manifest-path src-tauri/Cargo.toml
    if($LASTEXITCODE -ne 0){throw '原生桌面编译失败。'}
}finally{Pop-Location}
if(Test-Path -LiteralPath $distDir){
    $resolved=(Resolve-Path -LiteralPath $distDir).Path
    if(-not $resolved.StartsWith($buildRoot+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw '发行暂存目录超出构建范围。'}
    Remove-Item -LiteralPath $resolved -Recurse
}
New-Item -ItemType Directory -Path $distDir -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'release\dba-workbench-tauri.exe') -Destination (Join-Path $distDir 'DBA工作台.exe')
$viewerDestination=Join-Path $distDir 'file-viewer'
if($ViewerDirectory){
    $viewerSource=(Resolve-Path -LiteralPath $ViewerDirectory).Path
    if(-not(Test-Path -LiteralPath (Join-Path $viewerSource 'kkFileView.jar')) -or -not(Test-Path -LiteralPath (Join-Path $viewerSource 'THIRD-PARTY-NOTICES.txt'))){throw '指定的预览引擎目录不完整。'}
    Copy-Item -LiteralPath $viewerSource -Destination $viewerDestination -Recurse
}else{
    & (Join-Path $PSScriptRoot 'build-file-viewer.ps1') -SourceDirectory (Join-Path $repoRoot 'vendor\kkFileView') -Destination $viewerDestination -CacheDirectory $toolsRoot
}
# Main distribution contains no Python runtime, optional HTTP service code or database.
$javac=Get-ChildItem -LiteralPath (Join-Path $toolsRoot 'file-viewer-toolchains') -Filter javac.exe -File -Recurse | Select-Object -First 1
if(-not $javac){throw '缺少预览引擎隔离补丁所需的 JDK，请先构建文件预览引擎。'}
& $python (Join-Path $PSScriptRoot 'trim-viewer-platforms.py') (Join-Path $viewerDestination 'kkFileView.jar') --javac $javac.FullName --work-dir (Join-Path $buildRoot 'viewer-patch')
if($LASTEXITCODE -ne 0){throw 'Windows 预览组件平台依赖精简失败。'}
$unexpected=Get-ChildItem -LiteralPath $distDir -File | Where-Object {$_.Name -ne 'DBA工作台.exe'}
if($unexpected){throw '主安装包中出现未预期的运行文件。'}
$bootstrap=Join-Path $toolsRoot 'MicrosoftEdgeWebview2Setup.exe'
if(-not(Test-Path -LiteralPath $bootstrap)){
    & $python -c 'import sys,urllib.request; urllib.request.urlretrieve(sys.argv[1],sys.argv[2])' 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' $bootstrap
    if($LASTEXITCODE -ne 0){throw 'WebView2 引导程序下载失败。'}
}
$signature=Get-AuthenticodeSignature -LiteralPath $bootstrap
if($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation'){throw 'WebView2 引导程序签名无效。'}
if(-not $SkipBrowserComponent){& (Join-Path $PSScriptRoot 'build-browser-component.ps1') -OutputDirectory $outputRoot -Version $Version -Python $python}
if (-not (Test-Path $iscc)) {
    $innoInstaller=Join-Path $toolsRoot 'innosetup-7.1.0-x64.exe'
    $innoUrl='https://github.com/jrsoftware/issrc/releases/download/is-7_1_0/innosetup-7.1.0-x64.exe'
    $innoSha256='0362A383ED217D4C4239B5933866DD96D3EB2102737DA92F80F6057A4B40DF2F'
    if(-not(Test-Path $innoInstaller)){& $python -c 'import sys,urllib.request; urllib.request.urlretrieve(sys.argv[1],sys.argv[2])' $innoUrl $innoInstaller;if($LASTEXITCODE -ne 0){throw 'Inno Setup 下载失败。'}}
    if((Get-FileHash -Algorithm SHA256 -LiteralPath $innoInstaller).Hash -ne $innoSha256){throw 'Inno Setup 安装器校验失败。'}
    $innoDirectory=Join-Path $toolsRoot 'Inno Setup 7'
    $process=Start-Process -FilePath $innoInstaller -ArgumentList @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-','/CURRENTUSER',"/DIR=`"$innoDirectory`"") -WindowStyle Hidden -Wait -PassThru
    if($process.ExitCode -ne 0 -or -not(Test-Path $iscc)){throw 'Inno Setup 编译器安装失败。'}
}
$iss=Join-Path $repoRoot 'packaging\windows\installer.iss'
& $iscc "/DWebViewBootstrapper=$bootstrap" "/DSourceDir=$distDir" "/DOutputDir=$releaseRoot" "/DAppVersion=$Version" $iss
if($LASTEXITCODE -ne 0){throw '安装程序生成失败。'}
$installer=Get-ChildItem -LiteralPath $releaseRoot -Filter "DBA工作台-安装程序-$Version-x64.exe" | Select-Object -First 1
if(-not $installer){throw '没有找到最终安装程序。'}
$hash=Get-FileHash -Algorithm SHA256 -LiteralPath $installer.FullName
[IO.File]::WriteAllText((Join-Path $releaseRoot "$($installer.Name).sha256"),"$($hash.Hash) *$($installer.Name)`n",(New-Object Text.UTF8Encoding($false)))
Write-Host "安装程序：$($installer.FullName)"
Write-Host "SHA256：$($hash.Hash)"
