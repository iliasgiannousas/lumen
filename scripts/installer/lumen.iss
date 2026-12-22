#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#define AppName "Lumen"
#define AppExeName "lumen.exe"

[Setup]
AppId={{7A9B4C2E-6F1D-4E3A-9C8B-2D5E7F0A1B3C}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Lumen Maintainers
DefaultDirName={autopf}\Lumen
DefaultGroupName=Lumen
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
ChangesEnvironment=yes
OutputDir=..\..\dist
OutputBaseFilename=lumen-{#AppVersion}-x64-setup
SetupIconFile=..\..\assets\lumen.ico
UninstallDisplayIcon={app}\lumen.ico
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "Add Lumen to PATH"; GroupDescription: "System integration:"; Flags: unchecked
Name: "contextmenu"; Description: "Add 'Open with Lumen' context menu"; GroupDescription: "System integration:"; Flags: unchecked

[Files]
Source: "..\..\dist\windows\lumen.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\lumen.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\lumen.ico"
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\lumen.ico"; Tasks: desktopicon

[Registry]
; Using HKA so per-user installs write to HKCU and never require elevation.
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithLumen"; ValueType: string; ValueName: ""; ValueData: "Open with Lumen"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithLumen"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\lumen.ico"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithLumen\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%1"""; Tasks: contextmenu; Flags: uninsdeletekey

Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\OpenWithLumen"; ValueType: string; ValueName: ""; ValueData: "Open with Lumen"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\OpenWithLumen"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\lumen.ico"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\OpenWithLumen\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%V"""; Tasks: contextmenu; Flags: uninsdeletekey

[Code]
function GetEnvRootKey: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function GetEnvSubkey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function PathContainsEntry(const Paths, Entry: String): Boolean;
var
  NormalizedPaths, NormalizedEntry: String;
begin
  NormalizedPaths := ';' + Uppercase(Paths) + ';';
  NormalizedEntry := ';' + Uppercase(RemoveBackslashUnlessRoot(Entry)) + ';';
  Result := (Pos(NormalizedEntry, NormalizedPaths) > 0) or
            (Pos(';' + Uppercase(AddBackslash(Entry)) + ';', NormalizedPaths) > 0);
end;

procedure AddToPath(const DirPath: String);
var
  RootKey: Integer;
  Subkey, CurrentPath, CleanDir: String;
begin
  RootKey := GetEnvRootKey;
  Subkey := GetEnvSubkey;
  CleanDir := RemoveBackslashUnlessRoot(DirPath);

  if not RegQueryStringValue(RootKey, Subkey, 'Path', CurrentPath) then
    CurrentPath := '';

  if PathContainsEntry(CurrentPath, CleanDir) then
    Exit;

  if (CurrentPath <> '') and (Copy(CurrentPath, Length(CurrentPath), 1) <> ';') then
    CurrentPath := CurrentPath + ';';

  RegWriteExpandStringValue(RootKey, Subkey, 'Path', CurrentPath + CleanDir);
end;

procedure RemoveFromPath(const DirPath: String);
var
  RootKey: Integer;
  Subkey, CurrentPath, Remaining, Token, NewPath, CleanDir, UpperDir: String;
  SepPos: Integer;
begin
  RootKey := GetEnvRootKey;
  Subkey := GetEnvSubkey;
  if not RegQueryStringValue(RootKey, Subkey, 'Path', CurrentPath) then
    Exit;

  CleanDir := RemoveBackslashUnlessRoot(DirPath);
  UpperDir := Uppercase(CleanDir);
  Remaining := CurrentPath;
  NewPath := '';

  while Remaining <> '' do
  begin
    SepPos := Pos(';', Remaining);
    if SepPos > 0 then
    begin
      Token := Copy(Remaining, 1, SepPos - 1);
      Delete(Remaining, 1, SepPos);
    end
    else
    begin
      Token := Remaining;
      Remaining := '';
    end;

    if (Token <> '') and (Uppercase(RemoveBackslashUnlessRoot(Token)) <> UpperDir) then
    begin
      if NewPath <> '' then
        NewPath := NewPath + ';';
      NewPath := NewPath + Token;
    end;
  end;

  if NewPath <> CurrentPath then
    RegWriteExpandStringValue(RootKey, Subkey, 'Path', NewPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
