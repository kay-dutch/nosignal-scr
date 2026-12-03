; Inno Setup script for the NoSignal screen saver on Windows.
;
; Build:  iscc /DAppVersion=0.1.0 installer\nosignal.iss
; Expects dist\NoSignal.scr to exist (scripts\build-windows-scr.ps1).

#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif

#define AppName "NoSignal"
#define AppScr "NoSignal.scr"
#define AppPublisher "kay-dutch"

[Setup]
; Never change this GUID: it is how Windows recognises an upgrade as the
; same product rather than a second copy beside the first.  (Not Drivey's:
; the two are different products.)
AppId={{5151B385-9D63-4EC6-BF3C-A1A64799378A}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} screen saver {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://github.com/kay-dutch/nosignal-scr
AppSupportURL=https://github.com/kay-dutch/nosignal-scr/issues
VersionInfoVersion={#AppVersion}

; Per user, into %LocalAppData%\Programs: no administrator rights and no
; UAC prompt. A screen saver does not have to live in System32; Windows
; runs whatever SCRNSAVE.EXE in the registry points at.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
UsePreviousAppDir=yes
DisableProgramGroupPage=yes
; No licence page: the MIT licence places conditions on redistributing the
; code, none on installing the program. The LICENSE file goes in beside it.
OutputDir=..\dist
OutputBaseFilename=NoSignal-Setup-{#AppVersion}
UninstallDisplayName={#AppName} screen saver
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "activate"; Description: "Make {#AppName} the active screen saver"

[Files]
Source: "..\dist\{#AppScr}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md";      DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE";        DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICE";         DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName} settings";            Filename: "{app}\{#AppScr}"; Parameters: "/c"
Name: "{group}\Run {#AppName} now";             Filename: "{app}\{#AppScr}"; Parameters: "/s"
Name: "{group}\Screen saver settings (Windows)"; Filename: "{sys}\control.exe"; Parameters: "desk.cpl,,1"

[Registry]
; The screen saver Windows runs, when the task is ticked. The time-out
; is only set when there is none yet (Windows defaults it to 15 minutes
; with the value absent, but some systems have it at 0 = never).
Root: HKCU; Subkey: "Control Panel\Desktop"; ValueType: string; ValueName: "SCRNSAVE.EXE";      ValueData: "{app}\{#AppScr}"; Tasks: activate
Root: HKCU; Subkey: "Control Panel\Desktop"; ValueType: string; ValueName: "ScreenSaveActive";  ValueData: "1";                Tasks: activate
Root: HKCU; Subkey: "Control Panel\Desktop"; ValueType: string; ValueName: "ScreenSaveTimeOut"; ValueData: "600";              Tasks: activate; Flags: createvalueifdoesntexist

[Run]
Filename: "{sys}\control.exe"; Parameters: "desk.cpl,,1"; \
  Description: "Open the screen saver settings"; \
  Flags: nowait postinstall skipifsilent shellexec

[UninstallDelete]
; The settings file in %AppData%\NoSignal is the user's and stays. The
; log is ours.
Type: files;     Name: "{userappdata}\NoSignal\nosignal.log"
Type: dirifempty; Name: "{userappdata}\NoSignal"
Type: dirifempty; Name: "{app}"

[Code]
// Point Windows at some other screen saver only if it still points at
// this one; a saver the user picked since is theirs.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  current: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    if RegQueryStringValue(HKCU, 'Control Panel\Desktop', 'SCRNSAVE.EXE', current) then
    begin
      if CompareText(current, ExpandConstant('{app}\{#AppScr}')) = 0 then
        RegDeleteValue(HKCU, 'Control Panel\Desktop', 'SCRNSAVE.EXE');
    end;
  end;
end;
