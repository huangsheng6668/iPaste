; iPaste Native GPUI Windows NSIS Installer
; 兼容旧 Tauri v1.13.x `tauri-plugin-updater`（installMode = passive，传参 `/P /UPDATE`）
; 以及原生 GPUI 更新器（传参 `/P /UPDATE` 或 `/S`），无缝覆写 `$LOCALAPPDATA\iPaste\iPaste.exe` 并保留用户数据。

Unicode True
RequestExecutionLevel user

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef VERSION
  !define VERSION "1.14.2"
!endif
!ifndef GPUI_EXE
  !define GPUI_EXE "target\x86_64-pc-windows-msvc\release\ipaste-gpui.exe"
!endif
!ifndef ICON_ICO
  !define ICON_ICO "src-tauri\icons\icon.ico"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "dist\release\iPaste_${VERSION}_x64-setup.exe"
!endif

Name "iPaste ${VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\iPaste"
InstallDirRegKey HKCU "Software\iPaste" "InstallDir"
BrandingText "iPaste ${VERSION}"

!define MUI_ICON "${ICON_ICO}"
!define MUI_UNICON "${ICON_ICO}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\iPaste.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Var IsUpdateMode

Function .onInit
  ; 沿用旧 Tauri 版安装目录：其 NSIS 安装器把目录记在 HKCU\Software\ipaste\iPaste（默认值）。
  ; 只认上面的 InstallDirRegKey 会把更新装到别处——旧版原地保留、开机自启仍拉起旧版，
  ; 表现为"应用内更新后每次重启又提示更新"。
  ; 只在安装目录仍是「已记录的目录或默认目录」时沿用，显式传入的 /D= 不会被覆盖。
  ReadRegStr $R1 HKCU "Software\iPaste" "InstallDir"
  ${If} $INSTDIR == $R1
  ${OrIf} $INSTDIR == "$LOCALAPPDATA\iPaste"
    ReadRegStr $R0 HKCU "Software\ipaste\iPaste" ""
    ${If} $R0 != ""
    ${AndIf} ${FileExists} "$R0\iPaste.exe"
      StrCpy $INSTDIR $R0
    ${EndIf}
  ${EndIf}

  StrCpy $IsUpdateMode "0"
  ${GetParameters} $R0
  ${GetOptions} $R0 "/P" $R1
  ${IfNot} ${Errors}
    StrCpy $IsUpdateMode "1"
    SetSilent silent
  ${EndIf}
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $IsUpdateMode "1"
    SetSilent silent
  ${EndIf}
  ${If} ${Silent}
    StrCpy $IsUpdateMode "1"
  ${EndIf}
FunctionEnd

Section "Install"
  ; 升级覆盖前先温和关闭旧版进程，释放 iPaste.exe / ipaste-gpui.exe / mocr_engine.exe 文件句柄
  nsExec::ExecToStack 'taskkill /IM iPaste.exe /F'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /IM ipaste-gpui.exe /F'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /IM mocr_engine.exe /F'
  Pop $0
  Pop $1
  Sleep 700

  SetOutPath "$INSTDIR"

  ; 旧进程可能还没完全退出（杀毒软件扫描、关闭较慢）。静默模式下 File 遇到被占用的
  ; 目标会直接跳过且不报错，随后启动的还是旧版本——表现为「更新后又提示更新」。
  ; 所以先把程序解压到临时名，确认旧文件可替换后再改名到位；替换不了就中止，
  ; 不去启动旧版本。
  File "/oname=iPaste.exe.new" "${GPUI_EXE}"
  StrCpy $R2 "0"
  replace_loop:
    ClearErrors
    Delete "$INSTDIR\iPaste.exe"
    Rename "$INSTDIR\iPaste.exe.new" "$INSTDIR\iPaste.exe"
    IfErrors 0 replace_done
    IntOp $R2 $R2 + 1
    ${If} $R2 < 10
      Sleep 500
      Goto replace_loop
    ${EndIf}
    Delete "$INSTDIR\iPaste.exe.new"
    SetErrorLevel 2
    Abort "iPaste is still running. Quit it and try again."
  replace_done:

  File "/oname=icon.ico" "${ICON_ICO}"
!ifdef MOCR_EXE
  File "/oname=mocr_engine.exe" "${MOCR_EXE}"
!endif

  ; 确保生产用户数据目录存在（全新安装自动创建，旧版升级完整保留原有 SQLite 与图片目录）
  CreateDirectory "$APPDATA\com.ipaste.desktop"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\iPaste" "InstallDir" "$INSTDIR"
  ; 与 .onInit 的目录沿用成对：本安装器装到哪儿，旧键就指向哪儿
  WriteRegStr HKCU "Software\ipaste\iPaste" "" "$INSTDIR"
  WriteRegStr HKCU "Software\iPaste" "Version" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "DisplayName" "iPaste"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "Publisher" "iPaste"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste" "NoRepair" 1

  CreateDirectory "$SMPROGRAMS\iPaste"
  CreateShortcut "$SMPROGRAMS\iPaste\iPaste.lnk" "$INSTDIR\iPaste.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$SMPROGRAMS\iPaste\Uninstall iPaste.lnk" "$INSTDIR\uninstall.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$DESKTOP\iPaste.lnk" "$INSTDIR\iPaste.exe" "" "$INSTDIR\icon.ico" 0

  ; 静默/应用内被动升级结束后自动拉起新版 iPaste
  ${If} $IsUpdateMode == "1"
    Exec '"$INSTDIR\iPaste.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  nsExec::ExecToStack 'taskkill /IM iPaste.exe /F'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /IM ipaste-gpui.exe /F'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /IM mocr_engine.exe /F'
  Pop $0
  Pop $1
  Sleep 500

  Delete "$DESKTOP\iPaste.lnk"
  Delete "$SMPROGRAMS\iPaste\iPaste.lnk"
  Delete "$SMPROGRAMS\iPaste\Uninstall iPaste.lnk"
  RMDir "$SMPROGRAMS\iPaste"

  Delete "$INSTDIR\iPaste.exe"
  Delete "$INSTDIR\mocr_engine.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\iPaste"
  ; 注册表键名不分大小写，Software\ipaste\iPaste 是 Software\iPaste 的子键：
  ; 整键删除会连带删掉别处并排安装的旧版所依赖的信息，所以只删自己的值。
  DeleteRegValue HKCU "Software\iPaste" "InstallDir"
  DeleteRegValue HKCU "Software\iPaste" "Version"
  ReadRegStr $R0 HKCU "Software\ipaste\iPaste" ""
  ${If} $R0 == "$INSTDIR"
    DeleteRegKey HKCU "Software\ipaste\iPaste"
  ${EndIf}
  DeleteRegKey /ifempty HKCU "Software\iPaste"
SectionEnd
