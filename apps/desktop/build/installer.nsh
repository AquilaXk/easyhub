!define LEGACY_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\5343bdcc-87a7-52f8-80e7-87b62e476a38"
!define LEGACY_EXE "$PROGRAMFILES64\EasyHub\EasyHub.exe"

!include "LogicLib.nsh"

!ifndef BUILD_UNINSTALLER
  Var EasyHubProgressParent
  Var EasyHubProgressStock
  Var EasyHubProgressBar
  Var EasyHubProgressDisplay
!endif

!macro abortLegacyMigration message
  MessageBox MB_OK|MB_ICONSTOP "${message}$\r$\n$\r$\nThe new per-user EasyHub was not installed. Your .easyhub data was not changed."
  Abort
!macroend

!macro customInit
  SetRegView 64
  ReadRegStr $R0 HKLM "${LEGACY_UNINSTALL_KEY}" "UninstallString"
  IfFileExists "${LEGACY_EXE}" 0 legacyExeMissing
    StrCmp $R0 "" 0 legacyDetected
    !insertmacro abortLegacyMigration "The legacy Program Files EasyHub exists, but its official HKLM uninstaller is missing."

  legacyExeMissing:
    StrCmp $R0 "" legacyMigrationDone
    !insertmacro abortLegacyMigration "The legacy EasyHub HKLM uninstall entry exists, but C:\Program Files\EasyHub\EasyHub.exe is missing."

  legacyDetected:
    ${StdUtils.TestParameter} $R1 "acceptLegacyMigration"
    StrCmp $R1 "true" legacyMigrationAccepted
    IfSilent legacyMigrationCancelled
    MessageBox MB_YESNO|MB_ICONEXCLAMATION \
      "An older all-users EasyHub is installed in C:\Program Files\EasyHub.$\r$\n$\r$\nSetup must request administrator permission, close only that legacy EasyHub process, and run its official uninstaller before installing the new per-user app.$\r$\n$\r$\nYour .easyhub settings, authentication, and sessions will be preserved.$\r$\n$\r$\nContinue?" \
      IDYES legacyMigrationAccepted IDNO legacyMigrationCancelled

  legacyMigrationCancelled:
    !insertmacro abortLegacyMigration "Legacy EasyHub migration was cancelled or was not explicitly accepted."

  legacyMigrationAccepted:
    InitPluginsDir
    File /oname=$PLUGINSDIR\migrate-legacy.ps1 "${BUILD_RESOURCES_DIR}\migrate-legacy.ps1"
    File /oname=$PLUGINSDIR\elevate.exe "${NSISDIR}\elevate.exe"
    Delete "$TEMP\EasyHubMigration.log"
    nsExec::ExecToStack /TIMEOUT=600000 '"$PLUGINSDIR\elevate.exe" -wait "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\migrate-legacy.ps1" -LogPath "$TEMP\EasyHubMigration.log"'
    Pop $R2
    Pop $R3
    StrCmp $R2 "0" legacyVerify
    !insertmacro abortLegacyMigration "Administrator approval was cancelled or legacy EasyHub migration failed (exit $R2). Details: $TEMP\EasyHubMigration.log"

  legacyVerify:
    ReadRegStr $R0 HKLM "${LEGACY_UNINSTALL_KEY}" "UninstallString"
    StrCmp $R0 "" 0 legacyVerificationFailed
    IfFileExists "$PROGRAMFILES64\EasyHub\*.*" legacyVerificationFailed
    IfFileExists "C:\Users\Public\Desktop\EasyHub.lnk" legacyVerificationFailed
    IfFileExists "C:\ProgramData\Microsoft\Windows\Start Menu\Programs\EasyHub.lnk" legacyVerificationFailed
    Goto legacyMigrationDone

  legacyVerificationFailed:
    !insertmacro abortLegacyMigration "Legacy EasyHub removal could not be verified. Protected files or its HKLM uninstall entry remain. Details: $TEMP\EasyHubMigration.log"

  legacyMigrationDone:
!macroend

