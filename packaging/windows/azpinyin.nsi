; azpinyin 中文拼音输入法 Windows x64 标准安装程序 (NSIS 3.x Unicode + MUI2)
; 零 PowerShell 依赖，内置 UAC 提权、64 位 TSF 注册、UWP/LPAC 授权、本机 uiAccess 签名与控制面板标准卸载项。

Unicode True
ManifestDPIAware true
RequestExecutionLevel admin
SetFont "Microsoft YaHei UI" 9

!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif
!ifndef VI_VERSION
  !define VI_VERSION "${APP_VERSION}.0"
!endif
!ifndef STAGE_DIR
  !define STAGE_DIR "..\..\target\installer-stage"
!endif
!ifndef REPO_ROOT
  !define REPO_ROOT "..\.."
!endif
!ifndef OUT_FILE
  !define OUT_FILE "..\..\dist\azpinyin-Setup-${APP_VERSION}-x64.exe"
!endif

!define APP_NAME "azpinyin 中文拼音输入法"
!define APP_PUBLISHER "azpinyin contributors"
!define APP_URL "https://github.com/azraelrabbit/azpinyin"
!define TSF_CLSID "{A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C01}"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\azpinyin"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$PROGRAMFILES64\azpinyin"
InstallDirRegKey HKLM "${UNINST_KEY}" "InstallLocation"
BrandingText "azpinyin ${APP_VERSION} · 轻量离线 Rust 拼音输入法"

; 高压缩率 LZMA Solid 打包
SetCompressor /SOLID lzma
SetCompressorDictSize 64

; 版本信息（文件属性 → 详细信息）
VIProductVersion "${VI_VERSION}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey "FileDescription" "${APP_NAME} 安装程序"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "LegalCopyright" "MIT + NO CLAUDE License (MITNC-1.0) (c) 2026 ${APP_PUBLISHER}"

; MUI2 界面、现代字体与品牌图片配置
!define MUI_ABORTWARNING
!define MUI_ICON "${REPO_ROOT}\assets\icons\azpinyin.ico"
!define MUI_UNICON "${REPO_ROOT}\assets\icons\azpinyin.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${REPO_ROOT}\packaging\windows\wizard_sidebar.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${REPO_ROOT}\packaging\windows\wizard_sidebar.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_UNWELCOMEFINISHPAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "${REPO_ROOT}\packaging\windows\wizard_header.bmp"
!define MUI_HEADERIMAGE_UNBITMAP "${REPO_ROOT}\packaging\windows\wizard_header.bmp"
!define MUI_HEADERIMAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_HEADERIMAGE_UNBITMAP_STRETCH AspectFitHeight

!define MUI_WELCOMEPAGE_TITLE "欢迎安装 ${APP_NAME}"
!define MUI_WELCOMEPAGE_TEXT "轻量、离线、零拷贝 Rust 中文拼音输入法：$\r$\n$\r$\n• 零拷贝 mmap 词库与语言模型，仅占 ~6–9 MB 内存$\r$\n• 按窗口独立记忆中/英文与标点状态$\r$\n• 支持全拼、简拼、中英混输、OpenCC 简繁与 V 模式$\r$\n• 原生 Direct2D 候选框与 Windows 11 任务栏适配$\r$\n$\r$\n点击「下一步」继续安装。"

!define MUI_FINISHPAGE_TITLE "azpinyin 安装完成"
!define MUI_FINISHPAGE_TEXT_LARGE
!define MUI_FINISHPAGE_TEXT "azpinyin 已完成安装并启动后台输入法引擎。$\r$\n$\r$\n• 按 Win + Space 切换到「azpinyin 中文拼音」$\r$\n• Ctrl + Space 切中英，Ctrl + . 切标点，Ctrl + Shift + F 切简繁$\r$\n• 可在设置中心一键下载万象 .gram 增强整句模型"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "立即打开 azpinyin 设置中心"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchSettingsAsUser
!define MUI_FINISHPAGE_RUN_NOTCHECKED

; 安装向导页
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${REPO_ROOT}\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; 卸载向导页
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

; 语言（简体中文）
!insertmacro MUI_LANGUAGE "SimpChinese"

