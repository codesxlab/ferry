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
; Per-user install without admin rights is offered too.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Ferry-Setup-{#AppVersion}
SetupIconFile={#Bundle}\ferry.ico
UninstallDisplayIcon={app}\bin\ferry.exe
UninstallDisplayName=Ferry
LicenseFile={#Bundle}\LICENSE.txt
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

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

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#Bundle}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Ferry"; Filename: "{app}\bin\ferry.exe"; IconFilename: "{app}\ferry.ico"
Name: "{autodesktop}\Ferry"; Filename: "{app}\bin\ferry.exe"; IconFilename: "{app}\ferry.ico"; Tasks: desktopicon

[Run]
; Lets the Ferry browser extension hand over downloads (registry keys under HKEY_CURRENT_USER).
Filename: "{app}\bin\ferry.exe"; Parameters: "--register-browsers"; Flags: runhidden waituntilterminated
Filename: "{app}\bin\ferry.exe"; Description: "{cm:LaunchProgram,Ferry}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\bin\ferry.exe"; Parameters: "--unregister-browsers"; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterBrowsers"
; Ferry (it may run in the background) and GLib's session bus, which outlives it, must end before their files can go;
; only ours, not other programs' gdbus.exe.
Filename: "powershell.exe"; Parameters: "-NoProfile -NonInteractive -Command ""Get-Process ferry,gdbus -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -like '{app}\bin\*' } | Stop-Process -Force"""; Flags: runhidden waituntilterminated; RunOnceId: "StopSessionBus"
