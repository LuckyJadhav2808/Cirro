#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif

[Setup]
AppId={{7E8B5B8A-4D7E-4C4B-9C64-2B8F4E9C71A2}
AppName=Cirro
AppVersion={#AppVersion}
AppPublisher=Cirro
AppPublisherURL=https://github.com/LuckyJadhav2808/Cirro
DefaultDirName={autopf}\Cirro
DefaultGroupName=Cirro
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..\dist
OutputBaseFilename=Cirro-v{#AppVersion}-Setup
SetupIconFile=..\..\flutter_app\windows\runner\resources\app_icon.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=yes
UninstallDisplayIcon={app}\cirro.exe

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "autostart"; Description: "Start Cirro automatically when I sign in to Windows"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "..\..\flutter_app\build\windows\x64\runner\Release\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Cirro"; Filename: "{app}\cirro.exe"
Name: "{autodesktop}\Cirro"; Filename: "{app}\cirro.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Cirro"; ValueData: """{app}\cirro.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\cirro.exe"; Description: "Launch Cirro"; Flags: nowait postinstall skipifsilent
