; p2l-player Windows installer (Inno Setup 6):
;   ISCC /DAppVersion=x.y.z /DAppImage=<staged dir> /DOutputDir=<folder> /DIconFile=<.ico> [/DArch=arm64] p2l-player.iss
;
; Supports current-user (no UAC, default) and all-users (UAC) installations, file associations for
; .p2lrt / .moc3 / .qdpreview + Explorer "Open With" for .model3.json (.json), Explorer folder
; context menu ("Browse Live2D Models with p2l-player"), and optional PATH registration.

#ifndef AppVersion
  #error Define AppVersion
#endif
#ifndef AppImage
  #error Define AppImage
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef Arch
  #define Arch "x64"
#endif

#if Pos("-", AppVersion) > 0
  #define NumericVersion Copy(AppVersion, 1, Pos("-", AppVersion) - 1)
#else
  #define NumericVersion AppVersion
#endif

[Setup]
; Never change: Inno Setup tracks upgrades and opposite-scope detection by AppId.
AppId={{B9C8D7E6-4F3A-421B-9C8D-7E6F5A4B3C2D}
AppName=p2l-player
AppVersion={#AppVersion}
AppVerName=p2l-player {#AppVersion}
AppPublisher=PSD2Live
AppPublisherURL=https://github.com/tsunehimatoi/p2l-player
AppSupportURL=https://github.com/tsunehimatoi/p2l-player/issues
AppUpdatesURL=https://github.com/tsunehimatoi/p2l-player/releases
AppCopyright=© 2026 PSD2Live. Licensed under MIT.
VersionInfoVersion={#NumericVersion}
VersionInfoDescription=p2l-player Setup
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
UsePreviousPrivileges=yes
UsePreviousTasks=yes
ChangesAssociations=yes
ChangesEnvironment=yes
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
DefaultDirName={autopf}\p2l-player
DisableDirPage=auto
DirExistsWarning=no
DefaultGroupName=p2l-player
DisableProgramGroupPage=yes
UninstallDisplayName=p2l-player
UninstallDisplayIcon={app}\p2l-player.exe
#ifdef IconFile
SetupIconFile={#IconFile}
#endif
OutputDir={#OutputDir}
OutputBaseFilename=p2l-player-v{#AppVersion}-windows-{#Arch}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ShowLanguageDialog=auto
CloseApplications=yes
RestartApplications=no
SetupLogging=yes
UninstallLogging=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "zh"; MessagesFile: "ChineseSimplified.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"

[CustomMessages]
en.AppRunning=p2l-player is currently running from the installation folder. Close it and click Retry.
zh.AppRunning=p2l-player 正在从安装目录运行。请关闭它，然后点击「重试」。
ja.AppRunning=p2l-player がインストール先から実行中です。終了してから「再試行」をクリックしてください。
ko.AppRunning=p2l-player가 설치 폴더에서 실행 중입니다. 종료한 뒤 [다시 시도]를 누르세요.
en.AppStillRunning=p2l-player is still running.
zh.AppStillRunning=p2l-player 仍在运行。
ja.AppStillRunning=p2l-player がまだ実行中です。
ko.AppStillRunning=p2l-player가 아직 실행 중입니다.
en.RemovingOtherScope=Removing the previous p2l-player %1 installation from the other install mode...
zh.RemovingOtherScope=正在移除另一安装模式下的旧版 p2l-player %1……
ja.RemovingOtherScope=別のインストールモードで導入された p2l-player %1 を削除しています...
ko.RemovingOtherScope=다른 설치 모드로 설치된 이전 p2l-player %1을(를) 제거하는 중입니다...
en.OtherScopeRemoveFailed=The previous p2l-player %1 installation in the other install mode could not be removed (error %2). Uninstall it in Settings > Apps, then run this setup again.
zh.OtherScopeRemoveFailed=无法移除另一安装模式下的旧版 p2l-player %1（错误 %2）。请在「设置 > 应用」中先卸载它，然后重新运行安装程序。
ja.OtherScopeRemoveFailed=別のインストールモードの p2l-player %1 を削除できませんでした（エラー %2）。「設定 > アプリ」からアンインストールしてから、もう一度セットアップを実行してください。
ko.OtherScopeRemoveFailed=다른 설치 모드의 p2l-player %1을(를) 제거하지 못했습니다(오류 %2). [설정 > 앱]에서 제거한 뒤 설치 프로그램을 다시 실행하세요.
en.ClearCachePrompt=Also delete p2l-player's local texture cache?%n%nFolder: %1%nYour Live2D models are never modified or removed.
zh.ClearCachePrompt=同时删除 p2l-player 的本地纹理缓存吗？%n%n目录：%1%n你的 Live2D 模型文件不会被修改或删除。
ja.ClearCachePrompt=p2l-player のローカルテクスチャキャッシュも削除しますか？%n%nフォルダ: %1%nLive2D モデルファイル自体は変更・削除されません。
ko.ClearCachePrompt=p2l-player의 로컬 텍스처 캐시도 삭제할까요?%n%n폴더: %1%nLive2D 모델 파일은 변경되거나 삭제되지 않습니다.
en.TaskGroupShortcuts=Shortcuts:
zh.TaskGroupShortcuts=快捷方式：
ja.TaskGroupShortcuts=ショートカット:
ko.TaskGroupShortcuts=바로 가기:
en.TaskGroupIntegration=System integration:
zh.TaskGroupIntegration=系统集成：
ja.TaskGroupIntegration=システム統合:
ko.TaskGroupIntegration=시스템 통합:
en.TaskStartMenuIcon=Create a Start Menu shortcut
zh.TaskStartMenuIcon=创建开始菜单快捷方式
ja.TaskStartMenuIcon=スタートメニューにショートカットを作成する
ko.TaskStartMenuIcon=시작 메뉴 바로 가기 만들기
en.TaskDesktopIcon=Create a desktop shortcut
zh.TaskDesktopIcon=创建桌面快捷方式
ja.TaskDesktopIcon=デスクトップにショートカットを作成する
ko.TaskDesktopIcon=바탕 화면 바로 가기 만들기
en.TaskAssociateFiles=Associate .p2lrt, .moc3, .qdpreview files (and add Open With for .model3.json)
zh.TaskAssociateFiles=关联 .p2lrt、.moc3、.qdpreview 模型文件（并为 .model3.json 注册打开方式）
ja.TaskAssociateFiles=.p2lrt・.moc3・.qdpreview ファイルを関連付ける（.model3.json を「プログラムから開く」に登録）
ko.TaskAssociateFiles=.p2lrt, .moc3, .qdpreview 파일 연결(.model3.json 연결 프로그램 등록 포함)
en.TaskFolderContext=Add "Browse Live2D Models with p2l-player" to Explorer folder context menu
zh.TaskFolderContext=在资源管理器文件夹右键菜单中添加「使用 p2l-player 浏览模型目录」
ja.TaskFolderContext=エクスプローラーのフォルダ右クリックメニューに「p2l-player で Live2D モデルを一覧表示」を追加する
ko.TaskFolderContext=탐색기 폴더 우클릭 메뉴에 "p2l-player로 Live2D 모델 탐색" 추가
en.TaskAddToPath=Add p2l-player to PATH
zh.TaskAddToPath=将 p2l-player 添加到 PATH 环境变量
ja.TaskAddToPath=p2l-player を PATH に追加する
ko.TaskAddToPath=p2l-player를 PATH에 추가
en.ModelFileDesc=Live2D / P2LRT Model
zh.ModelFileDesc=Live2D / P2LRT 模型
ja.ModelFileDesc=Live2D / P2LRT モデル
ko.ModelFileDesc=Live2D / P2LRT 모델
en.FolderContextLabel=Browse Live2D Models with p2l-player
zh.FolderContextLabel=使用 p2l-player 浏览模型目录
ja.FolderContextLabel=p2l-player で Live2D モデルを一覧表示
ko.FolderContextLabel=p2l-player로 Live2D 모델 탐색

[Tasks]
Name: "startmenuicon"; Description: "{cm:TaskStartMenuIcon}"; GroupDescription: "{cm:TaskGroupShortcuts}"
Name: "desktopicon"; Description: "{cm:TaskDesktopIcon}"; GroupDescription: "{cm:TaskGroupShortcuts}"; Flags: unchecked
Name: "associatefiles"; Description: "{cm:TaskAssociateFiles}"; GroupDescription: "{cm:TaskGroupIntegration}"
Name: "foldercontext"; Description: "{cm:TaskFolderContext}"; GroupDescription: "{cm:TaskGroupIntegration}"
Name: "addtopath"; Description: "{cm:TaskAddToPath}"; GroupDescription: "{cm:TaskGroupIntegration}"; Flags: unchecked

[Files]
Source: "{#AppImage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\p2l-player"; Filename: "{app}\p2l-player.exe"; Tasks: startmenuicon
Name: "{autodesktop}\p2l-player"; Filename: "{app}\p2l-player.exe"; Tasks: desktopicon

[Registry]
; HKA targets HKCU in current-user mode (no UAC needed) and HKLM in all-users mode.
; ProgID & Open With application registration
Root: HKA; Subkey: "Software\Classes\p2l-player.Model"; ValueType: string; ValueName: ""; ValueData: "{cm:ModelFileDesc}"; Flags: uninsdeletekey; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\p2l-player.Model\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\p2l-player.exe"",0"; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\p2l-player.Model\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\p2l-player.exe"" ""%1"""; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\Applications\p2l-player.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\p2l-player.exe"" ""%1"""; Flags: uninsdeletekey; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\Applications\p2l-player.exe\SupportedTypes"; ValueType: string; ValueName: ".p2lrt"; ValueData: ""; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\Applications\p2l-player.exe\SupportedTypes"; ValueType: string; ValueName: ".moc3"; ValueData: ""; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\Applications\p2l-player.exe\SupportedTypes"; ValueType: string; ValueName: ".qdpreview"; ValueData: ""; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\Applications\p2l-player.exe\SupportedTypes"; ValueType: string; ValueName: ".json"; ValueData: ""; Tasks: associatefiles

; Direct file associations for Live2D / P2LRT model formats
Root: HKA; Subkey: "Software\Classes\.p2lrt"; ValueType: string; ValueName: ""; ValueData: "p2l-player.Model"; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\.p2lrt\OpenWithProgids"; ValueType: string; ValueName: "p2l-player.Model"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\.moc3"; ValueType: string; ValueName: ""; ValueData: "p2l-player.Model"; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\.moc3\OpenWithProgids"; ValueType: string; ValueName: "p2l-player.Model"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\.qdpreview"; ValueType: string; ValueName: ""; ValueData: "p2l-player.Model"; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles
Root: HKA; Subkey: "Software\Classes\.qdpreview\OpenWithProgids"; ValueType: string; ValueName: "p2l-player.Model"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles

; OpenWithProgids ONLY for .json so .model3.json appears in "Open With -> p2l-player" without hijacking unrelated .json files
Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; ValueType: string; ValueName: "p2l-player.Model"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: associatefiles

; Explorer folder & folder-background context menu -> opens tiled Grid Wall directly
Root: HKA; Subkey: "Software\Classes\Directory\shell\p2l-player"; ValueType: string; ValueName: ""; ValueData: "{cm:FolderContextLabel}"; Flags: uninsdeletekey; Tasks: foldercontext
Root: HKA; Subkey: "Software\Classes\Directory\shell\p2l-player"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\p2l-player.exe"",0"; Tasks: foldercontext
Root: HKA; Subkey: "Software\Classes\Directory\shell\p2l-player\command"; ValueType: string; ValueName: ""; ValueData: """{app}\p2l-player.exe"" --grid ""%1"""; Tasks: foldercontext
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\p2l-player"; ValueType: string; ValueName: ""; ValueData: "{cm:FolderContextLabel}"; Flags: uninsdeletekey; Tasks: foldercontext
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\p2l-player"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\p2l-player.exe"",0"; Tasks: foldercontext
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\p2l-player\command"; ValueType: string; ValueName: ""; ValueData: """{app}\p2l-player.exe"" --grid ""%V"""; Tasks: foldercontext

[Run]
Filename: "{app}\p2l-player.exe"; Description: "{cm:LaunchProgram,p2l-player}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
const
  InnoUninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{B9C8D7E6-4F3A-421B-9C8D-7E6F5A4B3C2D}_is1';
  ERROR_SUCCESS = 0;
  ENV_HWND_BROADCAST = $FFFF;
  ENV_WM_SETTINGCHANGE = $001A;
  ENV_SMTO_ABORTIFHUNG = $0002;

type
  TOtherScopeInstall = record
    Found: Boolean;
    RootKey: Integer;
    PerMachine: Boolean;
    Version: String;
    Folder: String;
    UninstallExe: String;
  end;

var
  OtherScopeInstall: TOtherScopeInstall;
  ClearCache: Boolean;

function SendMessageTimeoutW(hWnd: HWND; Msg: UINT; wParam: LongInt; lParam: String; fuFlags: UINT; uTimeout: UINT; var lpdwResult: DWORD): LongInt;
  external 'SendMessageTimeoutW@user32.dll stdcall';

procedure FindOtherScopeInstall;
var
  UninstallStr, Location, Version: String;
  Root: Integer;
  PerMachine: Boolean;
begin
  OtherScopeInstall.Found := False;
  if IsAdminInstallMode then begin
    Root := HKCU;
    PerMachine := False;
    if not RegKeyExists(Root, InnoUninstallKey) then Exit;
  end else begin
    PerMachine := True;
    if RegKeyExists(HKLM64, InnoUninstallKey) then
      Root := HKLM64
    else if RegKeyExists(HKLM32, InnoUninstallKey) then
      Root := HKLM32
    else
      Exit;
  end;
  UninstallStr := '';
  Location := '';
  Version := '';
  RegQueryStringValue(Root, InnoUninstallKey, 'UninstallString', UninstallStr);
  RegQueryStringValue(Root, InnoUninstallKey, 'InstallLocation', Location);
  RegQueryStringValue(Root, InnoUninstallKey, 'DisplayVersion', Version);
  UninstallStr := RemoveQuotes(Trim(UninstallStr));
  if Location <> '' then Location := RemoveBackslashUnlessRoot(Location);
  if (UninstallStr = '') or not FileExists(UninstallStr) then begin
    Log('Opposite-scope uninstall entry has no runnable uninstaller; skipping: ' + UninstallStr);
    Exit;
  end;
  OtherScopeInstall.Found := True;
  OtherScopeInstall.RootKey := Root;
  OtherScopeInstall.PerMachine := PerMachine;
  OtherScopeInstall.Version := Version;
  OtherScopeInstall.Folder := Location;
  OtherScopeInstall.UninstallExe := UninstallStr;
  Log(Format('Found opposite-scope p2l-player %s (%s) at %s', [Version, UninstallStr, Location]));
end;

function InitializeSetup(): Boolean;
begin
  FindOtherScopeInstall;
  Result := True;
end;

function StartsWithFolder(const Path, Folder: String): Boolean;
begin
  Result := (Folder <> '') and (Pos(Uppercase(AddBackslash(Folder)), Uppercase(Path)) = 1);
end;

function AppRunningIn(const Folders: TArrayOfString): Boolean;
var
  Locator, Service, Processes, Process: Variant;
  I, J: Integer;
  Path: String;
begin
  Result := False;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Processes := Service.ExecQuery('SELECT ExecutablePath FROM Win32_Process WHERE Name = ''p2l-player.exe''');
    for I := 0 to Processes.Count - 1 do begin
      Process := Processes.ItemIndex(I);
      if VarIsNull(Process.ExecutablePath) then begin
        Result := True;
        Exit;
      end;
      Path := Process.ExecutablePath;
      for J := 0 to GetArrayLength(Folders) - 1 do
        if StartsWithFolder(Path, Folders[J]) then begin
          Result := True;
          Exit;
        end;
    end;
  except
    Log('Could not list running processes: ' + GetExceptionMessage);
  end;
end;

function WaitForAppClosed(const Folders: TArrayOfString): Boolean;
begin
  Result := True;
  while AppRunningIn(Folders) do
    if SuppressibleMsgBox(CustomMessage('AppRunning'), mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then begin
      Result := False;
      Exit;
    end;
end;

function RemoveOtherScopeInstall: String;
var
  Params: String;
  Code, Attempts: Integer;
  Started, UsedShellExec: Boolean;
begin
  Result := '';
  if not OtherScopeInstall.Found then Exit;
  WizardForm.PreparingLabel.Caption := FmtMessage(CustomMessage('RemovingOtherScope'), [OtherScopeInstall.Version]);
  WizardForm.PreparingLabel.Visible := True;
  Params := '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART';
  Log('Removing opposite-scope p2l-player ' + OtherScopeInstall.Version + ': "' + OtherScopeInstall.UninstallExe + '" ' + Params);
  Code := ERROR_SUCCESS;
  UsedShellExec := OtherScopeInstall.PerMachine and not IsAdmin;
  if UsedShellExec and WizardSilent then begin
    Log('Cannot remove per-machine opposite-scope installation silently without administrator privileges.');
    Result := FmtMessage(CustomMessage('OtherScopeRemoveFailed'), [OtherScopeInstall.Version, 'elevation required']);
    Exit;
  end;
  if UsedShellExec then
    Started := ShellExec('runas', OtherScopeInstall.UninstallExe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code)
  else
    Started := Exec(OtherScopeInstall.UninstallExe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code);
  if not Started then begin
    Log(Format('Opposite-scope uninstaller failed to start (error %d)', [Code]));
    Result := FmtMessage(CustomMessage('OtherScopeRemoveFailed'), [OtherScopeInstall.Version, IntToStr(Code)]);
    Exit;
  end;
  if (not UsedShellExec) and (Code <> ERROR_SUCCESS) then begin
    Log(Format('Opposite-scope uninstaller exited with %d', [Code]));
    Result := FmtMessage(CustomMessage('OtherScopeRemoveFailed'), [OtherScopeInstall.Version, IntToStr(Code)]);
    Exit;
  end;
  Attempts := 0;
  while (RegKeyExists(OtherScopeInstall.RootKey, InnoUninstallKey) or FileExists(OtherScopeInstall.UninstallExe)) and (Attempts < 300) do begin
    Sleep(200);
    Attempts := Attempts + 1;
  end;
  if RegKeyExists(OtherScopeInstall.RootKey, InnoUninstallKey) then begin
    Log('Timed out waiting for opposite-scope uninstaller to finish.');
    Result := FmtMessage(CustomMessage('OtherScopeRemoveFailed'), [OtherScopeInstall.Version, 'timeout']);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Folders: TArrayOfString;
  FolderCount: Integer;
begin
  Result := '';
  FolderCount := 1;
  if OtherScopeInstall.Found and (OtherScopeInstall.Folder <> '') then
    FolderCount := 2;
  SetArrayLength(Folders, FolderCount);
  Folders[0] := ExpandConstant('{app}');
  if FolderCount = 2 then
    Folders[1] := OtherScopeInstall.Folder;
  if not WaitForAppClosed(Folders) then begin
    Result := CustomMessage('AppStillRunning');
    Exit;
  end;
  Result := RemoveOtherScopeInstall;
end;

function InitializeUninstall(): Boolean;
var
  Folders: TArrayOfString;
  CacheDir: String;
begin
  SetArrayLength(Folders, 1);
  Folders[0] := ExpandConstant('{app}');
  Result := WaitForAppClosed(Folders);
  if not Result then Exit;
  CacheDir := ExpandConstant('{localappdata}\p2l-player');
  ClearCache := ExpandConstant('{param:CLEARCACHE|0}') = '1';
  if (not ClearCache) and (not UninstallSilent) and DirExists(CacheDir) then
    ClearCache := MsgBox(FmtMessage(CustomMessage('ClearCachePrompt'), [CacheDir]), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
end;

function NormalizePathEntry(const S: String): String;
begin
  Result := RemoveBackslashUnlessRoot(Trim(RemoveQuotes(Trim(S))));
end;

procedure BroadcastEnvironmentChange;
var
  MsgResult: DWORD;
begin
  MsgResult := 0;
  SendMessageTimeoutW(ENV_HWND_BROADCAST, ENV_WM_SETTINGCHANGE, 0, 'Environment', ENV_SMTO_ABORTIFHUNG, 5000, MsgResult);
end;

// Adds or removes Entry in the active scope's PATH (HKCU\Environment for current-user, HKLM for all-users),
// preserving REG_EXPAND_SZ and avoiding duplicates or partial-name collisions.
procedure UpdatePathEntry(const Entry: String; ShouldExist: Boolean);
var
  RootKey: Integer;
  SubKey, CurrentPath, NormalizedTarget, Segment, NormalizedSegment, NewPath: String;
  P: Integer;
  Found, Changed: Boolean;
begin
  NormalizedTarget := Uppercase(NormalizePathEntry(Entry));
  if NormalizedTarget = '' then Exit;
  if IsAdminInstallMode then begin
    RootKey := HKLM;
    SubKey := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  end else begin
    RootKey := HKCU;
    SubKey := 'Environment';
  end;
  CurrentPath := '';
  if RegValueExists(RootKey, SubKey, 'Path') then begin
    if not RegQueryStringValue(RootKey, SubKey, 'Path', CurrentPath) then begin
      Log('Failed to read existing PATH from registry; skipping update to avoid overwriting PATH.');
      Exit;
    end;
  end;
  NewPath := '';
  Found := False;
  Changed := False;
  while CurrentPath <> '' do begin
    P := Pos(';', CurrentPath);
    if P > 0 then begin
      Segment := Copy(CurrentPath, 1, P - 1);
      Delete(CurrentPath, 1, P);
    end else begin
      Segment := CurrentPath;
      CurrentPath := '';
    end;
    NormalizedSegment := Uppercase(NormalizePathEntry(Segment));
    if NormalizedSegment = '' then Continue;
    if NormalizedSegment = NormalizedTarget then begin
      if not ShouldExist then begin
        Found := True;
        Changed := True;
        Continue;
      end;
      if Found then begin
        Changed := True;
        Continue;
      end;
      Found := True;
    end;
    if NewPath <> '' then NewPath := NewPath + ';';
    NewPath := NewPath + Trim(Segment);
  end;
  if ShouldExist and not Found then begin
    if NewPath <> '' then NewPath := NewPath + ';';
    NewPath := NewPath + NormalizePathEntry(Entry);
    Changed := True;
  end;
  if Changed then begin
    if not RegWriteExpandStringValue(RootKey, SubKey, 'Path', NewPath) then
      Log('Failed to update PATH in registry.')
    else begin
      Log('Updated PATH entry (' + Entry + ', present=' + IntToStr(Ord(ShouldExist)) + ').');
      BroadcastEnvironmentChange;
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    UpdatePathEntry(ExpandConstant('{app}'), WizardIsTaskSelected('addtopath'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  CacheDir: String;
begin
  if (CurUninstallStep = usPostUninstall) then begin
    UpdatePathEntry(ExpandConstant('{app}'), False);
    if ClearCache then begin
      CacheDir := ExpandConstant('{localappdata}\p2l-player');
      if DirExists(CacheDir) then begin
        if DelTree(CacheDir, True, True, True) then
          Log('Removed local texture cache: ' + CacheDir)
        else
          Log('Could not fully remove local texture cache: ' + CacheDir);
      end;
    end;
  end;
end;