# electron-builder includes this file into the generated NSIS script BEFORE
# installer.nsi, so the define below applies to oneClick.nsh's
# MUI_PAGE_INSTFILES insertion.
#
# electron-builder resizes the one-click dialog and creates SpiderBanner's
# progress 1001 only after the MUI page-show hook. The hidden driver waits for
# that final control, copies its exact rectangle, clips the stock bars, and
# advances the installer-owned replacement monotonically. The driver creates
# no HWND at all, so there is no overlay form, focus transfer, or window jump.
!ifndef BUILD_UNINSTALLER
  Function EasyHubInstFilesPre
    Push $0
    # SpiderBanner force-shows the shell while resizing 585x362 -> 387x156 and
    # recentring it. Layer alpha survives those ShowWindow calls, so keep the
    # transition fully transparent until the driver reveals the final bounds.
    System::Call 'user32::GetWindowLongW(p $HWNDPARENT, i -20) i.r0'
    IntOp $0 $0 | 0x00080000
    System::Call 'user32::SetWindowLongW(p $HWNDPARENT, i -20, i r0)'
    System::Call 'user32::SetLayeredWindowAttributes(p $HWNDPARENT, i 0, i 0, i 2)'
    ShowWindow $HWNDPARENT 0
    Pop $0
  FunctionEnd

  Function EasyHubInstFilesShow
    Push $0
    Push $1
    Push $2
    Push $3
    Push $4
    Push $5
    Push $6
    Push $7

    StrCpy $EasyHubProgressParent $HWNDPARENT
    FindWindow $0 "#32770" "" $HWNDPARENT
    GetDlgItem $EasyHubProgressStock $0 1004
    StrCpy $EasyHubProgressBar 0
    StrCmp $EasyHubProgressStock 0 progressShowDone

    # Create the replacement hidden. The driver shows it only after final
    # progress 1001 exists and the installer has reached its stable bounds.
    System::Call '*(i 0, i 0, i 0, i 0) p.r3'
    StrCmp $3 0 progressShowDone
    System::Call 'user32::GetWindowRect(p $EasyHubProgressStock, p r3) i.r4'
    StrCmp $4 0 progressShowFreeRect
    System::Call 'user32::MapWindowPoints(p 0, p $EasyHubProgressParent, p r3, i 2)'
    System::Call '*$3(i .r4, i .r5, i .r6, i .r7)'
    IntOp $6 $6 - $4
    IntOp $7 $7 - $5
    # WS_CHILD | PBS_SMOOTH, deliberately without WS_VISIBLE.
    System::Call 'user32::CreateWindowExW(i 0, w "msctls_progress32", w "", i 0x40000001, i r4, i r5, i r6, i r7, p $EasyHubProgressParent, p 0, p 0, p 0) p.r2'
    StrCpy $EasyHubProgressBar $2

  progressShowFreeRect:
    System::Free $3
    StrCmp $EasyHubProgressBar 0 progressShowDone
    SendMessage $EasyHubProgressBar 0x0406 0 1000
    SendMessage $EasyHubProgressBar 0x0402 0 0
    # Hide the old MUI bar before it can paint. The later-created 1001 bar is
    # replaced atomically by the driver at its own final coordinates.
    System::Call 'user32::SetWindowPos(p $EasyHubProgressStock, p 0, i -32000, i -32000, i 0, i 0, i 0x0015)'
    StrCpy $EasyHubProgressDisplay 0
    InitPluginsDir
    File /oname=$PLUGINSDIR\progress-driver.ps1 "${BUILD_RESOURCES_DIR}\progress-driver.ps1"
    File /oname=$PLUGINSDIR\progress-driver.vbs "${BUILD_RESOURCES_DIR}\progress-driver.vbs"
    # wscript (GUI subsystem) launches PowerShell hidden: Exec'ing the console
    # binary directly flashed a console window before the dialog revealed.
    Exec '"$SYSDIR\wscript.exe" //B //Nologo "$PLUGINSDIR\progress-driver.vbs" "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" "$PLUGINSDIR\progress-driver.ps1" "$EasyHubProgressParent" "$EasyHubProgressStock" "$EasyHubProgressBar"'

  progressShowDone:
    Pop $7
    Pop $6
    Pop $5
    Pop $4
    Pop $3
    Pop $2
    Pop $1
    Pop $0
  FunctionEnd

  Function EasyHubProgressComplete
    Push $0
    System::Call 'user32::IsWindow(p $EasyHubProgressBar) i.r0'
    StrCmp $0 0 progressCompleteDone

    # Stop the hidden driver, read its last displayed value, and continue from
    # there to 100%. This prevents completion itself from causing a reset.
    System::Call 'user32::SetPropW(p $EasyHubProgressBar, w "EasyHubProgressComplete", p 1)'
    Sleep 80
    SendMessage $EasyHubProgressBar 0x0408 0 0 $EasyHubProgressDisplay
  progressCompleteStep:
    IntOp $EasyHubProgressDisplay $EasyHubProgressDisplay + 4
    ${If} $EasyHubProgressDisplay > 1000
      StrCpy $EasyHubProgressDisplay 1000
    ${EndIf}
    SendMessage $EasyHubProgressBar 0x0402 $EasyHubProgressDisplay 0
    Sleep 8
    ${If} $EasyHubProgressDisplay < 1000
      Goto progressCompleteStep
    ${EndIf}
    Sleep 120

  progressCompleteDone:
    Pop $0
  FunctionEnd

  !macro customInstall
    Call EasyHubProgressComplete
  !macroend

  !define MUI_PAGE_CUSTOMFUNCTION_PRE EasyHubInstFilesPre
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW EasyHubInstFilesShow
!endif

