; TranslateBook installer (Inno Setup 6).
; Build in CI or locally:
;   ISCC /DMyAppVersion=v0.2.0 /DPayloadDir=<payload-dir> installer\booktrans.iss
; <payload-dir> must contain booktrans.exe, TranslateBook.exe, README.md,
; LICENSE, glossaries\ and examples\.

#ifndef MyAppVersion
#define MyAppVersion "0.0.0"
#endif

#ifndef PayloadDir
#define PayloadDir "payload"
#endif

[Setup]
AppId={{6B2A9C1E-4D7F-4A3B-9E5C-1F8D2A7B4C90}
AppName=TranslateBook
AppVersion={#MyAppVersion}
AppPublisher=dorofeevb1
AppPublisherURL=https://github.com/dorofeevb1/TranslateBook
AppSupportURL=https://github.com/dorofeevb1/TranslateBook/issues
DefaultDirName={autopf}\TranslateBook
DefaultGroupName=TranslateBook
DisableProgramGroupPage=yes
LicenseFile={#PayloadDir}\LICENSE
OutputDir=out
OutputBaseFilename=TranslateBook-{#MyAppVersion}-setup-x64
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog commandline
ChangesEnvironment=yes
UninstallDisplayIcon={app}\TranslateBook.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; \
    GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addpath"; Description: "Add the install directory to the user PATH"; \
    GroupDescription: "Environment:"
Name: "apikey"; Description: "Save the API key (BOOKTRANS_API_KEY)"; \
    GroupDescription: "Environment:"

[Files]
Source: "{#PayloadDir}\booktrans.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\TranslateBook.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\glossaries\*"; DestDir: "{app}\glossaries"; \
    Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#PayloadDir}\examples\*"; DestDir: "{app}\examples"; \
    Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\TranslateBook"; Filename: "{app}\TranslateBook.exe"
Name: "{autodesktop}\TranslateBook"; Filename: "{app}\TranslateBook.exe"; \
    Tasks: desktopicon

[Run]
Filename: "{app}\TranslateBook.exe"; Description: "{cm:LaunchProgram,TranslateBook}"; \
    Flags: nowait postinstall skipifsilent

[Code]
var
  ApiKeyPage: TInputQueryWizardPage;

procedure InitializeWizard;
begin
  ApiKeyPage := CreateInputQueryPage(wpSelectTasks,
    'API key',
    'Where should TranslateBook send translation requests?',
    'The key is stored in the BOOKTRANS_API_KEY user environment variable. ' +
    'Leave empty to skip; it can be set later.');
  ApiKeyPage.Add('API key:', False);
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = ApiKeyPage.ID) and not WizardIsTaskSelected('apikey');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Path: string;
  AppDir: string;
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('apikey') and (Trim(ApiKeyPage.Values[0]) <> '') then
      RegWriteStringValue(HKEY_CURRENT_USER, 'Environment',
        'BOOKTRANS_API_KEY', Trim(ApiKeyPage.Values[0]));

    if WizardIsTaskSelected('addpath') then
    begin
      AppDir := ExpandConstant('{app}');
      if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
        Path := '';
      if Pos(';' + Uppercase(AppDir) + ';', ';' + Uppercase(Path) + ';') = 0 then
      begin
        if Path <> '' then
          Path := Path + ';';
        RegWriteStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path + AppDir);
      end;
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path: string;
  AppDir: string;
  Idx: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    RegDeleteValue(HKEY_CURRENT_USER, 'Environment', 'BOOKTRANS_API_KEY');

    AppDir := ExpandConstant('{app}');
    if RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
    begin
      Idx := Pos(';' + Uppercase(AppDir), ';' + Uppercase(Path));
      if Idx > 0 then
      begin
        Delete(Path, Idx, Length(AppDir) + 1);
        RegWriteStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path);
      end;
    end;
  end;
end;
