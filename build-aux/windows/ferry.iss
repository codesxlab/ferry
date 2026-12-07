; The Windows installer, made by build-aux/package-windows.sh with
;   ISCC -DAppVersion=<version> -DBundle=<laid-out folder> -DOutputDir=<folder> ferry.iss

[Setup]
AppId={{FDBD6B4D-28D8-4BED-8715-A82C3DA1C082}
AppName=Ferry
AppVersion={#AppVersion}
AppVerName=Ferry {#AppVersion}
AppPublisher=CodesXlab
AppPublisherURL=https://codesxlab.com
AppSupportURL=https://github.com/codesxlab/ferry/issues
AppUpdatesURL=https://github.com/codesxlab/ferry/releases
DefaultDirName={autopf}\Ferry
DefaultGroupName=Ferry
DisableProgramGroupPage=yes
; One click: installs for the current user without admin rights, asks nothing (no language, licence, folder or
; ready pages: GPL needs no acceptance, the licence text is installed with the program) and starts Ferry when done.
; An install for all users is still possible from the command line: /ALLUSERS.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
ShowLanguageDialog=no
DisableWelcomePage=yes
DisableDirPage=yes
DisableReadyPage=yes
DisableFinishedPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Ferry-Setup-{#AppVersion}
SetupIconFile={#Bundle}\ferry.ico
UninstallDisplayIcon={app}\bin\ferry.exe
UninstallDisplayName=Ferry
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; A running Ferry is ended in PrepareToInstall below, so no "close these programs" page appears either.
CloseApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "italian"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "dutch"; MessagesFile: "compiler:Languages\Dutch.isl"
Name: "polish"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "portuguese"; MessagesFile: "compiler:Languages\Portuguese.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"
Name: "czech"; MessagesFile: "compiler:Languages\Czech.isl"
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"

[Files]
Source: "{#Bundle}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Ferry"; Filename: "{app}\bin\ferry.exe"; IconFilename: "{app}\ferry.ico"
Name: "{autodesktop}\Ferry"; Filename: "{app}\bin\ferry.exe"; IconFilename: "{app}\ferry.ico"

[Run]
; Lets the Ferry browser extension hand over downloads (registry keys under HKEY_CURRENT_USER).
Filename: "{app}\bin\ferry.exe"; Parameters: "--register-browsers"; Flags: runhidden waituntilterminated
Filename: "{app}\bin\ferry.exe"; Flags: nowait skipifsilent

[UninstallRun]
Filename: "{app}\bin\ferry.exe"; Parameters: "--unregister-browsers"; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterBrowsers"

[Code]
// Ends a running Ferry of this install and GLib's session bus it started (only ours, found by path), so their files
// can be replaced or removed. Downloads continue where they stopped the next time Ferry starts. The path goes into a
// single-quoted PowerShell string with its quotes doubled, and is compared literally (no wildcards: [ and ] are
// valid in folder names).
procedure StopFerry();
var
  Bin: String;
  Code: Integer;
begin
  Bin := ExpandConstant('{app}\bin\');
  StringChangeEx(Bin, '''', '''''', True);
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "Get-Process ferry,gdbus -ErrorAction SilentlyContinue | ' +
    'Where-Object { $_.Path -and $_.Path.StartsWith(''' + Bin + ''', [StringComparison]::OrdinalIgnoreCase) } | ' +
    'Stop-Process -Force"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopFerry();
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopFerry();
end;
