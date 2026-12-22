; Needs /DAppVersion, /DSourceDir and /DOutputDir, see .github/workflows/release.yml.
[Setup]
AppId={{8F6E2A5C-4D1B-4B9E-9A2F-7E1C8D5B3A01}
AppName=Nearlane
AppVersion={#AppVersion}
AppPublisher=Nearlane (amemiya02)
AppPublisherURL=https://github.com/amemiya02/nearlane
AppSupportURL=https://github.com/amemiya02/nearlane/issues
AppUpdatesURL=https://github.com/amemiya02/nearlane/releases
DefaultDirName={autopf}\Nearlane
DefaultGroupName=Nearlane
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputDir={#OutputDir}
OutputBaseFilename=Nearlane-{#AppVersion}-windows-x64-setup
SetupIconFile=..\Nearlane.App\Assets\Nearlane.ico
UninstallDisplayIcon={app}\Nearlane.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
; StopNearlane does this, for programs without a window too.
CloseApplications=no
; "Send to" and starting with Windows belong to the user who installs, also with administrator rights.
UsedUserAreasWarning=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; What versions up to 0.1.4 installed and this one does not have.
Type: files; Name: "{app}\Nearlane.Agent.exe"
Type: files; Name: "{app}\Nearlane.ShellExt.dll"
Type: files; Name: "{app}\nearlane-thumb.exe"
Type: files; Name: "{app}\nearlane_ipc.dll"
Type: files; Name: "{app}\AppxManifest.xml"
Type: files; Name: "{app}\install-win10-verb-and-firewall.ps1"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Nearlane"; Filename: "{app}\Nearlane.exe"; IconFilename: "{app}\Assets\Nearlane.ico"
Name: "{autodesktop}\Nearlane"; Filename: "{app}\Nearlane.exe"; IconFilename: "{app}\Assets\Nearlane.ico"; Tasks: desktopicon
Name: "{usersendto}\Nearlane"; Filename: "{app}\Nearlane.exe"; Parameters: "--send"; IconFilename: "{app}\Assets\Nearlane.ico"

[Registry]
; Pairing links
Root: HKA; Subkey: "Software\Classes\nearlane"; ValueType: string; ValueData: "URL:Nearlane"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\nearlane"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\nearlane\DefaultIcon"; ValueType: string; ValueData: "{app}\Nearlane.exe,0"
Root: HKA; Subkey: "Software\Classes\nearlane\shell\open\command"; ValueType: string; ValueData: """{app}\Nearlane.exe"" ""%1"""
; The menu of files and folders
Root: HKA; Subkey: "Software\Classes\*\shell\Nearlane"; ValueType: string; ValueData: "Nearlane"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\shell\Nearlane"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\Nearlane.exe,0"
Root: HKA; Subkey: "Software\Classes\*\shell\Nearlane\command"; ValueType: string; ValueData: """{app}\Nearlane.exe"" --send ""%1"""
Root: HKA; Subkey: "Software\Classes\Directory\shell\Nearlane"; ValueType: string; ValueData: "Nearlane"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Directory\shell\Nearlane"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\Nearlane.exe,0"
Root: HKA; Subkey: "Software\Classes\Directory\shell\Nearlane\command"; ValueType: string; ValueData: """{app}\Nearlane.exe"" --send ""%1"""
; Only the app sets this. It goes with the app.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Nearlane"; Flags: dontcreatekey uninsdeletevalue

[Run]
; Without administrator rights, Windows asks the user when the service first listens.
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Nearlane"""; Flags: runhidden; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Nearlane"" dir=in action=allow program=""{app}\nearlaned.exe"" protocol=udp profile=private,domain"; Flags: runhidden; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Nearlane"" dir=in action=allow program=""{app}\nearlaned.exe"" protocol=udp profile=public remoteip=localsubnet"; Flags: runhidden; Check: IsAdminInstallMode
Filename: "{app}\Nearlane.exe"; Description: "{cm:LaunchProgram,Nearlane}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Nearlane"""; Flags: runhidden; Check: IsAdminInstallMode; RunOnceId: "Firewall"

[Code]
{ Files of running programs cannot be replaced. The app comes first, or it would start the service again. }
procedure StopNearlane;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im Nearlane.exe /im Nearlane.Agent.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im nearlaned.exe /im nearlane-thumb.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopNearlane;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then StopNearlane;
end;
