; The installer. tools/release.py gives it Version, Program (the exe) and Out (a folder).
[Setup]
AppId={{6E0B7C52-3B0E-4C2B-9C55-1D5A7C0E8F21}
AppName=UnShiftDelete
AppVersion={#Version}
AppPublisher=Abdelrahman Muhammad
AppPublisherURL=https://github.com/Abdelrahman-Muhammad/UnShiftDelete
VersionInfoVersion={#Version}
DefaultDirName={autopf}\UnShiftDelete
DisableProgramGroupPage=yes
DisableDirPage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=admin
WizardStyle=modern
SetupIconFile=..\gui\assets\icon.ico
UninstallDisplayIcon={app}\UnShiftDelete.exe
Compression=lzma2/max
SolidCompression=yes
; What was chosen last time may have been changed in Settings since: both start unticked, also in an update.
UsePreviousTasks=no
OutputDir={#Out}
OutputBaseFilename=UnShiftDelete-{#Version}-setup

[Messages]
WelcomeLabel2=This puts [name/ver] on your PC.%n%nLost a file just now? Cancel, and use the portable version from another drive or a USB stick instead: installing can overwrite the lost file.

[Tasks]
Name: desktop; Description: "Put an icon on the desktop"; Flags: unchecked
Name: start; Description: "Start with Windows, quietly beside the clock"; Flags: unchecked

[Files]
Source: "{#Program}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
Source: "..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"
Source: "..\gui\assets\icons\LICENSE-LUCIDE"; DestDir: "{app}"; DestName: "LICENSE-LUCIDE.txt"

[Icons]
Name: "{autoprograms}\UnShiftDelete"; Filename: "{app}\UnShiftDelete.exe"
Name: "{autodesktop}\UnShiftDelete"; Filename: "{app}\UnShiftDelete.exe"; Tasks: desktop

[Run]
; The same as the switch in Settings, where it can be turned off again.
Filename: "{app}\UnShiftDelete.exe"; Parameters: "--start"; Tasks: start; Flags: runhidden
Filename: "{app}\UnShiftDelete.exe"; Description: "Open UnShiftDelete"; Flags: postinstall nowait skipifsilent
; After an update it opens again by itself.
Filename: "{app}\UnShiftDelete.exe"; Flags: nowait; Check: Updating

[UninstallRun]
; Takes away the start with Windows and the right-click entry.
Filename: "{app}\UnShiftDelete.exe"; Parameters: "--clean"; RunOnceId: "clean"; Flags: runhidden

[UninstallDelete]
Type: filesandordirs; Name: "{app}\update"

[Code]
function Updating: Boolean;
begin
  Result := ExpandConstant('{param:update|no}') = 'yes';
end;

{ Nothing is replaced or removed while the program runs. One that updates itself is about to end. }
function Closed(Wait: Integer): Boolean;
begin
  while CheckForMutexes('UnShiftDelete') and (Wait > 0) do begin
    Sleep(250);
    Wait := Wait - 1;
  end;
  Result := True;
  while Result and CheckForMutexes('UnShiftDelete') do
    Result := SuppressibleMsgBox('UnShiftDelete is running. Right-click its icon beside the clock, choose Quit, then press OK.', mbInformation, MB_OKCANCEL, IDCANCEL) = IDOK;
end;

function InitializeSetup: Boolean;
begin
  if Updating then Result := Closed(240) else Result := Closed(0);
end;

function InitializeUninstall: Boolean;
begin
  Result := Closed(0);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if (Step = usPostUninstall) and not UninstallSilent then
    MsgBox('Files that UnShiftDelete kept for you are still in the hidden folder .UnShiftDelete on each drive. Delete that folder if you do not need them.', mbInformation, MB_OK);
end;
