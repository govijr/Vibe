#ifndef AppVersion
  #error AppVersion must be supplied by package.py
#endif
#ifndef AppArch
  #define AppArch "x64"
#endif

[Setup]
AppId=dev.gx.app
AppName=gx
AppVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\gx
DefaultGroupName=gx
PrivilegesRequired=lowest
OutputBaseFilename=gx-{#AppVersion}-windows-{#AppArch}-setup
Compression=lzma2
SolidCompression=yes
UninstallDisplayIcon={app}\gx.exe
#if AppArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.17763
CloseApplications=yes
ChangesAssociations=no

[Files]
Source: "{#BinaryPath}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\gx"; Filename: "{app}\gx.exe"; WorkingDir: "{%USERPROFILE|{app}}"; AppUserModelID: "dev.gx.app"

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\dev.gx.app"; ValueType: string; ValueName: "DisplayName"; ValueData: "gx"; Flags: uninsdeletekey

[Run]
Filename: "{app}\gx.exe"; Description: "Open gx"; Flags: nowait postinstall skipifsilent
