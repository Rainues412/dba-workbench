#ifndef SourceDir
  #error SourceDir must be supplied by the build script
#endif
#ifndef OutputDir
  #error OutputDir must be supplied by the build script
#endif
#ifndef AppVersion
  #error AppVersion must be supplied by the build script
#endif

[Setup]
AppId={{B446CC25-D12C-4A45-9826-A2AB6038A19E}
AppName=DBA 工作台
AppVersion={#AppVersion}
AppPublisher=DBA Workbench
DefaultDirName={localappdata}\Programs\DBA 工作台
DefaultGroupName=DBA 工作台
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=DBA工作台-安装程序-{#AppVersion}-x64
SetupIconFile=..\..\src-tauri\icons\dba-workbench-icon.ico
UninstallDisplayIcon={app}\DBA工作台.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic
CloseApplications=yes
RestartApplications=no
UsePreviousAppDir=yes

[Languages]
Name: "chinesesimp"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加快捷方式："; Flags: checkedonce

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#WebViewBootstrapper}"; DestDir: "{tmp}"; Flags: dontcopy

[Icons]
Name: "{autoprograms}\DBA 工作台"; Filename: "{app}\DBA工作台.exe"; WorkingDir: "{app}"; AppUserModelID: "DBAWorkbench.Desktop"
Name: "{autodesktop}\DBA 工作台"; Filename: "{app}\DBA工作台.exe"; WorkingDir: "{app}"; AppUserModelID: "DBAWorkbench.Desktop"; Tasks: desktopicon

[Run]
Filename: "{app}\DBA工作台.exe"; Description: "启动 DBA 工作台"; Flags: nowait postinstall skipifsilent

[Code]
function HasWebView2(): Boolean;
var Version: String;
begin
  Result := (RegQueryStringValue(HKLM32, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) and (Version <> '') and (Version <> '0.0.0.0')) or
    (RegQueryStringValue(HKCU, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) and (Version <> '') and (Version <> '0.0.0.0'));
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var ExitCode: Integer;
begin
  Result := '';
  if HasWebView2() then Exit;
  ExtractTemporaryFile('MicrosoftEdgeWebview2Setup.exe');
  if not Exec(ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'), '/silent /install', '', SW_HIDE, ewWaitUntilTerminated, ExitCode) then
    Result := '无法启动 WebView2 安装程序，请联网安装 WebView2 后重试。'
  else if not HasWebView2() then
    Result := '未能安装 WebView2，请确认网络连接后重试。';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDirectory: String;
  StartupCommand: String;
  StartupExecutable: String;
begin
  if CurUninstallStep <> usUninstall then
    Exit;

  StartupExecutable := ExpandConstant('{app}\DBA工作台.exe');
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run',
       'DBAWorkbench', StartupCommand) then
  begin
    if (CompareText(StartupCommand, '"' + StartupExecutable + '" --on-logon') = 0) or
       (CompareText(StartupCommand, StartupExecutable + ' --on-logon') = 0) then
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'DBAWorkbench');
  end;

  DataDirectory := ExpandConstant('{localappdata}\DBA Workbench');
  if DirExists(DataDirectory) and
     (SuppressibleMsgBox(
       '是否同时删除 DBA 工作台的全部应用数据？' + #13#10 + #13#10 +
       '选择“是”将永久删除数据库、密码保险箱恢复密钥、日志和目录授权配置。' + #13#10 +
       '选择“否”将保留数据，以便重新安装后继续使用。',
       mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES) then
  begin
    if not DelTree(DataDirectory, True, True, True) then
      MsgBox('应用数据未能完全删除，请手动检查：' + DataDirectory, mbError, MB_OK);
  end;
end;