# EasyHub secure-desktop helper (native/easyhub-secure-desktop): a LocalSystem
# service installed on demand, when the paired phone asks for it (never by this
# installer). Uninstalling the app removes it with the helper's own elevated
# `uninstall` - one UAC prompt, and only when `check` reports something of this
# user's is installed (exit 1 = no registration and no state left; exit 4 =
# another Windows account's install, which this uninstall leaves alone).
#
# Three cases must be told apart:
#  - An update/reinstall runs the previous uninstaller with --updated: the
#    service must survive, so ${isUpdated} skips the removal entirely.
#  - An interactive one-click uninstall runs its section internally silent after
#    the user confirmed in un.onInit: that IS a real uninstall and must offer
#    the elevated removal, so this does not test ${Silent}.
#  - An unattended `uninstaller /S` has nobody to approve a UAC prompt: it must
#    never prompt. customUnInit (below) records that case from the raw command
#    line so it can be told apart from one-click's internal silence; here the
#    privileged removal is logged as deferred and the service is left in place.
# A declined prompt is only logged; the app files are still removed.
# Declared only in the uninstaller pass: the installer pass never references
# it, and makensis treats the unused variable warning (6001) as an error.
!ifdef BUILD_UNINSTALLER
Var EasyHubSecureDesktopUnattended
!endif

!macro customUnInit
  StrCpy $EasyHubSecureDesktopUnattended "0"
  ${GetParameters} $R8
  ${GetOptions} $R8 "/S" $R9
  ${IfNot} ${Errors}
    # /S on the command line = unattended; one-click's internal silence does
    # not carry it, so this distinguishes the two.
    StrCpy $EasyHubSecureDesktopUnattended "1"
  ${EndIf}
!macroend

!macro customUnInstall
  Push $0
  Push $1
  Push $2
  ${If} ${isUpdated}
    # Update or reinstall: keep the service.
  ${ElseIf} $EasyHubSecureDesktopUnattended == "1"
    # The service keeps its own protected copy and an Apps & Features entry
    # ("EasyHub 원격 접근"; installs before it named the same entry "EasyHub Secure
    # Desktop Helper" until their next update) whose uninstall asks for
    # elevation only when someone chooses it there.
    DetailPrint "EasyHub secure desktop helper: privileged removal deferred (unattended /S uninstall); remove it from Settings > Apps > EasyHub 원격 접근"
  ${ElseIf} ${FileExists} "$INSTDIR\resources\native-tools\easyhub-secure-desktop.exe"
    nsExec::Exec '"$INSTDIR\resources\native-tools\easyhub-secure-desktop.exe" check'
    Pop $0
    ${If} $0 == 1
      # Nothing installed.
    ${ElseIf} $0 == 4
      # Another Windows account's install: this user's uninstall never removes it.
      DetailPrint "EasyHub secure desktop helper: left in place (installed for another Windows account)"
    ${Else}
      ${StdUtils.ExecShellWaitEx} $1 $2 "$INSTDIR\resources\native-tools\easyhub-secure-desktop.exe" "runas" "uninstall"
      ${If} $1 == "ok"
        ${StdUtils.WaitForProcEx} $2 $2
        DetailPrint "EasyHub secure desktop helper uninstall exited with $2"
      ${Else}
        DetailPrint "EasyHub secure desktop helper uninstall was not run ($1 $2)"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $2
  Pop $1
  Pop $0
!macroend
