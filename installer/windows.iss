; The Windows installer (Inno Setup 6). installer/build.py fills the folder
; named by Files and calls this with /DVersion and /DFiles.
;
; It installs for the user who runs it, so Windows asks for no administrator.
; There is nothing to choose: one click installs, and the last page opens GTOpen.

[Setup]
; the name Windows knows GTOpen by: never change it, or an update installs a second copy
AppId={{7C1E3B0A-5B5F-4C57-9A43-0E5B0D7C6A21}
AppName=GTOpen
AppVersion={#Version}
AppVerName=GTOpen {#Version}
AppPublisher=GTOpen
AppPublisherURL=https://gtopen.org
VersionInfoVersion={#Version}
PrivilegesRequired=lowest
DefaultDirName={autopf}\GTOpen
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
WizardStyle=modern
SetupIconFile=..\tools\gtopen.ico
UninstallDisplayIcon={app}\GTOpen.exe
OutputBaseFilename=GTOpen-Setup
Compression=lzma2/max
SolidCompression=yes
; crates/desktop/src/first_copy.rs holds this while GTOpen is open
AppMutex=GTOpen-running
CloseApplications=no

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[InstallDelete]
Type: filesandordirs; Name: "{app}\cache\card-programs"
Type: files; Name: "{app}\nvrtc64_120_0.dll"
Type: files; Name: "{app}\nvrtc-builtins64_128.dll"
Type: files; Name: "{app}\NVIDIA-license.txt"
; page files that this version no longer has
Type: filesandordirs; Name: "{app}\web"

[Icons]
Name: "{autoprograms}\GTOpen"; Filename: "{app}\GTOpen.exe"
Name: "{autodesktop}\GTOpen"; Filename: "{app}\GTOpen.exe"

[Run]
Filename: "{app}\GTOpen.exe"; Description: "Open GTOpen"; Flags: nowait postinstall skipifsilent

[Messages]
SetupAppRunningError=GTOpen is open.%n%nSave the work you want to keep. Then right-click the GTOpen icon beside the clock, choose Quit GTOpen, and press OK here.
UninstallAppRunningError=GTOpen is open.%n%nSave the work you want to keep. Then right-click the GTOpen icon beside the clock, choose Quit GTOpen, and press OK here.
FinishedHeadingLabel=GTOpen is installed
FinishedLabel=GTOpen opens in your browser. It goes on running when you close the page, so a solve is not lost.%n%nTo quit it, right-click its icon beside the clock. It can be behind the small arrow there.
FinishedLabelNoIcons=GTOpen opens in your browser. It goes on running when you close the page, so a solve is not lost.%n%nTo quit it, right-click its icon beside the clock. It can be behind the small arrow there.
ClickFinish=
UninstalledAll=GTOpen was removed. Your saves are still there, in the folder GTOpen inside AppData\Local.
