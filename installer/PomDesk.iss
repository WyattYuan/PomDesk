; Inno Setup 6.7.4. Pass /DSourceDir=... /DAppVersion=... /O...
[Setup]
AppId={{801F9266-353B-4F3D-94CB-D78E6ABDF563}
AppName=PomDesk
AppVersion={#AppVersion}
AppPublisher=PomDesk
AppPublisherURL=https://github.com/WyattYuan/PomDesk
VersionInfoVersion={#AppVersion}.0
VersionInfoProductVersion={#AppVersion}.0
VersionInfoProductTextVersion={#AppVersion}
SetupIconFile=..\assets\pomdesk.ico
DefaultDirName={localappdata}\Programs\PomDesk
DisableDirPage=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=PomDesk-{#AppVersion}-windows-x64-installer
UninstallDisplayIcon={app}\PomDesk.exe
CloseApplications=no
RestartApplications=no
Compression=lzma2
SolidCompression=yes
WizardStyle=modern dynamic
LanguageDetectionMethod=uilanguage
UsePreviousLanguage=no
ShowLanguageDialog=auto
UsePreviousTasks=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "zhCN"; MessagesFile: "lang\ChineseSimplified.isl"
Name: "zhTW"; MessagesFile: "lang\ChineseTraditional.isl"

[CustomMessages]
english.Shortcuts=Shortcuts
zhCN.Shortcuts=快捷方式
zhTW.Shortcuts=捷徑
english.Integration=Windows integration
zhCN.Integration=系统集成
zhTW.Integration=系統整合
english.Tools=Command-line tools
zhCN.Tools=命令行工具
zhTW.Tools=命令列工具
english.Menu=Add PomDesk to the desktop context menu
zhCN.Menu=添加桌面右键菜单
zhTW.Menu=新增桌面右鍵選單
english.Startup=Start PomDesk when I sign in to Windows
zhCN.Startup=登录 Windows 时自动启动 PomDesk
zhTW.Startup=登入 Windows 時自動啟動 PomDesk
english.PathTask=Add pomdesk-cli to my PATH
zhCN.PathTask=将 pomdesk-cli 添加到用户 PATH
zhTW.PathTask=將 pomdesk-cli 加入使用者 PATH
english.LaunchNow=Launch PomDesk now
zhCN.LaunchNow=立即启动 PomDesk
zhTW.LaunchNow=立即啟動 PomDesk
english.WrongDir=Install PomDesk in the current user's Programs folder.
zhCN.WrongDir=请将 PomDesk 安装在当前用户的 Programs 文件夹中。
zhTW.WrongDir=請將 PomDesk 安裝在目前使用者的 Programs 資料夾中。
english.WrongVersion=The installed program is newer or its version could not be verified.
zhCN.WrongVersion=已安装的版本较新，或无法验证其版本。
zhTW.WrongVersion=已安裝的版本較新，或無法驗證其版本。
english.CloseHost=Please close PomDesk and retry.
zhCN.CloseHost=请先退出 PomDesk 再重试。
zhTW.CloseHost=請先結束 PomDesk 再重試。
english.MenuError=Could not update the PomDesk desktop menu.
zhCN.MenuError=无法更新 PomDesk 桌面右键菜单。
zhTW.MenuError=無法更新 PomDesk 桌面右鍵選單。
english.PathError=Could not update your PATH. Retry in PomDesk settings.
zhCN.PathError=无法更新用户 PATH，请在设置中心重试。
zhTW.PathError=無法更新使用者 PATH，請在設定中心重試。
english.RemovePath=Could not remove PomDesk from your PATH.
zhCN.RemovePath=无法从用户 PATH 中移除 PomDesk。
zhTW.RemovePath=無法從使用者 PATH 中移除 PomDesk。
english.StartupError=Could not update the PomDesk startup entry.
zhCN.StartupError=无法更新 PomDesk 登录启动项。
zhTW.StartupError=無法更新 PomDesk 登入啟動項。

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:Shortcuts}"; Flags: unchecked
Name: "desktopmenu"; Description: "{cm:Menu}"; GroupDescription: "{cm:Integration}"
Name: "startup"; Description: "{cm:Startup}"; GroupDescription: "{cm:Integration}"; Flags: unchecked
Name: "clipath"; Description: "{cm:PathTask}"; GroupDescription: "{cm:Tools}"

[Run]
Filename: "{app}\PomDesk.exe"; Description: "{cm:LaunchNow}"; Flags: postinstall nowait skipifsilent

[Files]
Source: "{#SourceDir}\PomDesk.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\pomdesk-settings.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\pomdesk-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\pomdesk-updater.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\PomDesk"; Filename: "{app}\PomDesk.exe"
Name: "{userdesktop}\PomDesk"; Filename: "{app}\PomDesk.exe"; Tasks: desktopicon

[Code]
const
  MenuKey = 'Software\Classes\DesktopBackground\shell\PomDesk';
  PathOwners = 'Software\PomDesk\CliPath';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

function FindHub(ClassName, Title: String): HWND;
  external 'FindWindowW@user32.dll stdcall';
function HubPID(Window: HWND; var PID: Cardinal): Cardinal;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
function OpenHost(Access: Cardinal; Inherit: Boolean; PID: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function HostPath(Process: THandle; Flags: Cardinal; Buffer: String; var Size: Cardinal): Boolean;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
function WaitHost(Process: THandle; Timeout: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHost(Process: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function AppExe: String;
begin
  Result := ExpandConstant('{app}\PomDesk.exe');
end;

function StopInstalledHost: Boolean;
var
  Hub: HWND;
  PID, Size: Cardinal;
  Process: THandle;
  Image: String;
begin
  Result := True;
  if not FileExists(AppExe) then Exit;
  Hub := FindHub('PomDesk.Control.1', 'PomDesk ' + #183 + ' default');
  if Hub = 0 then Exit;
  Result := False;
  if HubPID(Hub, PID) = 0 then Exit;
  Process := OpenHost($101000, False, PID);  { SYNCHRONIZE | QUERY_LIMITED_INFORMATION }
  if Process = 0 then Exit;
  try
    Size := 32768;
    SetLength(Image, Size);
    if not HostPath(Process, 0, Image, Size) then Exit;
    SetLength(Image, Size);
    if CompareText(Image, AppExe) <> 0 then begin
      Result := True;
      Exit;
    end;
    { Same message as --quit, addressed only to the verified control window. }
    if PostMessage(Hub, $8008, 0, 0) then
      Result := WaitHost(Process, 30000) = 0;
  finally
    CloseHost(Process);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Installed, Requested: Int64;
  ExistingVersion: String;
begin
  Result := '';
  if CompareText(ExpandConstant('{app}'), ExpandConstant('{localappdata}\Programs\PomDesk')) <> 0 then
    Result := CustomMessage('WrongDir')
  else if FileExists(AppExe) and
    (not GetVersionNumbersString(AppExe, ExistingVersion) or
     not StrToVersion(ExistingVersion, Installed) or
     not StrToVersion('{#AppVersion}', Requested) or
     (ComparePackedVersion(Installed, Requested) > 0)) then
    Result := CustomMessage('WrongVersion')
  else if not StopInstalledHost then
    Result := CustomMessage('CloseHost');
end;

function OwnMenu: Boolean;
var
  Owner, Icon: String;
begin
  Result := RegQueryStringValue(HKCU, MenuKey, 'PomDesk.MenuVersion', Owner) and
    (Owner = 'PomDesk.DesktopBackground.1') and
    RegQueryStringValue(HKCU, MenuKey, 'Icon', Icon) and
    (CompareText(Icon, '"' + AppExe + '",0') = 0);
end;

function TaskSpecified(const Task: String): Boolean;
var
  I: Integer;
  Arg: String;
begin
  Result := True;
  for I := 1 to ParamCount do begin
    Arg := Lowercase(ParamStr(I));
    if Pos('/tasks=', Arg) = 1 then Exit;
    if (Pos('/mergetasks=', Arg) = 1) and (Pos(Task, Arg) > 0) then Exit;
  end;
  Result := False;
end;

var
  TasksInitialized: Boolean;

{ Settings can change after the previous installation. }
procedure SyncTasks;
var
  Value: String;
begin
  if TasksInitialized then Exit;
  TasksInitialized := True;
  if not TaskSpecified('startup') then begin
    if RegQueryStringValue(HKCU, RunKey, 'PomDesk', Value) and
       (CompareText(Value, '"' + AppExe + '"') = 0) then
      WizardSelectTasks('startup')
    else
      WizardSelectTasks('!startup');
  end;
  if not TaskSpecified('clipath') and
     RegQueryStringValue(HKCU, PathOwners, ExpandConstant('{app}'), Value) then begin
    if Value = 'off' then WizardSelectTasks('!clipath')
    else WizardSelectTasks('clipath');
  end;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpSelectTasks) or (CurPageID = wpReady) then SyncTasks;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  Command, PathAction: String;
begin
  if CurStep <> ssPostInstall then Exit;
  if WizardIsTaskSelected('desktopmenu') then begin
    if not RegKeyExists(HKCU, MenuKey) or OwnMenu then
      if not Exec(AppExe, '--register-desktop-menu', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
        RaiseException(CustomMessage('MenuError'));
  end else if OwnMenu then begin
    if not Exec(AppExe, '--unregister-desktop-menu', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      RaiseException(CustomMessage('MenuError'));
  end;
  if WizardIsTaskSelected('startup') then begin
    if not RegValueExists(HKCU, RunKey, 'PomDesk') then
      if not RegWriteStringValue(HKCU, RunKey, 'PomDesk', '"' + AppExe + '"') then
        RaiseException(CustomMessage('StartupError'));
  end else if RegQueryStringValue(HKCU, RunKey, 'PomDesk', Command) and
              (CompareText(Command, '"' + AppExe + '"') = 0) then
    if not RegDeleteValue(HKCU, RunKey, 'PomDesk') then
      RaiseException(CustomMessage('StartupError'));
  if WizardIsTaskSelected('clipath') then PathAction := '--enable-cli-path'
  else PathAction := '--disable-cli-path';
  if not Exec(AppExe, PathAction, '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    SuppressibleMsgBox(CustomMessage('PathError'), mbInformation, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
  Code: Integer;
begin
  if CurUninstallStep <> usUninstall then Exit;
  if not StopInstalledHost then begin
    SuppressibleMsgBox(CustomMessage('CloseHost'), mbError, MB_OK, IDOK);
    Abort;
  end;
  if FileExists(AppExe) then
    if not Exec(AppExe, '--uninstall-cli-path', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      SuppressibleMsgBox(CustomMessage('RemovePath'), mbInformation, MB_OK, IDOK);
  if OwnMenu then begin
    if not Exec(AppExe, '--unregister-desktop-menu', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      if OwnMenu then
        if not RegDeleteKeyIncludingSubkeys(HKCU, MenuKey) then
          RaiseException(CustomMessage('MenuError'));
  end;
  if RegQueryStringValue(HKCU, RunKey, 'PomDesk', Command) and
     (CompareText(Command, '"' + AppExe + '"') = 0) then
    if not RegDeleteValue(HKCU, RunKey, 'PomDesk') then
      RaiseException(CustomMessage('StartupError'));
end;