; 全局变量
Var PurgeUserData

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP|MB_OK "azpinyin 仅支持 64 位 Windows 10 / Windows 11 系统。"
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
  StrCpy $PurgeUserData "0"
  ${IfNot} ${Silent}
    MessageBox MB_ICONQUESTION|MB_YESNO|MB_DEFBUTTON2 \
      "是否同时删除您的个人配置与自学习词库（%APPDATA%\azpinyin）？$\r$\n$\r$\n选择「否」将保留个人词库和配置，方便日后重装。" \
      IDYES purge_yes IDNO purge_no
    purge_yes:
      StrCpy $PurgeUserData "1"
    purge_no:
  ${EndIf}
FunctionEnd

Function LaunchDaemonAsUser
  ; 通过 Explorer 进程以当前登录用户标准令牌启动，避免以高权限管理员令牌启动并确保 uiAccess 正常生效
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\azpinyin-daemon.exe"'
FunctionEnd

Function LaunchSettingsAsUser
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\azpinyin-settings.exe"'
FunctionEnd

; ---------------------------------------------------------------------------
; 核心组件（必选）
; ---------------------------------------------------------------------------
Section "!azpinyin 核心程序与中文词库" SecCore
  SectionIn RO

  SetOutPath "$INSTDIR"
  ${DisableX64FSRedirection}

  ; 1. 优雅停止旧版后台引擎，确保用户词库安全落盘且托盘图标不残留
  DetailPrint "正在停止旧版 azpinyin 进程..."
  ${If} ${FileExists} "$INSTDIR\azpinyin-settings.exe"
    nsExec::ExecToStack '"$INSTDIR\azpinyin-settings.exe" --setup-stop'
    Pop $0
    Pop $1
  ${EndIf}
  nsExec::ExecToStack 'taskkill /F /IM azpinyin-daemon.exe'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /F /IM azpinyin-settings.exe'
  Pop $0
  Pop $1
  Sleep 250

  ; 2. 若系统曾注册过其他路径（如开发目录）的旧 TSF DLL，先优雅注销
  ReadRegStr $0 HKLM "SOFTWARE\Classes\CLSID\${TSF_CLSID}\InprocServer32" ""
  ${If} $0 != ""
    ${If} ${FileExists} "$0"
      DetailPrint "正在注销旧路径 TSF 组件: $0"
      nsExec::ExecToStack '"$SYSDIR\regsvr32.exe" /u /s "$0"'
      Pop $1
      Pop $2
    ${EndIf}
  ${EndIf}

  ; 3. 清理历史遗留的 .old 改名文件；若目标 DLL 仍被其他应用进程占用，先原地改名并登记重启清理
  Delete "$INSTDIR\*.old.*"
  ClearErrors
  Delete "$INSTDIR\azpinyin_tsf.dll"
  ${If} ${Errors}
    Rename "$INSTDIR\azpinyin_tsf.dll" "$INSTDIR\azpinyin_tsf.dll.old.$HWNDPARENT"
    Delete /REBOOTOK "$INSTDIR\azpinyin_tsf.dll.old.$HWNDPARENT"
  ${EndIf}
  ClearErrors
  Delete "$INSTDIR\azpinyin-daemon.exe"
  ${If} ${Errors}
    Rename "$INSTDIR\azpinyin-daemon.exe" "$INSTDIR\azpinyin-daemon.exe.old.$HWNDPARENT"
    Delete /REBOOTOK "$INSTDIR\azpinyin-daemon.exe.old.$HWNDPARENT"
  ${EndIf}
  ClearErrors
  Delete "$INSTDIR\azpinyin-settings.exe"
  ${If} ${Errors}
    Rename "$INSTDIR\azpinyin-settings.exe" "$INSTDIR\azpinyin-settings.exe.old.$HWNDPARENT"
    Delete /REBOOTOK "$INSTDIR\azpinyin-settings.exe.old.$HWNDPARENT"
  ${EndIf}

  ; 4. 释放核心程序、词库与可选语言模型
  DetailPrint "正在写入程序文件与词典..."
  File "${STAGE_DIR}\azpinyin-settings.exe"
  File "${STAGE_DIR}\azpinyin_tsf.dll"
  File "${STAGE_DIR}\azpinyin-daemon.exe"
  File "${REPO_ROOT}\LICENSE"
  File "${REPO_ROOT}\THIRD_PARTY_NOTICES.md"

  SetOutPath "$INSTDIR\data"
  !ifdef HAS_AZDICT
    File "${STAGE_DIR}\data\azpinyin.azdict"
  !endif

  !ifdef INCLUDE_GRAM
    SetOutPath "$INSTDIR\data\raw"
    File "${STAGE_DIR}\data\raw\${GRAM_BASENAME}"
  !endif

  SetOutPath "$INSTDIR"

  ; 5. 授予 UWP / Windows 终端 / 开始菜单 (ALL APPLICATION PACKAGES & LPAC) 只读执行权限
  DetailPrint "正在配置 UWP / Windows 终端 / LPAC 访问权限..."
  nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$INSTDIR" /grant "*S-1-15-2-1:(OI)(CI)(RX)" "*S-1-15-2-2:(OI)(CI)(RX)" /Q'
  Pop $0
  Pop $1
  nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$INSTDIR\azpinyin_tsf.dll" /grant "*S-1-15-2-1:(RX)" "*S-1-15-2-2:(RX)" /Q'
  Pop $0
  Pop $1

  ${EnableX64FSRedirection}
