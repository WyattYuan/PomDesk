; Inno Setup 6.3+. Pass /DSourceDir=... /DAppVersion=... /O...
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
OutputBaseFilename=PomDesk-Setup-x64
UninstallDisplayIcon={app}\PomDesk.exe
CloseApplications=no
RestartApplications=no
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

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
    Result := 'PomDesk must be installed in the current user''s Programs folder.'
  else if FileExists(AppExe) and
    (not GetVersionNumbersString(AppExe, ExistingVersion) or
     not StrToVersion(ExistingVersion, Installed) or
     not StrToVersion('{#AppVersion}', Requested) or
     (ComparePackedVersion(Installed, Requested) > 0)) then
    Result := 'The installed program is newer or its version could not be verified.'
  else if not StopInstalledHost then
    Result := 'Please close PomDesk and retry.';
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

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep <> ssPostInstall then Exit;
  if not RegKeyExists(HKCU, MenuKey) or OwnMenu then
    if not Exec(AppExe, '--register-desktop-menu', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      RaiseException('Could not register the PomDesk desktop menu.');
  if not Exec(AppExe, '--install-cli-path', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    SuppressibleMsgBox('Could not add pomdesk-cli to your PATH. You can retry in PomDesk settings.', mbInformation, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
  Code: Integer;
begin
  if CurUninstallStep <> usUninstall then Exit;
  if not StopInstalledHost then begin
    SuppressibleMsgBox('Please close PomDesk and retry.', mbError, MB_OK, IDOK);
    Abort;
  end;
  if FileExists(AppExe) then
    if not Exec(AppExe, '--uninstall-cli-path', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      SuppressibleMsgBox('Could not clean up the PomDesk entry in your PATH.', mbInformation, MB_OK, IDOK);
  if OwnMenu then begin
    if not Exec(AppExe, '--unregister-desktop-menu', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      if OwnMenu then
        if not RegDeleteKeyIncludingSubkeys(HKCU, MenuKey) then
          RaiseException('Could not remove the PomDesk desktop menu.');
  end;
  if RegQueryStringValue(HKCU, RunKey, 'PomDesk', Command) and
     (CompareText(Command, '"' + AppExe + '"') = 0) then
    if not RegDeleteValue(HKCU, RunKey, 'PomDesk') then
      RaiseException('Could not remove the PomDesk startup entry.');
end;
