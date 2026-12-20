; Fractal Forge installer. First: powershell installer\build_share.ps1 (self-contained exe, no local paths), which runs ISCC.
#define AppVer "0.6.1"
[Setup]
AppId={{6B1F4A52-3C7E-4D0B-9A41-F7A1E5C2D8B3}
AppName=Fractal Forge
AppVersion={#AppVer}
AppPublisher=Fractal Forge
DefaultDirName={autopf}\Fractal Forge
DefaultGroupName=Fractal Forge
UninstallDisplayIcon={app}\fractal_forge.exe
SetupIconFile=..\assets\icon.ico
InfoBeforeFile=..\assets\ReadMe.txt
OutputDir=Output
OutputBaseFilename=FractalForgeSetup-{#AppVer}
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
[Files]
Source: "..\target_share\release\fractal_forge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\ReadMe.txt"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{group}\Fractal Forge"; Filename: "{app}\fractal_forge.exe"
Name: "{autodesktop}\Fractal Forge"; Filename: "{app}\fractal_forge.exe"; Tasks: desktopicon
[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
[Run]
Filename: "{app}\fractal_forge.exe"; Description: "Launch Fractal Forge"; Flags: nowait postinstall skipifsilent