SectionEnd

; ---------------------------------------------------------------------------
; 可选组件：开始菜单置顶支持 (uiAccess=true + 本机代码签名)
; ---------------------------------------------------------------------------
Section "开始菜单与 UWP 搜索框候选置顶 (uiAccess)" SecUiAccess
  SetOutPath "$INSTDIR"
  ${DisableX64FSRedirection}

  !ifdef HAS_UIACCESS_DAEMON
    DetailPrint "正在部署 uiAccess 引擎并执行本机代码签名..."
    File "/oname=azpinyin-daemon.exe" "${STAGE_DIR}\azpinyin-daemon-uiaccess.exe"
    nsExec::ExecToStack '"$INSTDIR\azpinyin-settings.exe" --setup-sign "$INSTDIR\azpinyin-daemon.exe" "$INSTDIR\azpinyin-settings.exe" "$INSTDIR\azpinyin_tsf.dll"'
    Pop $0
    Pop $1
    ${If} $0 != 0
      ; 若目标机受企业域策略限制无法导入本机受信任根证书，自动无缝回退标准版，绝不阻塞安装
      DetailPrint "本机代码签名未启用（返回码 $0），自动切换为标准模式引擎..."
      File "/oname=azpinyin-daemon.exe" "${STAGE_DIR}\azpinyin-daemon.exe"
    ${Else}
      DetailPrint "本机代码签名成功，已启用开始菜单置顶支持。"
    ${EndIf}
  !endif

  ${EnableX64FSRedirection}
SectionEnd

