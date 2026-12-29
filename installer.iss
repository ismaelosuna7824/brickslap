; Per-user install: no administrator prompt, and the app can update itself in place.
; Build with: iscc /DVersion=0.1.0 installer.iss

#define Name "Brickslap"
#define Url "https://github.com/ismaelosuna7824/brickslap"

[Setup]
; The updater writes DisplayVersion under this id (crates/app/src/actualizacion.rs).
AppId={{7C1D9E52-3B0A-4C5E-9A44-6E1F0B8D2A71}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name}
AppPublisher=Ismael Osuna
AppPublisherURL={#Url}
AppSupportURL={#Url}/issues
AppUpdatesURL={#Url}/releases
DefaultDirName={localappdata}\Programs\{#Name}
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputDir=target\installer
OutputBaseFilename=Brickslap-Setup
SetupIconFile=assets\icon.ico
UninstallDisplayIcon={app}\brickslap.exe
UninstallDisplayName={#Name}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "target\release\brickslap.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\brickslap.exe"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\brickslap.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\brickslap.exe"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\brickslap.old"
Type: files; Name: "{app}\brickslap.new"

[Code]
{ Changes to Windows outlive the app, so warn before removing the tool that undoes them. }
function InitializeUninstall(): Boolean;
begin
  Result := UninstallSilent or not FileExists(ExpandConstant('{localappdata}\Brickslap\state.json'));
  if not Result then
    Result := MsgBox('Your changes to Windows will stay after you uninstall Brickslap.' + #13#10#13#10 +
      'To undo them first, open Brickslap and choose "Back to Windows" on each part.' + #13#10#13#10 +
      'Uninstall anyway?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
end;
