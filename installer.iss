; Per-user installer, so it needs no administrator rights. Build the app first, then run:
;   iscc /DVersion=0.1.0 installer.iss
#ifndef Version
  #error Pass the version, for example /DVersion=0.1.0
#endif

[Setup]
; Identifies Snowfall to Windows. Never change it, or updates will install a second copy.
AppId={{7E0B4C52-93D1-4F86-A3C7-5D21F8E6B094}
AppName=Snowfall
AppVersion={#Version}
AppPublisher=nezjusz
AppPublisherURL=https://github.com/nezjusz/snowfall
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={autopf}\Snowfall
DisableProgramGroupPage=yes
; The mutex from main.rs: asks the user to quit Snowfall before replacing or removing it.
AppMutex=Local\SnowfallSingleInstance
UninstallDisplayIcon={app}\snowfall.exe
WizardStyle=modern
OutputDir=target\installer
OutputBaseFilename=SnowfallSetup

[Files]
Source: "target\release\snowfall.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Snowfall"; Filename: "{app}\snowfall.exe"

[Registry]
; Written by the app's "Run on startup" box (startup.rs), only removed here.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Snowfall"; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "{app}\snowfall.exe"; Description: "Start Snowfall"; Flags: nowait postinstall skipifsilent
