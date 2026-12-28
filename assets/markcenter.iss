; The setup program for Windows. Run after a release build: iscc assets\markcenter.iss
[Setup]
AppName=markcenter
; Windows shows no version for the app: the update button would leave an old one there.
AppVerName=markcenter
; Where install.ps1, which the update button runs, puts the app. So it is not a choice.
DefaultDirName={localappdata}\Programs\markcenter
DisableDirPage=yes
AlwaysShowDirOnReadyPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ShowLanguageDialog=no
WizardStyle=modern
SetupIconFile=icon.ico
UninstallDisplayIcon={app}\markcenter.exe
OutputDir=..\target\release
OutputBaseFilename=markcenter-windows-x64-setup

[Languages]
Name: en; MessagesFile: compiler:Default.isl
Name: ko; MessagesFile: compiler:Languages\Korean.isl

[Files]
Source: ..\target\release\markcenter.exe; DestDir: {app}; Flags: ignoreversion

[Icons]
Name: {userprograms}\markcenter; Filename: {app}\markcenter.exe

[Run]
Filename: {app}\markcenter.exe; Description: {cm:LaunchProgram,markcenter}; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What an update set aside.
Type: files; Name: {app}\*.old
