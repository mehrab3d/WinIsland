Unicode True
RequestExecutionLevel user
Name "WinIsland"
OutFile "WinIsland-Setup.exe"
Icon "assets\WinIsland-Setup.ico"
UninstallIcon "assets\WinIsland-Setup.ico"
InstallDir "$LOCALAPPDATA\Programs\WinIsland"
ShowInstDetails nevershow
ShowUninstDetails nevershow
SetCompressor /SOLID lzma
!ifndef VERSION
    !error "Build with tools\release.ps1 to supply the version from Cargo.toml"
!endif
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "WinIsland"
VIAddVersionKey "FileDescription" "WinIsland Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "WinIsland"
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

!macro CheckRunning
    retry:
    FindWindow $0 "WinIsland.LocalSend.Overlay.v1"
    StrCmp $0 0 +2
    Goto busy
    FindWindow $0 "WinIsland.Companion.Overlay.v1"
    StrCmp $0 0 done
    busy:
    MessageBox MB_RETRYCANCEL|MB_ICONINFORMATION "Quit WinIsland from its system tray menu, then click Retry." /SD IDCANCEL IDRETRY retry
    SetErrorLevel 1
    Abort
    done:
!macroend
Function .onInit
    !insertmacro CheckRunning
FunctionEnd
Function un.onInit
    !insertmacro CheckRunning
FunctionEnd

Section
    SetShellVarContext current
    SetOutPath "$INSTDIR"
    File "/oname=WinIsland.exe" "target\release\winisland.exe"
    File "/oname=WinIsland.ico" "assets\WinIsland-Setup.ico"
    File "Pair phone.cmd"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    CreateShortcut "$SMPROGRAMS\WinIsland.lnk" "$INSTDIR\WinIsland.exe" "" "$INSTDIR\WinIsland.ico" 0
    CreateShortcut "$SMPROGRAMS\WinIsland - Pair phone.lnk" "$INSTDIR\WinIsland.exe" "--pair" "$INSTDIR\WinIsland.ico" 0
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\WinIsland" "DisplayName" "WinIsland"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\WinIsland" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\WinIsland" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\WinIsland" "DisplayIcon" "$INSTDIR\WinIsland.ico"
    ; Preserve an existing login preference when moving from a portable build.
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinIslandLocalSend"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinIslandLocalSend"
    StrCmp $0 "" 0 +2
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinIslandCompanion"
    StrCmp $0 "" +2
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinIslandCompanion" '"$INSTDIR\WinIsland.exe" --background --login'
    ExecWait '"$INSTDIR\WinIsland.exe" --sync-login'
    IfSilent +2
    Exec '"$INSTDIR\WinIsland.exe"'
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    ExecWait '"$INSTDIR\WinIsland.exe" --remove-login'
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinIslandCompanion"
    StrCmp $0 '"$INSTDIR\WinIsland.exe" --background --login' 0 +2
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinIslandCompanion"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\WinIsland"
    Delete "$SMPROGRAMS\WinIsland.lnk"
    Delete "$SMPROGRAMS\WinIsland - Pair phone.lnk"
    Delete "$INSTDIR\WinIsland.exe"
    Delete "$INSTDIR\Pair phone.cmd"
    Delete "$INSTDIR\WinIsland.ico"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
SectionEnd