; ---------------------------------------------------------------------------
; 可选组件：登录自启与崩溃保活（Windows 计划任务，失败时自动回退 Run 注册表）
; ---------------------------------------------------------------------------
Section "登录自动启动与崩溃保活（推荐）" SecStartup
  ${DisableX64FSRedirection}
  DetailPrint "正在注册 Windows 计划任务（登录自启 + 崩溃自动重启）..."

  ; 生成 UTF-16LE 计划任务 XML（支持任意中文安装路径、无电池限制、无限运行、失败自动重启）
  FileOpen $R0 "$TEMP\azpinyin-task.xml" w
  FileWriteUTF16LE /BOM $R0 '<?xml version="1.0" encoding="UTF-16"?>$\r$\n'
  FileWriteUTF16LE $R0 '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">$\r$\n'
  FileWriteUTF16LE $R0 '  <RegistrationInfo><Description>azpinyin 中文拼音输入法后台引擎（登录自启与崩溃保活）</Description></RegistrationInfo>$\r$\n'
  FileWriteUTF16LE $R0 '  <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>$\r$\n'
  FileWriteUTF16LE $R0 '  <Principals><Principal id="Author"><GroupId>S-1-5-32-545</GroupId><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>$\r$\n'
  FileWriteUTF16LE $R0 '  <Settings>$\r$\n'
  FileWriteUTF16LE $R0 '    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>$\r$\n'
  FileWriteUTF16LE $R0 '    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>$\r$\n'
  FileWriteUTF16LE $R0 '    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>$\r$\n'
  FileWriteUTF16LE $R0 '    <AllowHardTerminate>true</AllowHardTerminate>$\r$\n'
  FileWriteUTF16LE $R0 '    <StartWhenAvailable>true</StartWhenAvailable>$\r$\n'
  FileWriteUTF16LE $R0 '    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>$\r$\n'
  FileWriteUTF16LE $R0 '    <AllowStartOnDemand>true</AllowStartOnDemand>$\r$\n'
  FileWriteUTF16LE $R0 '    <Enabled>true</Enabled>$\r$\n'
  FileWriteUTF16LE $R0 '    <Hidden>false</Hidden>$\r$\n'
  FileWriteUTF16LE $R0 '    <Priority>4</Priority>$\r$\n'
  FileWriteUTF16LE $R0 '    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>$\r$\n'
  FileWriteUTF16LE $R0 '    <RestartOnFailure><Interval>PT1M</Interval><Count>999</Count></RestartOnFailure>$\r$\n'
  FileWriteUTF16LE $R0 '  </Settings>$\r$\n'
  FileWriteUTF16LE $R0 '  <Actions Context="Author"><Exec><Command>$INSTDIR\azpinyin-daemon.exe</Command><WorkingDirectory>$INSTDIR</WorkingDirectory></Exec></Actions>$\r$\n'
  FileWriteUTF16LE $R0 '</Task>$\r$\n'
  FileClose $R0

  nsExec::ExecToStack '"$SYSDIR\schtasks.exe" /Create /TN "\azpinyin\AzPinyinDaemon" /XML "$TEMP\azpinyin-task.xml" /F'
  Pop $0
  Pop $1
  Delete "$TEMP\azpinyin-task.xml"

  ; 同时写入 HKLM\Run，由 explorer.exe 桌面加载瞬间立即拉起（比计划任务 LogonTrigger 早 3~8 秒）；
  ; 计划任务继续提供崩溃自动重启保活，daemon 内置单实例互斥锁保证零重复进程。
  WriteRegStr HKLM "${RUN_KEY}" "azpinyin" '"$INSTDIR\azpinyin-daemon.exe"'
  DeleteRegValue HKCU "${RUN_KEY}" "azpinyin"
  ${If} $0 != 0
    DetailPrint "计划任务注册失败（返回码 $0），已启用系统登录启动项..."
  ${EndIf}
  ${EnableX64FSRedirection}
SectionEnd

; ---------------------------------------------------------------------------
; 可选组件：开始菜单快捷方式
; ---------------------------------------------------------------------------
Section "开始菜单快捷方式" SecStartMenu
  SetShellVarContext all
  CreateDirectory "$SMPROGRAMS\azpinyin"
  CreateShortCut "$SMPROGRAMS\azpinyin\azpinyin 设置中心.lnk" "$INSTDIR\azpinyin-settings.exe" "" "$INSTDIR\azpinyin-settings.exe" 0
  CreateShortCut "$SMPROGRAMS\azpinyin\启动 azpinyin 输入法引擎.lnk" "$INSTDIR\azpinyin-daemon.exe" "" "$INSTDIR\azpinyin-daemon.exe" 0
  CreateShortCut "$SMPROGRAMS\azpinyin\卸载 azpinyin.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0
  SetShellVarContext current
SectionEnd

; ---------------------------------------------------------------------------
; 收尾注册（隐藏必执行）：注册 64 位 TSF、写入控制面板卸载项并启动引擎
; ---------------------------------------------------------------------------
Section "-PostInstall"
  ${DisableX64FSRedirection}

  DetailPrint "正在注册 Windows TSF 文本服务..."
  nsExec::ExecToStack '"$SYSDIR\regsvr32.exe" /s "$INSTDIR\azpinyin_tsf.dll"'
  Pop $0
  Pop $1
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION|MB_OK "注册 Windows TSF 输入法组件返回错误码 $0，请确认以管理员身份运行安装程序。"
  ${EndIf}

  ; 生成标准卸载程序并登记到「设置 → 应用 → 已安装的应用」
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0

  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKLM "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\azpinyin-settings.exe,0"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINST_KEY}" "EstimatedSize" $0
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1

  ${EnableX64FSRedirection}

  ; 立即以当前用户身份启动后台输入法引擎
  DetailPrint "正在启动 azpinyin 后台输入法引擎..."
  Call LaunchDaemonAsUser
SectionEnd

