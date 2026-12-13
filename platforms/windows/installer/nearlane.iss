#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\..\nearlane-0.1.0-windows-x64"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\..\dist"
#endif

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
OutputDir={#OutputDir}
OutputBaseFilename=Nearlane-{#AppVersion}-windows-x64-setup
SetupIconFile=..\Nearlane.App\Assets\Nearlane.ico
UninstallDisplayIcon={app}\Nearlane.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Nearlane"; Filename: "{app}\Nearlane.exe"; IconFilename: "{app}\Assets\Nearlane.ico"
Name: "{autodesktop}\Nearlane"; Filename: "{app}\Nearlane.exe"; IconFilename: "{app}\Assets\Nearlane.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\Nearlane.exe"; Description: "{cm:LaunchProgram,Nearlane}"; Flags: nowait postinstall skipifsilent
