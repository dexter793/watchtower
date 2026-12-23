; Installs for the current user only, so no administrator password is needed.
[Setup]
AppId={{6C0B7B0E-5C1D-4E0B-9C55-3B1F2A7C9D41}
AppName=WatchTower
AppVersion={#Version}
AppPublisher=WatchTower
DefaultDirName={localappdata}\Programs\WatchTower
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=WatchTower-Setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\WatchTower.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Tasks]
Name: desktopicon; Description: "Put WatchTower on the desktop"

[Files]
Source: "..\dist\WatchTower\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\WatchTower"; Filename: "{app}\WatchTower.exe"
Name: "{autodesktop}\WatchTower"; Filename: "{app}\WatchTower.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\WatchTower.exe"; Description: "Open WatchTower"; Flags: nowait postinstall skipifsilent

[Registry]
; Removes the "Start with Windows" entry, if there is one, when uninstalling.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "WatchTower"; ValueType: none; Flags: uninsdeletevalue