; 组件说明文案
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "安装 azpinyin 后台引擎、原生 WebView2 设置中心、Windows TSF 文本服务及现代中文词典（必选）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecUiAccess} "为后台引擎启用 uiAccess=true 并自动签发本机受信任代码签名证书，使候选窗可在 Windows 11 开始菜单搜索框与高权限窗口上方置顶显示（如遇域策略限制会自动回退标准模式）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartup} "通过 Windows 计划任务在用户登录时静默启动后台引擎并在异常退出时自动重启（不受电池供电限制，且 TSF 端自带断连秒级自愈拉起）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "在开始菜单中创建「azpinyin 设置中心」「启动引擎」与「卸载」快捷方式。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; 卸载逻辑
; ---------------------------------------------------------------------------
Section "Uninstall"
  ${DisableX64FSRedirection}

  DetailPrint "正在停止 azpinyin 后台进程..."
  ${If} ${FileExists} "$INSTDIR\azpinyin-settings.exe"
    nsExec::ExecToStack '"$INSTDIR\azpinyin-settings.exe" --setup-stop'
    Pop $0
    Pop $1
  ${EndIf}
  nsExec::ExecToStack 'taskkill /F /IM azpinyin-daemon.exe'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /F /IM azpinyin-settings.exe'
  Pop $0
  Pop $1
  Sleep 250

  DetailPrint "正在注销 Windows TSF 输入法..."
  ${If} ${FileExists} "$INSTDIR\azpinyin_tsf.dll"
    nsExec::ExecToStack '"$SYSDIR\regsvr32.exe" /u /s "$INSTDIR\azpinyin_tsf.dll"'
    Pop $0
    Pop $1
  ${EndIf}
  DeleteRegKey HKLM "SOFTWARE\Classes\CLSID\${TSF_CLSID}"
  DeleteRegKey HKLM "SOFTWARE\Microsoft\CTF\TIP\${TSF_CLSID}"

  DetailPrint "正在清理本机代码签名证书..."
  ${If} ${FileExists} "$INSTDIR\azpinyin-settings.exe"
    nsExec::ExecToStack '"$INSTDIR\azpinyin-settings.exe" --setup-cleanup-certs'
    Pop $0
    Pop $1
  ${EndIf}

  ; 移除计划任务、开机自启、开始菜单快捷方式与控制面板卸载项
  nsExec::ExecToStack '"$SYSDIR\schtasks.exe" /Delete /TN "\azpinyin\AzPinyinDaemon" /F'
  Pop $0
  Pop $1
  DeleteRegValue HKLM "${RUN_KEY}" "azpinyin"
  DeleteRegValue HKCU "${RUN_KEY}" "azpinyin"
  DeleteRegKey HKLM "${UNINST_KEY}"

  SetShellVarContext all
  Delete "$SMPROGRAMS\azpinyin\azpinyin 设置中心.lnk"
  Delete "$SMPROGRAMS\azpinyin\启动 azpinyin 输入法引擎.lnk"
  Delete "$SMPROGRAMS\azpinyin\卸载 azpinyin.lnk"
  RMDir "$SMPROGRAMS\azpinyin"
  SetShellVarContext current

  ; 删除程序文件与词典（若 DLL 正被其他运行中软件占用，自动登记重启删除）
  Delete /REBOOTOK "$INSTDIR\azpinyin_tsf.dll"
  Delete /REBOOTOK "$INSTDIR\azpinyin-daemon.exe"
  Delete /REBOOTOK "$INSTDIR\azpinyin-settings.exe"
  Delete /REBOOTOK "$INSTDIR\LICENSE"
  Delete /REBOOTOK "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete /REBOOTOK "$INSTDIR\Uninstall.exe"
  Delete /REBOOTOK "$INSTDIR\*.old.*"
  Delete /REBOOTOK "$INSTDIR\data\azpinyin.azdict"
  Delete /REBOOTOK "$INSTDIR\data\raw\*.gram"
  RMDir /REBOOTOK "$INSTDIR\data\raw"
  RMDir /REBOOTOK "$INSTDIR\data"
  RMDir /REBOOTOK "$INSTDIR"

  ${If} $PurgeUserData == "1"
    DetailPrint "正在删除个人配置与自学习词库..."
    RMDir /r "$APPDATA\azpinyin"
  ${EndIf}

  ${EnableX64FSRedirection}
SectionEnd
