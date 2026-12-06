; ConsLab's Windows installer (Inno Setup 6). For one user, no administrator
; needed: it goes to %LOCALAPPDATA%\Programs\ConsLab, with a shortcut in the
; Start menu, one on the desktop if wanted, and ConsLab's project files opening
; in it. Uninstalling leaves the user's settings and projects where they are.
;
; Built by .github/workflows/package.yml:
;   ISCC /DAppVersion=0.2.0 /DArch=x64 /DFiles=<folder of the zip's files>
;        /O<output folder> /F<file name> packaging\windows\conslab.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef Files
  #error Say where the files are: /DFiles=<folder>
#endif

[Setup]
; The installation's identity: updates find it by this, so it never changes.
AppId={{6DEA8E75-09B5-4CBD-8BDF-E7AA3C85FFD5}
AppName=ConsLab
AppVersion={#AppVersion}
AppVerName=ConsLab {#AppVersion}
AppPublisher=ConsLab
AppPublisherURL=https://github.com/RICKYLER/conslab
AppSupportURL=https://github.com/RICKYLER/conslab/issues
AppUpdatesURL=https://github.com/RICKYLER/conslab/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\ConsLab
DefaultGroupName=ConsLab
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
MinVersion=10.0
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
SetupIconFile=..\icons\conslab.ico
UninstallDisplayIcon={app}\conslab.ico
UninstallDisplayName=ConsLab
WizardStyle=modern
WizardImageFile=wizard-large.bmp
WizardSmallImageFile=wizard-small.bmp
Compression=lzma2/max
SolidCompression=yes
ChangesAssociations=yes
CloseApplications=force
RestartApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[CustomMessages]
english.OpenProjects=Open ConsLab projects (.bvproj) with ConsLab
brazilianportuguese.OpenProjects=Abrir projetos do ConsLab (.bvproj) com o ConsLab

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "projects"; Description: "{cm:OpenProjects}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs
Source: "..\icons\conslab.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\ConsLab"; Filename: "{app}\ConsLab.exe"; IconFilename: "{app}\conslab.ico"
Name: "{autodesktop}\ConsLab"; Filename: "{app}\ConsLab.exe"; IconFilename: "{app}\conslab.ico"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.bvproj"; ValueType: string; ValueName: ""; ValueData: "ConsLab.Project"; Flags: uninsdeletevalue; Tasks: projects
Root: HKA; Subkey: "Software\Classes\ConsLab.Project"; ValueType: string; ValueName: ""; ValueData: "ConsLab Project"; Flags: uninsdeletekey; Tasks: projects
Root: HKA; Subkey: "Software\Classes\ConsLab.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\conslab.ico"; Tasks: projects
Root: HKA; Subkey: "Software\Classes\ConsLab.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ConsLab.exe"" ""%1"""; Tasks: projects

[Run]
Filename: "{app}\ConsLab.exe"; Description: "{cm:LaunchProgram,ConsLab}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\ConsLab.exe"; Flags: nowait; Check: HasRestartParam

[Code]
function HasRestartParam: Boolean;
begin
  Result := ExpandConstant('{param:RESTARTAPP|0}') = '1';
end;
