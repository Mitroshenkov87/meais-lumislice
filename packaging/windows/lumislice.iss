; Lumislice installer script for Inno Setup 6.
;
; Build from the repository root, for example:
;   ISCC.exe /DAppVersion=10.12.0 /DArtifactVersion=v10.12.0 ^
;            /DNumericVersion=10.12.0.0 /DSourceDir=C:\path\to\stage ^
;            /O"dist" packaging\windows\lumislice.iss
;
; SourceDir must contain lumislice.exe, lumislice-cli.exe and generation\.
; generation\ is produced by packaging/generation/stage.py for Windows.
; Samples and the icon are taken from the repository checkout.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef ArtifactVersion
  #define ArtifactVersion AppVersion
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0.0"
#endif
#define RepoDir AddBackslash(SourcePath) + "..\.."
#ifndef SourceDir
  #define SourceDir RepoDir + "\stage"
#endif

#define AppName "MEAIS Lumislice"
#define AppExeName "lumislice.exe"
#define AppUrl "https://github.com/Mitroshenkov87/meais-lumislice"

[Setup]
AppId={{1B81E8A1-DF12-453C-B198-BD3359E44340}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Lumislice contributors
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
VersionInfoVersion={#NumericVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} installer
DefaultDirName={autopf}\MEAIS Lumislice
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile={#RepoDir}\LICENSE-MIT
SetupIconFile={#RepoDir}\assets\branding\lumislice.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
ChangesAssociations=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir={#RepoDir}\dist
OutputBaseFilename=lumislice-{#ArtifactVersion}-windows-x86_64-setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[CustomMessages]
english.ProjectFileType=MEAIS Lumislice project
russian.ProjectFileType=Проект MEAIS Lumislice
english.SamplesGroup=Sample models
russian.SamplesGroup=Примеры моделей

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "assoc"; Description: "{cm:AssocFileExtension,MEAIS Lumislice,.lmsproj}"

[Files]
Source: "{#SourceDir}\lumislice.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\lumislice-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\generation\*"; DestDir: "{app}\generation"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#RepoDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoDir}\assets\cube.stl"; DestDir: "{app}\samples"; Flags: ignoreversion
Source: "{#RepoDir}\assets\overhang.stl"; DestDir: "{app}\samples"; Flags: ignoreversion
Source: "{#RepoDir}\assets\scorpion-girl-1to20.stl"; DestDir: "{app}\samples"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{group}\{cm:SamplesGroup}"; Filename: "{app}\samples"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.lmsproj"; ValueType: string; ValueName: ""; ValueData: "Lumislice.Project"; Flags: uninsdeletevalue; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\.lmsproj\OpenWithProgids"; ValueType: string; ValueName: "Lumislice.Project"; ValueData: ""; Flags: uninsdeletevalue; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Lumislice.Project"; ValueType: string; ValueName: ""; ValueData: "{cm:ProjectFileType}"; Flags: uninsdeletekey; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Lumislice.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExeName},0"; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Lumislice.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%1"""; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\SupportedTypes"; ValueType: string; ValueName: ".lmsproj"; ValueData: ""; Flags: uninsdeletekey; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}"; Flags: uninsdeletekey dontcreatekey; Tasks: assoc

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
