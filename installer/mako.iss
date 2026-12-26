; Inno Setup script for Mako Desktop Shell (Windows 11 x64)
; Build with: iscc /DMyAppVersion=0.1.0 installer\mako.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

#define MyAppName "Mako"
#define MyAppPublisher "Mako Contributors"
#define MyAppURL "https://github.com/trymakos/mako"
#define MyAppExeName "mako-shell.exe"
#define StageDir "..\dist\mako-" + MyAppVersion + "-windows-x64"

[Setup]
AppId={{9A3C4E2B-7B42-4C94-9E55-6D6A5F4D0B11}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=mako-{#MyAppVersion}-windows-x64-setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
MinVersion=10.0.19041

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "autostart"; Description: "Start Mako automatically when signing in to Windows"; GroupDescription: "Startup:"; Flags: unchecked
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\mako-shell.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-finder.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-settings.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-calendar.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-activity.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-space.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-notes.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-calculator.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-media.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\mako-ctl.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\shell-recovery.exe"; DestDir: "{app}"; Flags: ignoreversion
; Media plays more kinds of file with these, when the package has them.
Source: "{#StageDir}\avutil-60.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\swresample-6.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\avcodec-62.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\avformat-62.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\libass-9.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\ass-9.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\libass.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#StageDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE-CupertinoIcons.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Mako Shell"; Filename: "{app}\mako-shell.exe"
Name: "{group}\Mako Finder"; Filename: "{app}\mako-finder.exe"
Name: "{group}\Mako Settings"; Filename: "{app}\mako-settings.exe"
Name: "{group}\Mako Calendar"; Filename: "{app}\mako-calendar.exe"
Name: "{group}\Mako Activity Monitor"; Filename: "{app}\mako-activity.exe"
Name: "{group}\Mako Space"; Filename: "{app}\mako-space.exe"
Name: "{group}\Mako Notes"; Filename: "{app}\mako-notes.exe"
Name: "{group}\Mako Calculator"; Filename: "{app}\mako-calculator.exe"
Name: "{group}\Mako Media"; Filename: "{app}\mako-media.exe"
Name: "{group}\Mako Emergency Recovery"; Filename: "{app}\shell-recovery.exe"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Mako"; Filename: "{app}\mako-shell.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "MakoShell"; ValueData: """{app}\mako-shell.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Always restore the Windows taskbar and desktop icons and cleanly stop Mako before removing binaries.
Filename: "{app}\shell-recovery.exe"; RunOnceId: "MakoRestoreTaskbar"; Flags: runhidden waituntilterminated
