[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$OutputDirectory,
    [Parameter(Mandatory=$true)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [string]$Python
)
$ErrorActionPreference='Stop'
$repoRoot=(Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$outputRoot=[IO.Path]::GetFullPath($OutputDirectory)
if ($outputRoot.StartsWith($repoRoot+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)) {throw '组件输出必须位于源码仓库之外。'}
if (-not $Python) { $Python=Join-Path $repoRoot '.runtime\.venv\Scripts\python.exe' }
if (-not (Test-Path -LiteralPath $Python)) { $Python=(Get-Command python.exe -ErrorAction Stop).Source }
& $Python -c 'import sys; assert sys.version_info[:2]==(3,12), "Browser component must be built with Python 3.12"'
if ($LASTEXITCODE -ne 0) {throw '构建服务组件需要 Python 3.12。'}
$buildRoot=Join-Path $outputRoot '.build\browser-component'
$downloads=Join-Path $outputRoot '.build\tools\browser-runtime'
$assets=Join-Path $outputRoot 'installer'
New-Item -ItemType Directory -Path $buildRoot,$downloads,$assets -Force | Out-Null
$env:TEMP=Join-Path $buildRoot 'temp'
$env:TMP=$env:TEMP
New-Item -ItemType Directory -Path $env:TEMP -Force | Out-Null
$env:PIP_CACHE_DIR=Join-Path $outputRoot '.build\cache\pip'
# Official Python.org embeddable runtime; digest from the release's Sigstore bundle.
$archive=Join-Path $downloads 'python-3.12.10-embed-amd64.zip'
$expected='4ACBED6DD1C744B0376E3B1CF57CE906F9DC9E95E68824584C8099A63025A3C3'
if (-not (Test-Path -LiteralPath $archive)) {
    & $Python -c 'import sys,urllib.request; urllib.request.urlretrieve(sys.argv[1],sys.argv[2])' 'https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip' $archive
    if ($LASTEXITCODE -ne 0) { throw 'Python 运行环境下载失败。' }
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $expected) {throw 'Python 运行环境校验失败。'}
$stage=Join-Path $buildRoot "stage-$Version"
if (Test-Path -LiteralPath $stage) {
    $resolved=(Resolve-Path -LiteralPath $stage).Path
    if (-not $resolved.StartsWith($buildRoot+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)) {throw '组件暂存目录超出构建范围。'}
    Remove-Item -LiteralPath $resolved -Recurse
}
$runtime=Join-Path $stage 'python'
$server=Join-Path $stage 'server'
New-Item -ItemType Directory -Path $runtime,$server -Force | Out-Null
Expand-Archive -LiteralPath $archive -DestinationPath $runtime
Set-Content -LiteralPath (Join-Path $runtime 'python312._pth') -Encoding ascii -Value @('python312.zip','.', 'Lib\site-packages','..\server','import site')
& $Python -m pip install --disable-pip-version-check --only-binary=:all: --no-compile --target (Join-Path $runtime 'Lib\site-packages') -r (Join-Path $repoRoot 'server\requirements-service.txt')
if ($LASTEXITCODE -ne 0) {throw '浏览器服务依赖安装失败。'}
foreach ($name in @('main.py','browser_service.py','file_viewer_runtime.py')) {Copy-Item -LiteralPath (Join-Path $repoRoot "server\$name") -Destination $server}
$backend=Join-Path $repoRoot 'server\backend'
Get-ChildItem -LiteralPath $backend -Recurse -File | Where-Object { $_.Extension -in '.py','.sql','.json','.ps1' -and $_.FullName -notmatch '[\\/]__pycache__[\\/]' } | ForEach-Object {
    $relative=$_.FullName.Substring($backend.Length+1)
    $target=Join-Path $server "backend\$relative"
    New-Item -ItemType Directory -Path (Split-Path $target -Parent) -Force | Out-Null
    Copy-Item -LiteralPath $_.FullName -Destination $target
}
Copy-Item -LiteralPath (Join-Path $repoRoot 'server\frontend_dist') -Destination $server -Recurse
$manifest=@{format='dba-browser-service-v1';version=$Version;python='3.12.10';platform='windows-x64'} | ConvertTo-Json
[IO.File]::WriteAllText((Join-Path $stage 'component.json'),$manifest,(New-Object Text.UTF8Encoding($false)))
$env:PYTHONDONTWRITEBYTECODE='1'
& (Join-Path $runtime 'python.exe') -B -c 'import fastapi,uvicorn,cryptography,argon2,pyrage,PIL; import backend.routers.scan,backend.word_preview; print("Browser runtime imports passed")'
if ($LASTEXITCODE -ne 0) {throw '独立 Python 环境验证失败。'}
$zip=Join-Path $assets "DBA-Workbench-Browser-Service-$Version-windows-x64.zip"
if (Test-Path -LiteralPath $zip) {throw '该版本的服务组件已存在，请复用或选用独立测试输出目录。'}
& $Python -c 'import pathlib,sys,zipfile; root=pathlib.Path(sys.argv[1]); archive=zipfile.ZipFile(sys.argv[2],"x",compression=zipfile.ZIP_DEFLATED,compresslevel=9); [(archive.write(p,p.relative_to(root).as_posix())) for p in root.rglob("*") if p.is_file()]; archive.close()' $stage $zip
if ($LASTEXITCODE -ne 0) {throw '服务组件打包失败。'}
$hash=(Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
Set-Content -LiteralPath "$zip.sha256" -Encoding ascii -Value "$hash *$(Split-Path $zip -Leaf)"
Write-Host "浏览器服务组件：$zip"
Write-Host "SHA256：$hash"
