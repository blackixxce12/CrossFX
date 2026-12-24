; CrossFX as a setup program (Inno Setup 6), in English and Russian.
;
; Built by packaging\windows\build-windows.ps1, never by hand: the script stages the files and
; passes what changes between builds on ISCC's command line, so that this file names no version
; and no path of the build machine:
;
;   /DAppVersion=<v>          Cargo.toml's [workspace.package] version, as the program reports it
;   /DAppVersionNumeric=<v>   the same as four numbers, for the setup's own version information
;   /DStageDir=<dir>          the staged tree: crossfx.exe, README.txt, the licences, presets\ —
;                             the tree the .msi and the .zip pack as well, so never the driver
;                             helper and never drivers\ (refused below)
;   /DHelperFile=<file>       crossfx-driver-setup.exe, the driver helper: in every setup program,
;                             with the driver or without it, never in the .zip (driver design
;                             rev 3, D2, section 3.1)
;   /DApoDllFile=<file>       crossfx_apo.dll, the render APO: packed as crossfx_apo.dll.new in
;                             every x64 edition installer (R4-D43), never in the .zip or on ARM64
;   /DApoHelperFile=<file>    crossfx-apo-setup.exe, the APO helper: in every x64 edition installer,
;                             never in the .zip or on ARM64
;   /DDriverStageDir=<dir>    only in a build with the driver (manifest.toml's bundle = true, or
;                             CI's opt-in): the driver tree staged apart from StageDir,
;                             <dir>\drivers\fxvad\{LICENSE,license.rtf,NOTICE.txt} and
;                             <dir>\drivers\fxvad\x64\{fxvad.inf,fxvad.sys,fxvadntamd64.cat},
;                             the INF with the CRLF line ends its catalog signs (D27). Without it
;                             the setup carries no driver byte, no task and no driver page.
;   /DCiServerDriverTest=1    a CI-only build, never uploaded: the driver is offered on Windows
;                             Server too, where it cannot load, to test the rollback there; and
;                             two switches on the setup's own command line, which no published
;                             build has (driver-legs.ps1): /CIFORCEELEVATEDPLAN=1 takes the plan
;                             run as the original user for one that did not start, so that the
;                             elevated fallback RunPlanElevated runs on the runner, and
;                             /CIHELPERNOTSTART=1 names a helper that is not there, so that the
;                             step that records a helper's failure runs (R2)
;   /DUpgradeTestBuild=1      the driver gate's second build of the same commit for T-M10, never
;                             published: AppVersion is the gate build's with the patch number one
;                             higher and the suffix -upgradetest (build-windows.ps1 -UpgradeStamp),
;                             and the version information says so (T-B4); nothing else differs
;   /DCrashTestBuild=1       the crash-test setup program for the driver gate's step T-M8a (driver
;                             design section 4.8), never published: AppVersion has the suffix
;                             -crashtest and crossfx.exe was built with the cargo feature crash-test
;                             (build-windows.ps1 -CrashTest), and the version information says so
;                             (T-B4); nothing else differs
;   /DIconFile=<file>         assets\windows\crossfx.ico
;   /DOutputDir=<dir> /DOutputBaseFilename=<name>
;   /DOutputManifestFile=<file>  where ISCC lists the files it compiled in, which the build
;                             holds to the stage (T-B2); a path outside OutputDir
;
; Its identity is its own, never the original's: FxSound LLC's FxSound may be installed and
; running beside it. Another AppId, name, publisher, folder and Start menu entry. A build with the
; driver offers FxSound LLC's FxSound Audio Enhancer driver, unmodified, as the task "fxvad"
; (driver design rev 3, section 3.4; rev 2, sections 3.4.1-3.4.6): ticked in the wizard, installed
; by a silent install only with /MERGETASKS="fxvad", never offered while the original FxSound is
; installed, and installed and removed only by the helper, never by this script itself. Without
; the driver, CrossFX plays through VB-CABLE, another virtual cable or the original FxSound's
; driver.

#if Ver < EncodeVer(6, 3, 0)
  #error Inno Setup 6.3 or later is needed (x64compatible)
#endif
#ifndef AppVersion
  #error AppVersion is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef AppVersionNumeric
  #error AppVersionNumeric is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef StageDir
  #error StageDir is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef IconFile
  #error IconFile is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef OutputDir
  #error OutputDir is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef OutputBaseFilename
  #error OutputBaseFilename is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef HelperFile
  #error HelperFile is not defined: build with packaging\windows\build-windows.ps1
#endif
#if !FileExists(HelperFile)
  #error HelperFile does not name a file
#endif
#ifndef ApoDllFile
  #error ApoDllFile is not defined: build with packaging\windows\build-windows.ps1
#endif
#ifndef ApoHelperFile
  #error ApoHelperFile is not defined: build with packaging\windows\build-windows.ps1
#endif
#if !FileExists(ApoDllFile)
  #error ApoDllFile does not name a file
#endif
#if !FileExists(ApoHelperFile)
  #error ApoHelperFile does not name a file
#endif
; The helpers' SHA-256 as they are packed: the wizard runs a copy it extracts into {tmp} elevated
; only when that copy still has these bytes (RunPlanElevated).
#define HelperSha256 GetSHA256OfFile(HelperFile)
#define ApoHelperSha256 GetSHA256OfFile(ApoHelperFile)
; The stage is packed by one wildcard here, by the .msi and by the .zip, which carries neither the
; helper nor the driver (section 3.1): both are named below, from places of their own.
#if FileExists(StageDir + "\crossfx-driver-setup.exe")
  #error The stage holds crossfx-driver-setup.exe: the helper is passed as HelperFile, never staged
#endif
#if FileExists(StageDir + "\crossfx_apo.dll") || FileExists(StageDir + "\crossfx_apo.dll.new") || FileExists(StageDir + "\crossfx-apo-setup.exe")
  #error The stage holds an APO file: the APO files are passed as ApoDllFile and ApoHelperFile, never staged
#endif
#if DirExists(StageDir + "\drivers")
  #error The stage holds drivers\: the driver tree is staged apart and passed as DriverStageDir
#endif

; The driver (FxSound LLC's, unmodified) only when its tree is given: Fxvad is defined, and
; FxvadBundled, the value the app reads (HKLM\SOFTWARE\CrossFX, D18), says so.
#ifdef DriverStageDir
  #define Fxvad
  #define FxvadDir DriverStageDir + "\drivers\fxvad"
  #if !FileExists(FxvadDir + "\x64\fxvad.inf") || !FileExists(FxvadDir + "\x64\fxvad.sys") || !FileExists(FxvadDir + "\x64\fxvadntamd64.cat")
    #error DriverStageDir lacks drivers\fxvad\x64\fxvad.inf, fxvad.sys or fxvadntamd64.cat
  #endif
  #if !FileExists(FxvadDir + "\LICENSE") || !FileExists(FxvadDir + "\license.rtf") || !FileExists(FxvadDir + "\NOTICE.txt")
    #error DriverStageDir lacks drivers\fxvad\LICENSE, license.rtf or NOTICE.txt
  #endif
  #define FxvadBundled "1"
#else
  #define FxvadBundled "0"
#endif
; The driver's source as FxSound LLC publishes it, for the driver page (design section 12.4):
; packaging\windows\fxvad\manifest.toml's [source] tag and the first eight digits of its commit,
; which crates/crossfx-core/tests/fxvad_manifest.rs holds these two to.
#define FxvadSourceTag "v14.1.0.0"
#define FxvadSourceCommit "2771cd28"

#define AppName "CrossFX"
; CrossFX's folder under Program Files and under %LOCALAPPDATA%: the program's DIR_NAME
; (crates/crossfx-core/src/identity.rs).
#define AppDirName "CrossFX"
#define AppPublisher "CrossFX contributors"
#define AppURL "https://github.com/blackixxce12/CrossFX"
#define AppExeName "crossfx.exe"
; The value CrossFX's "Launch on system startup" writes under
; HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
#define AutostartValue "CrossFX"
; The AppUserModelID CrossFX's notifications are shown under, which it registers under
; HKCU\Software\Classes\AppUserModelId before the first one, and their icon, which it writes into
; a folder of its own in %LOCALAPPDATA% (crates/crossfx-app/src/win/toast.rs).
#define AppUserModelId "io.github.blackixxce12.CrossFX"
#define NotificationIcon "notification.png"

; Every file this version ships in the folders CurStepChanged below cleans up after an upgrade, as
; "|COPYING.rnnoise|...|presets\Factsoft\1.fac|...|": read from the staged tree as the script is
; compiled, the tree [Files] packs, so that the list and the package cannot disagree. The four
; folders here and there are the same four.
#define Shipped "|"
#define ShippedIn ""
#define FindHandle
#define FindResult
#sub AddShipped
  #expr Shipped = Shipped + ShippedIn + FindGetFileName(FindHandle) + "|"
#endsub
#sub ListShipped
  #for {FindHandle = FindResult = FindFirst(StageDir + "\" + ShippedIn + "*", 0); FindResult; FindResult = FindNext(FindHandle)} AddShipped
  #if FindHandle
    #expr FindClose(FindHandle)
  #endif
#endsub
#expr ShippedIn = "", ListShipped
#expr ShippedIn = "presets\Factsoft\", ListShipped
#expr ShippedIn = "presets\BonusPresets\", ListShipped
#expr ShippedIn = "presets\Input\", ListShipped

[Setup]
; Fixed for good: it is how a later setup finds this installation to replace it, and how
; Apps and Features keys it (the double brace is a literal one).
AppId={{50CFC36F-E858-4CEB-832E-3ED2BC72D008}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
VersionInfoVersion={#AppVersionNumeric}
VersionInfoProductVersion={#AppVersionNumeric}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoCompany={#AppPublisher}
VersionInfoProductName={#AppName}
#ifdef CiServerDriverTest
; Read back from the built file by build-windows.ps1 (T-B4): the published setup never says this.
VersionInfoDescription={#AppName} Setup (CI-only server test build, never published)
#elif defined(UpgradeTestBuild)
VersionInfoDescription={#AppName} Setup (gate upgrade test, never published)
#elif defined(CrashTestBuild)
VersionInfoDescription={#AppName} Setup (crash-test build, never published)
#else
VersionInfoDescription={#AppName} Setup
#endif
#ifdef Fxvad
VersionInfoCopyright=Copyright (C) CrossFX contributors, portions (C) FxSound LLC. GNU AGPL v3 or later; includes FxSound LLC's driver under its own licences.
#else
VersionInfoCopyright=Copyright (C) CrossFX contributors, portions (C) FxSound LLC. GNU AGPL v3 or later.
#endif
; Per-machine, like the .msi: one copy for every user, under Program Files, and the uninstaller
; needs the same rights.
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 version 1703 (build 15063) or later: crossfx.exe imports functions 1607 brought, and
; its manifest and tray thread ask for the per-monitor v2 DPI awareness 1703 brought. The .msi's
; launch condition says the same.
MinVersion=10.0.15063
DefaultDirName={autopf}\{#AppDirName}
; Program Files and nowhere else, so no page to choose another folder on, and PrepareToInstall
; below refuses one given as /DIR=.
DisableDirPage=yes
; The Start menu shortcut goes straight into the program list, not into a folder of its own.
DisableProgramGroupPage=yes
; No task is taken over from the installation before: Inno would tick "autostart" again on every
; upgrade, silent ones too, after the user has switched the automatic start off in CrossFX, and put
; back a desktop shortcut the user has deleted. The two choices that are kept, the Start menu
; shortcut and the driver, are kept by this script (RegisterPreviousData, SetTaskDefaults).
UsePreviousTasks=no
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExeName}
LicenseFile={#StageDir}\LICENSE
SetupIconFile={#IconFile}
WizardStyle=modern
; Higher than the style's own 120: the tasks page holds the driver and the APO with their texts.
WizardSizePercent=120,140
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
#ifdef OutputManifestFile
; The list of the files compiled into the setup, which build-windows.ps1 holds to the stage (T-B2,
; T-B4, T-B7): a full path outside OutputDir, so that it is never uploaded with the setup.
OutputManifestFile={#OutputManifestFile}
#endif
Compression=lzma2/max
SolidCompression=yes
; A running CrossFX holds crossfx.exe open; offer to close it rather than fail or ask for a reboot.
; It is not restarted afterwards: the last page offers to start the new one. This is Setup's only;
; the uninstaller closes it in CurUninstallStepChanged below.
CloseApplications=yes
RestartApplications=no
; The language Windows displays in, when it is one of the two, without asking.
ShowLanguageDialog=auto
; A log in %TEMP% (Setup Log <date> #<n>.txt) always, without /LOG: the driver helper's lines go
; into it (rev 2 section 3.2.1, "Logs"), and its failure texts point there.
SetupLogging=yes
; The same for the uninstaller started from the list of installed apps (rev 2 section 3.4.3, item
; 5): the helper's "remove" and "forget" lines go into its log.
UninstallLogging=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Messages]
#ifdef Fxvad
; The last page. With the driver, the standard text only: the code (DriverOutcome) puts the one
; sentence about the driver step's outcome before "Click Finish" and makes room for it above the
; "Launch" box (design section 3.4; rev 2 section 3.4.2). NoIcons is the same page after an install
; that made no shortcut.
english.FinishedLabel=Setup has finished installing [name] on your computer. The application may be launched by selecting the installed shortcut.
english.FinishedLabelNoIcons=Setup has finished installing [name] on your computer.
russian.FinishedLabel=Программа [name] установлена на ваш компьютер. Программу можно запустить с помощью созданного ярлыка.
russian.FinishedLabelNoIcons=Программа [name] установлена на ваш компьютер.
#else
; The last page, with the one sentence about the device CrossFX plays through after the standard
; text, so that the layout makes room for it above the "Launch" box. NoIcons is the same page
; after an install that made no shortcut. A setup without the driver says nothing of it (D18).
english.FinishedLabel=Setup has finished installing [name] on your computer. The application may be launched by selecting the installed shortcut.%n%nCrossFX needs a virtual playback device, which it does not install: VB-Audio's VB-CABLE (https://vb-audio.com/Cable/) or another virtual cable, or the FxSound Audio Enhancer driver that comes with the original FxSound. While the original FxSound runs, CrossFX leaves the speakers to it.
english.FinishedLabelNoIcons=Setup has finished installing [name] on your computer.%n%nCrossFX needs a virtual playback device, which it does not install: VB-Audio's VB-CABLE (https://vb-audio.com/Cable/) or another virtual cable, or the FxSound Audio Enhancer driver that comes with the original FxSound. While the original FxSound runs, CrossFX leaves the speakers to it.
russian.FinishedLabel=Программа [name] установлена на ваш компьютер. Программу можно запустить с помощью созданного ярлыка.%n%nДля работы CrossFX нужно виртуальное устройство воспроизведения, которое программа не устанавливает сама: VB-CABLE от VB-Audio (https://vb-audio.com/Cable/), другой виртуальный кабель или драйвер FxSound Audio Enhancer из оригинального FxSound. Пока работает оригинальный FxSound, CrossFX уступает ему динамики.
russian.FinishedLabelNoIcons=Программа [name] установлена на ваш компьютер.%n%nДля работы CrossFX нужно виртуальное устройство воспроизведения, которое программа не устанавливает сама: VB-CABLE от VB-Audio (https://vb-audio.com/Cable/), другой виртуальный кабель или драйвер FxSound Audio Enhancer из оригинального FxSound. Пока работает оригинальный FxSound, CrossFX уступает ему динамики.
#endif
#ifdef Fxvad
; The first licence page stays CrossFX's own, the AGPL (A5); with the driver, its label says that
; the setup carries a separate program under its own licences (rev 2 section 3.4.1). The first two
; sentences are Default.isl's and Russian.isl's own LicenseLabel3.
english.LicenseLabel3=Please read the following License Agreement. You must accept the terms of this agreement before continuing with the installation. This setup also contains FxSound LLC's FxSound Audio Enhancer driver, a separate program under its own licences, which a later page shows if you choose to install it.
russian.LicenseLabel3=Пожалуйста, прочтите следующее Лицензионное Соглашение. Вы должны принять условия этого соглашения перед тем, как продолжить. В эту программу установки входит также драйвер FxSound Audio Enhancer от FxSound LLC — отдельная программа со своими лицензиями; если вы решите его установить, их покажет одна из следующих страниц.
#endif

[CustomMessages]
english.InstalledFromMsi=CrossFX is already installed from its .msi package. Uninstall it from the list of installed apps first, or install this version from the .msi as well.
russian.InstalledFromMsi=CrossFX уже установлен из пакета .msi. Сначала удалите его из списка установленных приложений или установите и эту версию из пакета .msi.
english.OnlyProgramFiles=CrossFX can only be installed in %1. Every account on this computer runs it from its folder, and a folder elsewhere may be one that other accounts can change.
russian.OnlyProgramFiles=CrossFX можно установить только в папку %1. Все учётные записи этого компьютера запускают программу из её папки, а папку в другом месте могут изменять и другие учётные записи.
; The setup's own choices on the tasks page ([Tasks]). ShortcutsGroupUpgrade is the same heading
; over an installed CrossFX, where the boxes say what to add and not what is there.
english.ShortcutsGroup=Shortcuts and start-up:
russian.ShortcutsGroup=Ярлыки и автозагрузка:
english.ShortcutsGroupUpgrade=Shortcuts and start-up (an unticked box removes nothing):
russian.ShortcutsGroupUpgrade=Ярлыки и автозагрузка (снятый флажок ничего не удаляет):
english.StartMenuTask=Add CrossFX to the Start menu
russian.StartMenuTask=Добавить CrossFX в меню «Пуск»
english.DesktopTask=Create a desktop shortcut
russian.DesktopTask=Создать ярлык на рабочем столе
english.AutostartTask=Start CrossFX with Windows
russian.AutostartTask=Запускать CrossFX вместе с Windows
; The uninstaller's question before it removes anything (CloseRunningProgram): CloseRunning when
; it is about to close CrossFX in this session, InUseElsewhere when crossfx.exe is in use
; where it cannot close it, either or both, then GoOn.
english.CloseRunning=CrossFX is running and will be closed so that it can be uninstalled. Like Exit in its menu, it first gives the default playback device back.
russian.CloseRunning=Программа CrossFX запущена. Для удаления она будет закрыта — так же, как по команде «Закрыть» в её меню: сначала она вернёт прежнее устройство воспроизведения по умолчанию.
english.InUseElsewhere=CrossFX's program file is in use where this uninstaller cannot close it, by CrossFX in another user's session for example, and may stay until Windows restarts.
russian.InUseElsewhere=Файл программы CrossFX занят там, где программа удаления не может его освободить, — например, копией CrossFX в сеансе другого пользователя — и может остаться до перезагрузки Windows.
english.GoOn=Click OK to go on, or Cancel to keep CrossFX installed.
russian.GoOn=Нажмите «OK», чтобы продолжить, или «Отмена», чтобы не удалять CrossFX.
; The uninstaller's driver step (rev 2 section 3.4.3, rev 3 sections 3.2 and 3.4), in every setup
; program, with the driver or without it (D18): an earlier version may have installed it. The
; question after "remove --dry-run" exit 0 (default Yes) or 4 (default No).
english.FxvadRemoveQuestion=CrossFX's setup installed the FxSound Audio Enhancer driver. Remove it as well? Choose No if another program uses it.
russian.FxvadRemoveQuestion=При установке CrossFX был установлен драйвер FxSound Audio Enhancer. Удалить его вместе с CrossFX? Выберите «Нет», если им пользуется другая программа.
; Exit 9: a program named FxSound.exe runs while the original FxSound is not installed; Retry or
; Ignore (keep the driver).
english.FxvadFxsoundRunning=A program named FxSound.exe is running, but the original FxSound is not installed. Close that program and click Retry to remove the FxSound Audio Enhancer driver that CrossFX's setup installed, or click Ignore to keep the driver.
russian.FxvadFxsoundRunning=Запущена программа FxSound.exe, но оригинальный FxSound не установлен. Закройте эту программу и нажмите «Повторить», чтобы удалить драйвер FxSound Audio Enhancer, установленный программой установки CrossFX, или нажмите «Пропустить», чтобы оставить драйвер.
english.FxvadRetry=&Retry
russian.FxvadRetry=&Повторить
english.FxvadIgnore=&Ignore
russian.FxvadIgnore=&Пропустить
; On the uninstaller's progress form while the helper runs.
english.FxvadRemoving=Removing FxSound LLC's driver...
russian.FxvadRemoving=Удаление драйвера FxSound LLC…
; The last message, when the driver stays. KeptElsewhere: CrossFX runs in another user's session
; (rev 2 section 4.7). KeptForFxsound: exit 3, %1 the device CrossFX created. KeptRunning: exit 9,
; ignored. NotRemoved: the helper did not run or did not finish; ByHand follows it only when the
; original FxSound is not installed, %1 the device CrossFX's record names.
english.FxvadKeptElsewhere=CrossFX is running in another user's session, so the FxSound Audio Enhancer driver that CrossFX's setup installed stays installed. To remove the driver later, install CrossFX again and uninstall it while no one runs CrossFX.
russian.FxvadKeptElsewhere=CrossFX запущен в сеансе другого пользователя, поэтому драйвер FxSound Audio Enhancer, установленный программой установки CrossFX, остаётся в системе. Чтобы удалить драйвер позже, снова установите CrossFX и удалите программу, когда CrossFX не будет запущен ни у одного пользователя.
english.FxvadKeptForFxsound=The original FxSound is installed, so CrossFX left the FxSound Audio Enhancer device it created (%1) in place. Once the original FxSound is uninstalled, you can remove that device by installing CrossFX again and uninstalling it.
russian.FxvadKeptForFxsound=Установлен оригинальный FxSound, поэтому CrossFX оставил созданное им устройство FxSound Audio Enhancer (%1). Когда оригинальный FxSound будет удалён, это устройство можно удалить: снова установите CrossFX, а затем удалите программу.
english.FxvadKeptRunning=The FxSound Audio Enhancer driver that CrossFX's setup installed stays installed. To remove it later, install CrossFX again and uninstall it with the program named FxSound.exe closed.
russian.FxvadKeptRunning=Драйвер FxSound Audio Enhancer, установленный программой установки CrossFX, остаётся в системе. Чтобы удалить его позже, снова установите CrossFX и удалите программу, предварительно закрыв FxSound.exe.
english.FxvadNotRemoved=CrossFX could not remove the FxSound Audio Enhancer driver that its setup installed: the driver helper did not run or did not finish (the uninstall log has the details). To remove the driver, install CrossFX again and uninstall it.
russian.FxvadNotRemoved=CrossFX не удалось удалить драйвер FxSound Audio Enhancer, установленный программой установки CrossFX: помощник установки драйвера не запустился или не завершил работу (подробности — в журнале удаления). Чтобы удалить драйвер, снова установите CrossFX, а затем удалите программу.
english.FxvadByHand=You can also remove it by hand: in Device Manager, under "Sound, video and game controllers", uninstall the device %1 ("FxSound Audio Enhancer"). Do not remove any other "FxSound Audio Enhancer" device: it belongs to another program.
russian.FxvadByHand=Его можно удалить и вручную: в диспетчере устройств, в разделе «Звуковые, игровые и видеоустройства», удалите устройство %1 («FxSound Audio Enhancer»). Не удаляйте другие устройства «FxSound Audio Enhancer»: они принадлежат другим программам.
; Where the helper could not run (design section 3.4.6, D24).
english.FxvadSmartAppControl=Smart App Control blocks programs without a code signature, which CrossFX does not have yet: a known limitation of the unsigned CrossFX 1.x.
russian.FxvadSmartAppControl=Интеллектуальное управление приложениями (Smart App Control) блокирует программы без цифровой подписи, а у CrossFX её пока нет: это известное ограничение неподписанных версий CrossFX 1.x.
; An item of the tasks page that this computer cannot have (OfferTaskText): %1 the item, %2 the
; reason, one of the lines below it.
english.NotAvailable=%1 - not available: %2
russian.NotAvailable=%1 — недоступно: %2
english.WhyWindows11=it needs Windows 11
russian.WhyWindows11=нужна Windows 11
english.WhyProcessor=this computer's processor is not supported
russian.WhyProcessor=процессор этого компьютера не поддерживается
english.WhySmartAppControl=Smart App Control blocks it, because CrossFX has no code signature yet
russian.WhySmartAppControl=Интеллектуальное управление приложениями (Smart App Control) блокирует его, потому что у CrossFX пока нет цифровой подписи
english.WhyNoUser=Windows did not say which user is signed in
russian.WhyNoUser=Windows не сообщила, какой пользователь вошёл в систему
english.WhyNoDevice=there is no playback device it can work with
russian.WhyNoDevice=нет подходящего устройства воспроизведения
english.WhyUnknown=this computer could not be checked (the setup log has the details)
russian.WhyUnknown=не удалось проверить этот компьютер (подробности — в журнале установки)
; The APO's task, and below the list what it is: ApoAbout, then ApoStays over an installed APO, or
; ApoFallback where the driver is offered too: both come after the microphone's sentence, so each
; names the audio effect. ApoDone is for the last page.
english.ApoGroup=CrossFX's audio effect, which works without a driver:
russian.ApoGroup=Звуковой эффект CrossFX, который работает без драйвера:
english.ApoTask=Install CrossFX's audio effect (APO)
russian.ApoTask=Установить звуковой эффект CrossFX (APO)
english.ApoAbout=The audio effect (APO) processes the sound inside Windows, on your own playback devices. The effect for a microphone is turned on separately, in CrossFX's Settings.
russian.ApoAbout=Звуковой эффект (APO) обрабатывает звук внутри Windows, на ваших устройствах воспроизведения. Эффект для микрофона включается отдельно, в настройках CrossFX.
english.ApoStays=The audio effect is installed already; an unticked box does not remove it.
russian.ApoStays=Звуковой эффект уже установлен; снятый флажок его не удаляет.
english.ApoFallback=If the driver is chosen but cannot be installed, the setup installs the audio effect instead, unless you have unticked it yourself.
russian.ApoFallback=Если драйвер выбран, но установить его не удастся, вместо него будет установлен звуковой эффект, если вы сами не сняли его флажок.
english.ApoDone=CrossFX's audio effect (APO) is installed.
russian.ApoDone=Звуковой эффект CrossFX (APO) установлен.
; The APO step (R4-D43): progress line, and the uninstaller's note when an unhook fails and the
; APO's files stay loadable.
english.ApoInstalling=Installing CrossFX's audio effect (APO)...
russian.ApoInstalling=Установка звукового эффекта CrossFX (APO)…
english.ApoRemoving=Removing CrossFX's audio effect (APO)...
russian.ApoRemoving=Удаление звукового эффекта CrossFX (APO)…
english.ApoNotRemoved=CrossFX's effect could not be removed from Windows' audio; run CrossFX's setup again and uninstall, or see the README.
russian.ApoNotRemoved=Не удалось удалить эффект CrossFX из звуковой системы Windows; снова запустите программу установки CrossFX и удалите её или обратитесь к README.
english.ApoPendingFinish=CrossFX's effect removal finishes after Windows restarts; the APO files stay in place until then.
russian.ApoPendingFinish=Удаление эффекта CrossFX завершится после перезагрузки Windows; файлы APO останутся на месте до этого.
#ifdef Fxvad
; The driver's pages (rev 2 section 3.4.1, rev 3 section 3.4). The task, and above it its group,
; which says what the driver is to CrossFX.
english.FxvadGroup=FxSound LLC's driver, a separate program that CrossFX plays through:
russian.FxvadGroup=Драйвер от FxSound LLC — отдельная программа, через которую работает CrossFX:
english.FxvadTask=Install the FxSound Audio Enhancer virtual audio driver by FxSound LLC (recommended)
russian.FxvadTask=Установить виртуальный аудиодрайвер FxSound Audio Enhancer от FxSound LLC (рекомендуется)
; Below the task while it is offered: FxvadAbout, FxvadVersion when the plan named the version that
; will bind, FxvadRemoval, FxvadWithout.
english.FxvadAbout=FxSound Audio Enhancer is FxSound LLC's kernel-mode virtual audio driver, unmodified and attestation-signed through Microsoft.
russian.FxvadAbout=FxSound Audio Enhancer — виртуальный аудиодрайвер режима ядра от FxSound LLC; он не изменён и имеет подпись Microsoft (attestation signing).
english.FxvadVersion=Windows will use version %1.
russian.FxvadVersion=Windows будет использовать версию %1.
english.FxvadRemoval=When CrossFX is uninstalled, the driver is removed only if CrossFX installed it and the original FxSound is not installed.
russian.FxvadRemoval=При удалении CrossFX драйвер удаляется, только если его установил CrossFX и оригинальный FxSound не установлен.
english.FxvadWithout=Without it, CrossFX can play through a virtual cable instead.
russian.FxvadWithout=Без него CrossFX может работать через виртуальный кабель.
; The page shown instead of the task when it is not offered: the reason, by the helper's
; "plan --summary" exit code (rev 2 section 3.2.6) or by this computer.
english.FxvadPlanCaption=FxSound Audio Enhancer driver
russian.FxvadPlanCaption=Драйвер FxSound Audio Enhancer
english.FxvadPlanDescription=Why this setup does not offer to install it
russian.FxvadPlanDescription=Почему программа установки не предлагает его установить
english.FxvadWhyCurrent=CrossFX's FxSound driver is installed and up to date.
russian.FxvadWhyCurrent=Драйвер FxSound, установленный CrossFX, уже есть, и обновлять его не нужно.
english.FxvadWhyFxsound=The original FxSound is installed: CrossFX uses its driver and steps aside while it runs.
russian.FxvadWhyFxsound=Установлен оригинальный FxSound: CrossFX использует его драйвер и уступает ему, пока он работает.
english.FxvadWhyOther=CrossFX will use the FxSound driver already installed%1.
russian.FxvadWhyOther=CrossFX будет использовать уже установленный драйвер FxSound%1.
english.FxvadWhyOtherBroken=An FxSound driver installed by another program is not working%2 or is disabled. CrossFX does not change another program's device: in Device Manager, remove the device %1 ("FxSound Audio Enhancer"), then run this setup again.
russian.FxvadWhyOtherBroken=Драйвер FxSound, установленный другой программой, не работает%2 или отключён. CrossFX не меняет устройства других программ: удалите в диспетчере устройств устройство %1 («FxSound Audio Enhancer»), затем снова запустите эту программу установки.
; In brackets after "not working" (the code puts the brackets around it).
english.FxvadProblemCode=code %1
russian.FxvadProblemCode=код %1
english.FxvadWhyDisabled=CrossFX's FxSound driver is disabled; this setup leaves it so.
russian.FxvadWhyDisabled=Драйвер FxSound, установленный CrossFX, отключён; программа установки оставит его отключённым.
english.FxvadWhyUpdate=CrossFX's FxSound driver will be updated or repaired.
russian.FxvadWhyUpdate=Драйвер FxSound, установленный CrossFX, будет обновлён или восстановлен.
english.FxvadWhyRestart=CrossFX's FxSound driver finishes installing when Windows restarts.
russian.FxvadWhyRestart=Установка драйвера FxSound, начатая CrossFX, завершится после перезагрузки Windows.
english.FxvadWhyArm=The FxSound Audio Enhancer driver is not available on ARM computers in this version of CrossFX.
russian.FxvadWhyArm=На компьютерах с процессором ARM драйвер FxSound Audio Enhancer в этой версии CrossFX недоступен.
english.FxvadWhyServer=Windows Server cannot load this driver.
russian.FxvadWhyServer=Windows Server не может загрузить этот драйвер.
english.FxvadWhyHelper=The setup's driver helper could not run (blocked by security software or Smart App Control).
russian.FxvadWhyHelper=Не удалось запустить помощник установки драйвера (его заблокировала программа защиты или интеллектуальное управление приложениями).
english.FxvadWhyUnknown=The setup could not check this computer's FxSound drivers, so it does not offer one (the setup log has the details).
russian.FxvadWhyUnknown=Программе установки не удалось проверить драйверы FxSound на этом компьютере, поэтому она не предлагает установить драйвер (подробности — в журнале установки).
english.FxvadCable=CrossFX then uses a virtual cable: Settings > Experimental > Audio output.
russian.FxvadCable=Тогда CrossFX работает через виртуальный кабель: «Настройки > Экспериментальное > Аудиовыход».
; The driver's licence page, after the tasks, while the task is chosen: no terms of its own (A5).
english.FxvadPageCaption=FxSound LLC's driver: licences
russian.FxvadPageCaption=Драйвер FxSound LLC: лицензии
english.FxvadPageDescription=Please read the notice and the licences of the FxSound Audio Enhancer driver.
russian.FxvadPageDescription=Прочтите уведомление и лицензии драйвера FxSound Audio Enhancer.
english.FxvadPageSubCaption=The driver is a separate program by FxSound LLC under its own licences. Installing it asks you to accept nothing more; to decline it, click Back and untick it.
russian.FxvadPageSubCaption=Драйвер — отдельная программа FxSound LLC со своими лицензиями. Его установка не требует принимать никаких дополнительных условий; чтобы отказаться от драйвера, нажмите «Назад» и снимите флажок.
english.FxvadPageLead=Source as published by FxSound LLC (fxsound-driver %1, commit %2); the shipped binary was built by FxSound LLC in 2021 and predates that tag. The GNU Affero General Public License, which covers FxSound LLC's changes, is the same file as on this setup's first licence page, and is installed again as drivers\fxvad\LICENSE. CrossFX is not affiliated with FxSound LLC.
russian.FxvadPageLead=Исходный код — в том виде, в каком его опубликовала FxSound LLC (fxsound-driver %1, коммит %2); поставляемый двоичный файл собран FxSound LLC в 2021 году, раньше этого тега. GNU Affero General Public License, под которой распространяются изменения FxSound LLC, — тот же файл, что и на первой странице лицензии этой программы установки; он устанавливается ещё раз как drivers\fxvad\LICENSE. CrossFX не связан с FxSound LLC.
; On the progress page while the helper runs (up to its 180 s limit).
english.FxvadInstalling=Installing FxSound LLC's driver; this can take a minute...
russian.FxvadInstalling=Установка драйвера FxSound LLC; это может занять около минуты…
; The finish page's one sentence for the driver step's outcome (rev 2 section 3.4.2; DriverOutcome).
; Exits 2, 3, 5 and 7 reuse the plan page's FxvadWhy* sentences; a task that was not offered shows
; the reason the plan page gave.
english.FxvadDoneInstalled=FxSound LLC's FxSound Audio Enhancer driver is installed; CrossFX plays through it.
russian.FxvadDoneInstalled=Драйвер FxSound Audio Enhancer от FxSound LLC установлен; CrossFX работает через него.
english.FxvadDoneUpdated=CrossFX's FxSound driver is updated.
russian.FxvadDoneUpdated=Драйвер FxSound, установленный CrossFX, обновлён.
english.FxvadDoneRepaired=CrossFX's FxSound driver is repaired.
russian.FxvadDoneRepaired=Драйвер FxSound, установленный CrossFX, восстановлен.
english.FxvadDoneAudioStopped=Its playback device could not be checked, because the Windows audio services are not running.
russian.FxvadDoneAudioStopped=Проверить его устройство воспроизведения не удалось: службы звука Windows не запущены.
english.FxvadDoneRestart=FxSound LLC's driver is installed and starts after Windows restarts.
russian.FxvadDoneRestart=Драйвер FxSound LLC установлен и заработает после перезагрузки Windows.
english.FxvadDoneOtherBroken=An FxSound driver installed by another program is not working, so this setup installed none: CrossFX does not change another program's device.
russian.FxvadDoneOtherBroken=Драйвер FxSound, установленный другой программой, не работает, поэтому программа установки не стала устанавливать свой: CrossFX не меняет устройства других программ.
; An upgrade on which the task was offered and not chosen: CrossFX's device stays (rev 2 3.4.4).
english.FxvadStays=It stays installed until CrossFX is uninstalled.
russian.FxvadStays=Он останется установленным до удаления CrossFX.
; Not chosen: followed by FxvadCable (OD29); the APO's own step follows in ssPostInstall (R4-D43).
english.FxvadNotChosen=FxSound LLC's driver was not installed.
russian.FxvadNotChosen=Драйвер FxSound LLC не установлен.
; Failed and rolled back (setup exit code 100), %1 the reason below.
english.FxvadFailed=FxSound LLC's driver could not be installed: %1. Nothing of it was left, and you can run this setup again.
russian.FxvadFailed=Не удалось установить драйвер FxSound LLC: %1. От него ничего не осталось, и программу установки можно запустить снова.
english.FxvadReasonDamaged=a file of its package is damaged
russian.FxvadReasonDamaged=файл его пакета повреждён
english.FxvadReasonRefused=the driver helper refused to run (it runs only from CrossFX's folder, with administrator rights)
russian.FxvadReasonRefused=помощник установки драйвера отказался работать (он запускается только из папки CrossFX и с правами администратора)
english.FxvadReasonArch=this computer's processor is not supported
russian.FxvadReasonArch=процессор этого компьютера не поддерживается
english.FxvadReasonFailed=Windows did not install or start it (the setup log has the details)
russian.FxvadReasonFailed=Windows не установила или не запустила его (подробности — в журнале установки)
english.FxvadReasonHelper=the driver helper could not run, blocked by security software or Smart App Control
russian.FxvadReasonHelper=помощник установки драйвера не запустился — его заблокировала программа защиты или интеллектуальное управление приложениями
; Exit 21 (setup exit code 101), and exit 13 or an abnormal end (102).
english.FxvadRollbackIncomplete=Installing FxSound LLC's driver failed, and undoing it did not finish; run this setup again to complete the undo.
russian.FxvadRollbackIncomplete=Установить драйвер FxSound LLC не удалось, и отмена установки не завершилась; запустите программу установки ещё раз, чтобы завершить отмену.
english.FxvadNotFinished=Installing FxSound LLC's driver did not finish; run this setup again to complete or undo it.
russian.FxvadNotFinished=Установка драйвера FxSound LLC не завершилась; запустите программу установки ещё раз, чтобы завершить или отменить её.
#endif

[Tasks]
; The setup's own choices, in every setup program: the Start menu shortcut ticked, the other two
; not. A silent install makes the Start menu shortcut, and the others only when asked
; (/MERGETASKS="desktopicon,autostart"). They only ever add: an unticked box removes nothing.
Name: "startmenuicon"; Description: "{cm:StartMenuTask}"; GroupDescription: "{code:ShortcutsGroup}"
Name: "desktopicon"; Description: "{cm:DesktopTask}"; GroupDescription: "{code:ShortcutsGroup}"; Flags: unchecked
Name: "autostart"; Description: "{cm:AutostartTask}"; GroupDescription: "{code:ShortcutsGroup}"; Flags: unchecked
#ifdef Fxvad
; Ticked in the wizard, its text at the foot of the page; DriverOffered hides it where it is not offered and, in a silent install,
; unless /TASKS or /MERGETASKS names it (OD2). It decides only whether a driver is installed for
; the first time: an upgrade follows CrossFX's record whatever it says (DriverStep).
Name: "fxvad"; Description: "{cm:FxvadTask}"; GroupDescription: "{cm:FxvadGroup}"; Check: DriverOffered
#endif
; The APO, in every setup program and on every computer: where the APO helper says that it cannot
; be used, the box is grey and the text says why (ShowOffer). "unchecked", so that a ticked box in a
; silent install means that the command line named it; the wizard ticks it itself (ShowApoTask).
Name: "apo"; Description: "{code:ApoTaskText}"; GroupDescription: "{cm:ApoGroup}"; Flags: unchecked

[Files]
; First, so that a solid archive need not unpack anything else before them: the copies the wizard
; extracts into {tmp} (ExtractTemporaryFile), the helpers for their read-only plans and the driver's
; notice and licence for its page. First for a second reason too: ExtractTemporaryFile takes the first
; entry of a name, and the stage below has a NOTICE.txt of its own (CrossFX's), which is not the
; driver's.
Source: "{#HelperFile}"; DestName: "crossfx-driver-setup.exe"; Flags: dontcopy noencryption
Source: "{#ApoHelperFile}"; DestName: "crossfx-apo-setup.exe"; Flags: dontcopy noencryption
#ifdef Fxvad
Source: "{#FxvadDir}\NOTICE.txt"; Flags: dontcopy noencryption
Source: "{#FxvadDir}\license.rtf"; Flags: dontcopy noencryption
#endif
; The staged tree as it is: the files and folders build-windows.ps1 put there are the package.
; uninsrestartdelete is for a copy of CrossFX the uninstaller could not close (in another
; user's session, say): the files it holds go when Windows restarts instead of staying for good.
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs uninsrestartdelete
; The driver helper, in every setup program (D2): the setup runs "install" from here, where its
; place check lets it act (exit 10 anywhere else), and the uninstaller "remove" or "forget". Never
; run with runasoriginaluser.
Source: "{#HelperFile}"; DestDir: "{app}"; DestName: "crossfx-driver-setup.exe"; Flags: ignoreversion uninsrestartdelete
; The APO helper and its render DLL in every x64 edition installer (R4-D43); the stage, the .zip
; and ARM64 carry neither. The DLL is staged as crossfx_apo.dll.new: the helper verifies it and
; renames it into place before registration (R4-D41). uninsneveruninstall leaves both files to
; ApoUninstallStep below, which removes them only after a successful unhook and leaves them
; loadable when it fails (rev 4 review corrections).
Source: "{#ApoHelperFile}"; DestDir: "{app}"; DestName: "crossfx-apo-setup.exe"; Check: ApoFilesWanted; Flags: ignoreversion uninsneveruninstall
Source: "{#ApoDllFile}"; DestDir: "{app}"; DestName: "crossfx_apo.dll.new"; Check: ApoFilesWanted; Flags: ignoreversion uninsneveruninstall
#ifdef Fxvad
; FxSound LLC's licences and the notice, whenever the setup carries the driver, chosen or not (F2).
Source: "{#FxvadDir}\LICENSE"; DestDir: "{app}\drivers\fxvad"; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\license.rtf"; DestDir: "{app}\drivers\fxvad"; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\NOTICE.txt"; DestDir: "{app}\drivers\fxvad"; Flags: ignoreversion uninsrestartdelete
; The package, by name and nothing else from the driver tree (F1): installed with CrossFX on
; every non-ARM64 machine this installer with the driver runs on, chosen or not, so that
; "Install driver" in Settings can install the driver later; the task decides only whether the
; driver itself is installed now (DriverStep).
Source: "{#FxvadDir}\x64\fxvad.inf"; DestDir: "{app}\drivers\fxvad\x64"; Check: DriverPackageWanted; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\x64\fxvad.sys"; DestDir: "{app}\drivers\fxvad\x64"; Check: DriverPackageWanted; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\x64\fxvadntamd64.cat"; DestDir: "{app}\drivers\fxvad\x64"; Check: DriverPackageWanted; Flags: ignoreversion uninsrestartdelete
#endif

[Registry]
; The edition, recorded and never inferred (D18): the app trusts these only when it runs from the
; installed crossfx.exe. HKLM\SOFTWARE\CrossFX also holds the helper's FxvadOutcome (or the setup
; program's own, 20, where the helper left none) and the helper's record (Fxvad), which only the
; helper writes; the key goes only once it is empty.
Root: HKLM64; Subkey: "SOFTWARE\CrossFX"; ValueType: string; ValueName: "Edition"; ValueData: "setup"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKLM64; Subkey: "SOFTWARE\CrossFX"; ValueType: dword; ValueName: "FxvadBundled"; ValueData: "{#FxvadBundled}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[Icons]
; For every account, as the program is. The uninstaller removes both, the one an earlier version
; made and this one was not asked for too: an upgrade goes on with the same uninstall log.
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Comment: "System-wide audio enhancement"; Tasks: startmenuicon; Check: StartMenuWanted
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Comment: "System-wide audio enhancement"; Tasks: desktopicon

[Run]
; "Start CrossFX with Windows": the program itself does what its switch "Launch on system startup"
; does and ends at once, starting nothing. As the user who started the setup, whose Run value it
; is, and not as the administrator the setup runs as: never HKLM. (Started from a process that was
; elevated already, Setup knows no other user than that process's.)
Filename: "{app}\{#AppExeName}"; Parameters: "--launch-on-startup"; Flags: runasoriginaluser; Tasks: autostart
; As the user who started the setup, not as the administrator the setup runs as.
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
// The .msi installs the same program into the same folder under an entry of its own. Over it,
// this setup would leave two entries in the list of installed apps, each uninstalling the files
// the other one expects, so it stops instead; the .msi refuses the other way round. The .msi is
// found by its upgrade code (packaging\windows\crossfx.wxs), which every version of it shares.
const
  MsiUpgradeCode = '{02B08DA0-2631-41C0-8125-7D6D5CFDF025}';
  ErrorSuccess = 0;
  ErrorMoreData = 234;
  // The preprocessor's list above (Shipped), apostrophes doubled for Pascal: "70's.fac".
  ShippedFiles = '{#StringChange(Shipped, "'", "''")}';
  // CrossFX's key (crossfx_core::fxvad::INSTALL_KEY), which holds the edition values ([Registry])
  // and the helper's FxvadOutcome and FxvadOutcomeTime (crossfx_core::fxvad::FXVAD_OUTCOME*; the
  // setup program itself writes FxvadOutcome = 20 where the helper left none), and under it
  // CrossFX's record of the device its helper installed (crossfx_core::fxvad::RECORD_KEY): the
  // record exists only while CrossFX owns something, and only the helper writes or deletes it.
  CrossFxKey = 'SOFTWARE\CrossFX';
  FxvadRecordKey = 'SOFTWARE\CrossFX\Fxvad';
  // The helper's FxvadDeclined value (crossfx_core::fxvad::FXVAD_DECLINED): 1 when the user
  // removed the driver or declined it in the installer, so an upgrade does not restore it and
  // CrossFX offers no reminder.
  FxvadDeclinedValue = 'FxvadDeclined';
  // The original FxSound's Windows Installer upgrade code (crossfx_core::fxvad::
  // FXSOUND_UPGRADE_CODE): asked of Windows Installer only, read-only, whether that product is
  // registered; nothing of the original's own is read (rev 2 section 3.4.3).
  FxsoundUpgradeCode = '{1CA2081B-0D5A-41DF-86E8-2788204CE340}';
  ErrorNoMoreItems = 259;
  // The packed helpers' SHA-256 (the preprocessor's, above).
  HelperSha256 = '{#HelperSha256}';
  ApoHelperSha256 = '{#ApoHelperSha256}';

function MsiEnumRelatedProducts(UpgradeCode: String; Reserved: Cardinal; Index: Cardinal;
  ProductCode: String): Cardinal;
  external 'MsiEnumRelatedProductsW@msi.dll stdcall delayload setuponly';
// The same function for the uninstaller (a function is setuponly or uninstallonly, not both).
function UninstMsiEnumRelatedProducts(UpgradeCode: String; Reserved: Cardinal; Index: Cardinal;
  ProductCode: String): Cardinal;
  external 'MsiEnumRelatedProductsW@msi.dll stdcall delayload uninstallonly';

function InitializeSetup(): Boolean;
var
  ProductCode: String;
begin
  Result := True;
  // A product code and its terminating null: 39 characters.
  ProductCode := StringOfChar(' ', 39);
  if MsiEnumRelatedProducts(MsiUpgradeCode, 0, 0, ProductCode) = ErrorSuccess then
  begin
    SuppressibleMsgBox(CustomMessage('InstalledFromMsi'), mbCriticalError, MB_OK, IDOK);
    Result := False;
  end;
end;

// Program Files\CrossFX and nowhere else. Every account on the computer runs CrossFX from its
// folder — from the Start menu, and at log-in once "Launch on system startup" is on —
// and an administrator runs the uninstaller in it, elevated, so the folder has to be one only
// administrators can change. Under Program Files it is; a folder elsewhere inherits whatever its
// parent grants, and the root of a drive lets every account create folders and change what is in
// them: C:\CrossFX would let any account replace crossfx.exe or the uninstaller under the
// others. It also keeps the Run values of the other accounts, which an uninstall cannot reach,
// pointing into a folder no account but an administrator can make again. The page is not shown
// (DisableDirPage) and a /DIR= is refused here, which in a silent install is exit code 7.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Only: String;
begin
  Result := '';
  Only := ExpandConstant('{autopf}\{#AppDirName}');
  if CompareText(RemoveBackslashUnlessRoot(ExpandConstant('{app}')), Only) <> 0 then
    Result := FmtMessage(CustomMessage('OnlyProgramFiles'), [Only]);
end;

// ------------------------------------------------------------------------- the setup's own choices

var
  // What an earlier setup was told of the Start menu shortcut and of the driver ('yes', 'no', or ''
  // where nothing is known), read by InitializeWizard: by the time RegisterPreviousData writes the
  // new choices, Setup has deleted the key the earlier ones were in.
  EarlierStartMenu, EarlierDriver: String;
  TaskDefaultsSet: Boolean;

// The heading over the shortcuts and the automatic start: over an installed CrossFX it says that
// an unticked box removes nothing.
function ShortcutsGroup(Param: String): String;
begin
  if FileExists(ExpandConstant('{autopf}\{#AppDirName}\{#AppExeName}')) then
    Result := CustomMessage('ShortcutsGroupUpgrade')
  else
    Result := CustomMessage('ShortcutsGroup');
end;

// What the command line says of Task: 1 when /TASKS= or /MERGETASKS= names it (or names it after
// a "*") and no later "!" before its name takes it back, 0 when the last word on it is that "!" or
// a /TASKS= list leaves it out (/TASKS= replaces the defaults; Unlisted is the answer then), -1
// when the command line says nothing of it (Inno's own syntax for both switches).
function TaskWord(const Task: String; Unlisted: Integer): Integer;
var
  I, Comma: Integer;
  Arg, Name: String;
begin
  Result := -1;
  for I := 1 to ParamCount do
  begin
    Arg := ParamStr(I);
    if CompareText(Copy(Arg, 1, 7), '/TASKS=') = 0 then
    begin
      Arg := Copy(Arg, 8, Length(Arg));
      Result := Unlisted;
    end
    else if CompareText(Copy(Arg, 1, 12), '/MERGETASKS=') = 0 then
      Arg := Copy(Arg, 13, Length(Arg))
    else
      Arg := '';
    StringChangeEx(Arg, '"', '', True);
    while Arg <> '' do
    begin
      Comma := Pos(',', Arg);
      if Comma = 0 then
        Comma := Length(Arg) + 1;
      Name := Trim(Copy(Arg, 1, Comma - 1));
      Arg := Copy(Arg, Comma + 1, Length(Arg));
      if (CompareText(Name, Task) = 0) or (CompareText(Name, '*' + Task) = 0) then
        Result := 1
      else if CompareText(Name, '!' + Task) = 0 then
        Result := 0;
    end;
  end;
end;

function TaskSwitch(const Task: String): Integer;
begin
  Result := TaskWord(Task, 0);
end;

// Whether an earlier setup was told to make no Start menu shortcut and this command line says
// nothing of it. Never so over 1.0, which had no such choice and always made the shortcut.
function StartMenuDeclined: Boolean;
begin
  Result := (EarlierStartMenu = 'no') and (TaskSwitch('startmenuicon') = -1);
end;

// The Start menu shortcut's Check, beside its task. A silent upgrade shows no page on which
// SetTaskDefaults could untick the task, so the earlier choice is looked up here.
function StartMenuWanted: Boolean;
begin
  Result := not (WizardSilent and StartMenuDeclined);
end;

// ------------------------------------------------------------------ the driver helper, both forms
//
// What the setup and the uninstaller both use, with the driver or without it: every setup program
// carries the helper and the uninstaller's driver step (D2, D18), since an earlier version may
// have installed the driver.

function CrossFxRecordExists: Boolean;
begin
  Result := RegKeyExists(HKLM64, FxvadRecordKey);
end;

// The value of the helper's line "setup.<Key>=<value>" (the helper's json::setup_lines and
// json::setup_action), the first one Accept takes; '' when there is none. Accept: 'any', or for
// "other" lines 'working' (no problem code) or 'broken' (one).
function PlanValue(const Lines: TArrayOfString; const Key, Accept: String): String;
var
  I: Integer;
  Prefix, Value: String;
begin
  Result := '';
  Prefix := 'setup.' + Key + '=';
  for I := 0 to GetArrayLength(Lines) - 1 do
    if (Result = '') and (Copy(Lines[I], 1, Length(Prefix)) = Prefix) then
    begin
      Value := Copy(Lines[I], Length(Prefix) + 1, Length(Lines[I]));
      if (Accept = 'any') or ((Accept = 'working') and (Copy(Value, 1, 1) = '|')) or
        ((Accept = 'broken') and (Copy(Value, 1, 1) <> '|')) then
        Result := Value;
    end;
end;

// Whether one of Lines is exactly Line.
function HasLine(const Lines: TArrayOfString; const Line: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 0 to GetArrayLength(Lines) - 1 do
    if Lines[I] = Line then
      Result := True;
end;

// A helper's lines into the log; Who is 'driver' or 'APO'.
procedure LogLines(const Who: String; const Lines: TArrayOfString);
var
  I: Integer;
begin
  for I := 0 to GetArrayLength(Lines) - 1 do
    Log(Who + ' helper: ' + Lines[I]);
end;

// {app}\crossfx-driver-setup.exe Params, elevated (the setup and the uninstaller run elevated, and
// the helper's changing verbs never run as the original user), from {app}, where its place check
// lets it act: its exit code into Code, its output into Lines and the log. False when it did not
// start (absent, or blocked), Code then a Windows error code or -1.
function RunHelper(const Params: String; var Code: Integer; var Lines: TArrayOfString): Boolean;
var
  Helper: String;
  Output: TExecOutput;
begin
  Result := False;
  Code := -1;
  SetArrayLength(Lines, 0);
  Helper := ExpandConstant('{app}\crossfx-driver-setup.exe');
#ifdef CiServerDriverTest
  // CI's server build only: a file that is not there, for a helper that does not start (R2).
  if ExpandConstant('{param:CIHELPERNOTSTART|0}') = '1' then
    Helper := ExpandConstant('{app}\crossfx-driver-setup-ci-missing.exe');
#endif
  if not FileExists(Helper) then
  begin
    Log('The driver helper is not there: ' + Helper);
    Exit;
  end;
  Log('The driver step: crossfx-driver-setup.exe ' + Params);
  try
    if ExecAndCaptureOutput(Helper, Params, ExpandConstant('{app}'), SW_SHOWNORMAL,
      ewWaitUntilTerminated, Code, Output) then
    begin
      Lines := Output.StdOut;
      LogLines('driver', Output.StdOut);
      LogLines('driver', Output.StdErr);
      Log('crossfx-driver-setup.exe ' + Params + ' ended with exit code ' + IntToStr(Code));
      Result := True;
    end
    else
      Log('The driver helper did not start: ' + SysErrorMessage(Code));
  except
    Log('The driver helper did not start: ' + GetExceptionMessage);
  end;
end;

// ---------------------------------------------------------------------------- the APO, install
//
// The render APO crossfx_apo.dll (staged as crossfx_apo.dll.new) and its elevated helper
// crossfx-apo-setup.exe (R4-D41, R4-D43): the helper's "register --from-installer" runs after the
// driver step of this run, with its outcome or not_run and a fresh run id; never a [Run] right,
// because Inno does not document [Run]'s place relative to ssPostInstall. The uninstaller runs
// "unhook --restart-audio" before the driver's remove and removes the APO's files only after a
// successful unhook, with restart-delete for a mapped DLL; on failure they stay loadable.

function ApoFilesWanted: Boolean;
begin
  Result := not IsArm64;
end;

// A fresh braced GUID for --record-id (the helper accepts ASCII hex digits and hyphens; Format's
// %x is lower case, fine).
function NewApoRunId: String;
var
  A, B, C, D, E: Cardinal;
  Raw: String;
begin
  A := Random($7FFFFFFF);
  B := Random($FFFF);
  C := Random($FFFF);
  D := Random($FFFF);
  E := Random($7FFFFFFF);
  Raw := Format('%.8x%.4x%.4x%.4x%.12x', [A, B, C, D, E]);
  Result := '{' + Copy(Raw, 1, 8) + '-' + Copy(Raw, 9, 4) + '-' + Copy(Raw, 13, 4) + '-' +
    Copy(Raw, 17, 4) + '-' + Copy(Raw, 21, 12) + '}';
end;

// {app}\crossfx-apo-setup.exe Params, elevated (the setup and the uninstaller run elevated),
// from {app}, where its place check lets it act: its exit code into Code, its output into Lines
// and the log. False when it did not start (absent, or blocked), Code then -1.
function RunApoHelper(const Params: String; var Code: Integer; var Lines: TArrayOfString): Boolean;
var
  Helper: String;
  Output: TExecOutput;
begin
  Result := False;
  Code := -1;
  SetArrayLength(Lines, 0);
  Helper := ExpandConstant('{app}\crossfx-apo-setup.exe');
  if not FileExists(Helper) then
  begin
    Log('The APO helper is not there: ' + Helper);
    Exit;
  end;
  Log('The APO step: crossfx-apo-setup.exe ' + Params);
  try
    if ExecAndCaptureOutput(Helper, Params, ExpandConstant('{app}'), SW_HIDE,
      ewWaitUntilTerminated, Code, Output) then
    begin
      Lines := Output.StdOut;
      LogLines('APO', Output.StdOut);
      LogLines('APO', Output.StdErr);
      Log('crossfx-apo-setup.exe ' + Params + ' ended with exit code ' + IntToStr(Code));
      Result := True;
    end
    else
      Log('The APO helper did not start: ' + SysErrorMessage(Code));
  except
    Log('The APO helper did not start: ' + GetExceptionMessage);
  end;
end;

// ---------------------------------------------------- the helpers' word before anything is installed
//
// In both forms: the driver helper's plan for the driver's task, and a helper's "offer" for a task
// that is shown on every computer and grey where the helper refuses it.

// Whether Lines came from a helper: the driver helper's first line ("CrossFX <version>, driver
// helper (x64)"), the APO helper's ("crossfx-apo-setup <version>: ...") or the error line of either.
// Anything else is cmd.exe's or Windows' word that it did not start.
function FromHelper(const Lines: TArrayOfString): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 0 to GetArrayLength(Lines) - 1 do
    if ((Copy(Lines[I], 1, 8) = 'CrossFX ') and (Pos(', driver helper (', Lines[I]) > 0)) or
      (Copy(Lines[I], 1, 22) = 'crossfx-driver-setup: ') or
      (Copy(Lines[I], 1, 17) = 'crossfx-apo-setup') then
      Result := True;
end;

// The plan elevated, for RunPlan below: the helper extracted into {tmp} again, held open against
// writes and deletion while it runs, and run only when its bytes are still the packed helper's
// (Sha256). So no other program can swap the file between the check and the run, and a
// swapped one never runs with the administrator's token (fix round 1 of wave 3a, pa1).
function RunPlanElevated(const Exe, Sha256, Who, Params: String; var Code: Integer;
  var Lines: TArrayOfString): Boolean;
var
  Stream: TFileStream;
  Output: TExecOutput;
  Helper, Hash: String;
  Held: Boolean;
begin
  Result := False;
  Helper := ExpandConstant('{tmp}\') + Exe;
  Held := False;
  Stream := nil;
  DeleteFile(Helper);
  try
    ExtractTemporaryFile(Exe);
    // fmShareDenyWrite: others may read the file (Windows' loader does), and nobody may write,
    // rename or delete it while it is held.
    Stream := TFileStream.Create(Helper, fmOpenRead or fmShareDenyWrite);
    Held := True;
  except
    Log('The ' + Who + ' helper could not be extracted again and held: ' + GetExceptionMessage);
  end;
  if not Held then
    Exit;
  try
    Hash := GetSHA256OfStream(Stream);
    if CompareText(Hash, Sha256) <> 0 then
      Log('The ' + Who + ' helper in {tmp} is not the one this setup carries (SHA-256 ' + Hash +
        '); it is not run elevated')
    else
    begin
      try
        if ExecAndCaptureOutput(Helper, Params, ExpandConstant('{tmp}'), SW_HIDE,
          ewWaitUntilTerminated, Code, Output) then
        begin
          Lines := Output.StdOut;
          Log('The ' + Who + ' plan ran elevated: exit code ' + IntToStr(Code));
          LogLines(Who, Output.StdOut);
          LogLines(Who, Output.StdErr);
          Result := True;
        end
        else
          Log('The ' + Who + ' helper did not start: ' + SysErrorMessage(Code));
      except
        Log('The ' + Who + ' helper did not start: ' + GetExceptionMessage);
      end;
    end;
  finally
    Stream.Free;
  end;
end;

// What a helper says of this computer before anything is installed: its read-only verb Params, run
// from {tmp} (rev 2 section 3.4.1), the driver helper's "plan --summary" or a helper's "offer". Exe
// is its name in [Files], Sha256 its packed bytes', Who 'driver' or 'APO' for the log. Its exit code
// into Code and its lines into Lines; False when it did not run at all. As the original user first, so
// that a DLL planted in {tmp} could at most run unelevated: through cmd.exe, which writes the
// output into a file, since ExecAsOriginalUser captures none. That works where the original user
// is the one who elevated, whose {tmp} it is. Elevated only where that run cannot start or cannot
// write its output into {tmp}, which is the over-the-shoulder case: {tmp} is then in the
// administrator's profile, which the original user cannot write (RunPlanElevated). A run as the
// original user that wrote its output without the helper's own line (the helper blocked, or a
// file another program of that user put in its place) is not run again elevated: the plan has not
// run. The helper restricts its own DLL search either way (rev 2 section 3.2.1).
function RunPlan(const Exe, Sha256, Who, Params: String; var Code: Integer;
  var Lines: TArrayOfString): Boolean;
var
  Helper, OutFile: String;
  Started, SkipOriginalUser: Boolean;
begin
  Result := False;
  SetArrayLength(Lines, 0);
  Helper := ExpandConstant('{tmp}\') + Exe;
  OutFile := ExpandConstant('{tmp}\plan.txt');
  try
    ExtractTemporaryFile(Exe);
  except
    Log('The ' + Who + ' helper could not be extracted: ' + GetExceptionMessage);
    Exit;
  end;
  DeleteFile(OutFile);
  SkipOriginalUser := False;
#ifdef CiServerDriverTest
  // CI's server build only: the runner's original user is the elevated one, so its run always
  // starts and RunPlanElevated would never run there (fix round 2 of wave 3a, R3).
  SkipOriginalUser := ExpandConstant('{param:CIFORCEELEVATEDPLAN|0}') = '1';
  if SkipOriginalUser then
    Log('CI: the plan as the original user is skipped (/CIFORCEELEVATEDPLAN=1)');
#endif
  Started := False;
  if not SkipOriginalUser then
  begin
    try
      // /d: no AutoRun command of the user's runs first.
      Started := ExecAsOriginalUser(ExpandConstant('{cmd}'), '/d /c ""' + Helper +
        '" ' + Params + ' > "' + OutFile + '" 2>&1"', ExpandConstant('{tmp}'), SW_HIDE,
        ewWaitUntilTerminated, Code);
    except
      Started := False;
      Log('The ' + Who + ' plan did not start as the original user: ' + GetExceptionMessage);
    end;
  end;
  if Started and FileExists(OutFile) then
  begin
    if LoadStringsFromFile(OutFile, Lines) and FromHelper(Lines) then
    begin
      Log('The ' + Who + ' plan ran as the original user: exit code ' + IntToStr(Code));
      LogLines(Who, Lines);
      Result := True;
    end
    else
    begin
      Log('The ' + Who + ' plan ran as the original user, but the helper said nothing (exit code ' +
        IntToStr(Code) + '): it is not run elevated');
      LogLines(Who, Lines);
      SetArrayLength(Lines, 0);
    end;
    Exit;
  end;
  if Started then
    Log('The ' + Who + ' plan could not write its output as the original user; running it elevated')
  else
    Log('The ' + Who + ' plan did not start as the original user; running it elevated');
  Result := RunPlanElevated(Exe, Sha256, Who, Params, Code, Lines);
end;

type
  // A helper's answer to "offer" about one task: its lines "setup.<Item>.<key>=<value>". What a
  // computer needs is the helper's knowledge alone; nothing here repeats it.
  TOffer = record
    // The task's name, which is the helper's name of the item too.
    Item: String;
    // Whether this computer can have it, and the helper's code of the reason when not.
    Offered: Boolean;
    Reason: String;
    // It is installed already, and what an install does with it when told nothing.
    Installed, DefaultOn: Boolean;
  end;

// Asks the helper about Offer.Item. A helper that does not run or finds nothing out offers nothing,
// and the installation goes on.
procedure AskOffer(const Exe, Sha256, Who: String; var Offer: TOffer);
var
  Code: Integer;
  Lines: TArrayOfString;
begin
  Offer.Offered := False;
  Offer.Reason := '';
  Offer.Installed := False;
  Offer.DefaultOn := False;
  if RunPlan(Exe, Sha256, Who, 'offer', Code, Lines) and (Code = 0) then
  begin
    Offer.Offered := PlanValue(Lines, Offer.Item + '.offered', 'any') = '1';
    Offer.Reason := PlanValue(Lines, Offer.Item + '.reason', 'any');
    Offer.Installed := PlanValue(Lines, Offer.Item + '.installed', 'any') = '1';
    Offer.DefaultOn := PlanValue(Lines, Offer.Item + '.default', 'any') = '1';
  end;
  if not Offer.Offered then
    Log('The task ' + Offer.Item + ' is not offered: ' + Offer.Reason);
end;

// The task's text: Text, and after it the reason where the helper refuses the item.
function OfferTaskText(const Offer: TOffer; const Text: String): String;
var
  Why: String;
begin
  Result := Text;
  if Offer.Offered then
    Exit;
  Why := 'WhyUnknown';
  if Offer.Reason = 'windows_10' then
    Why := 'WhyWindows11'
  else if (Offer.Reason = 'arm64') or (Offer.Reason = 'not_x64') then
    Why := 'WhyProcessor'
  else if Offer.Reason = 'smart_app_control' then
    Why := 'WhySmartAppControl'
  else if Offer.Reason = 'console_sid_missing' then
    Why := 'WhyNoUser'
  else if Offer.Reason = 'no_device' then
    Why := 'WhyNoDevice';
  Result := FmtMessage(CustomMessage('NotAvailable'), [Text, CustomMessage(Why)]);
end;

// The box of the task with this text (OfferTaskText's) on the tasks page: Ticked, or empty and grey
// where the item is refused, whatever /TASKS=, /MERGETASKS= or /LOADINF= ticked. Inno fills the
// list anew, every item enabled, each time the page comes up, so this runs each time as well.
procedure ShowOffer(const Offer: TOffer; const TaskText: String; Ticked: Boolean);
var
  I: Integer;
begin
  for I := 0 to WizardForm.TasksList.Items.Count - 1 do
    if WizardForm.TasksList.ItemCaption[I] = TaskText then
    begin
      WizardForm.TasksList.Checked[I] := Ticked and Offer.Offered;
      WizardForm.TasksList.ItemEnabled[I] := Offer.Offered;
    end;
end;

// ---------------------------------------------------------------------------- the driver, install
//
// FxSound LLC's FxSound Audio Enhancer driver (driver design rev 3 section 3.4; rev 2 sections
// 3.4.1-3.4.6). This script never installs or removes a driver itself: the helper
// crossfx-driver-setup.exe does, by its own decision table, and refuses to change anything while
// the original FxSound is installed. Here: whether the task is offered (the helper's read-only
// "plan --summary"), the pages that say why or show the driver's licences, and the helper's
// "install" once the files are in place (ssPostInstall), whose failure never fails the setup.
// The uninstaller's step is CurUninstallStepChanged's.
#ifdef Fxvad
const
  // DriverExit before the step ran, and when the helper did not start at all.
  DriverNotRun = -1;
  DriverHelperNotStarted = -2;
  NtWorkstation = 1;

var
  PlanDone, PlanOffered, DriverPageFilled: Boolean;
  // FxvadDeclined = 1 was in HKLM\SOFTWARE\CrossFX at start: the user removed or declined the
  // driver, so an upgrade's wizard leaves the task unticked unless the command line names it.
  DriverDeclined: Boolean;
  DriverDeclinedDword: Cardinal;
  // Whether the plan ran, and its exit code: 2, 7, 8 and 30 say that CrossFX's own device is
  // there, with its record or only its tag (rev 2 section 3.4.3 item 4), which DriverStep then
  // adopts, updates or repairs with "install --owned-only" whether or not the task is chosen.
  PlanRan: Boolean;
  PlanCode: Integer;
  // While the task is offered, the text below it; otherwise why it is not offered ('' in a silent
  // install, which shows no page).
  PlanText: String;
  PlanPage: TOutputMsgWizardPage;
  DriverPage: TOutputMsgMemoWizardPage;
  // The helper's exit code at ssPostInstall, DriverNotRun or DriverHelperNotStarted; the finish
  // page and GetCustomSetupExitCode read it, and DriverLines are its output lines.
  DriverExit: Integer;
  DriverLines: TArrayOfString;
  // Whether the step ran "install --owned-only" (CrossFX's record, the task not chosen).
  DriverOwnedOnly: Boolean;

// A silent install installs the driver only when the command line asks for it (OD2).
function SilentAsksDriver: Boolean;
begin
  Result := TaskSwitch('fxvad') = 1;
end;

function IsWorkstation: Boolean;
var
  Version: TWindowsVersion;
begin
  GetWindowsVersionEx(Version);
  Result := Version.ProductType = NtWorkstation;
end;

// Field Index (0, 1, 2) of an "other" value, "<problem>|<version, date>|<instance id>"; the last
// field is the rest of the line, since an instance id may hold anything.
function OtherField(const Value: String; Index: Integer): String;
var
  Rest: String;
  Bar, I: Integer;
begin
  Rest := Value;
  for I := 0 to Index - 1 do
  begin
    Bar := Pos('|', Rest);
    if Bar = 0 then
      Rest := ''
    else
      Rest := Copy(Rest, Bar + 1, Length(Rest));
  end;
  Bar := Pos('|', Rest);
  if (Index < 2) and (Bar > 0) then
    Result := Copy(Rest, 1, Bar - 1)
  else
    Result := Rest;
end;

// Whether the task is offered, and PlanText, decided once (DriverOffered's cache; Inno calls a
// task's Check more than once). Offered only where the helper would install a new device (plan
// exit 0), on a client edition of Windows, not on ARM64, and in a silent install only when asked
// for. Memory integrity decides nothing (OD23, design section 14). A silent install that does not
// ask for it still runs the read-only plan, for PlanRan and PlanCode: CrossFX's own device, with
// only its tag after an uninstall that kept it, is adopted, updated or repaired by any later setup
// (rev 2 section 3.4.3 item 4; DriverStep).
procedure DecidePlan;
var
  Code: Integer;
  Lines: TArrayOfString;
  Cable, Binds, Other, Problem: String;
  Asked: Boolean;
begin
  PlanOffered := False;
  PlanRan := False;
  PlanCode := -1;
  PlanText := '';
  Cable := ' ' + CustomMessage('FxvadCable');
  Asked := not WizardSilent or SilentAsksDriver;
  if not Asked then
    Log('A silent install without /MERGETASKS="fxvad": the driver is not offered');
  if IsArm64 then
  begin
    PlanText := CustomMessage('FxvadWhyArm') + Cable;
    Log('The driver is not offered: an ARM64 computer');
    Exit;
  end;
#ifndef CiServerDriverTest
  if not IsWorkstation then
  begin
    PlanText := CustomMessage('FxvadWhyServer') + Cable;
    Log('The driver is not offered: not a client edition of Windows');
    Exit;
  end;
#endif
  if not RunPlan('crossfx-driver-setup.exe', HelperSha256, 'driver', 'plan --summary', Code, Lines) then
  begin
    // Named, so that nothing is left half done and the user knows why (section 3.4.6).
    PlanText := CustomMessage('FxvadWhyHelper') + ' ' + CustomMessage('FxvadSmartAppControl') +
      Cable;
    Exit;
  end;
  PlanRan := True;
  PlanCode := Code;
  if not Asked then
    Exit;
  Binds := PlanValue(Lines, 'binds', 'any');
  case Code of
    0:
      begin
        PlanOffered := True;
        PlanText := CustomMessage('FxvadAbout');
        // "14.1.0.0, 2021-03-17" is said "14.1.0.0 (2021-03-17)".
        if Pos(', ', Binds) > 0 then
        begin
          StringChangeEx(Binds, ', ', ' (', True);
          Binds := Binds + ')';
        end;
        if Binds <> '' then
          PlanText := PlanText + ' ' + FmtMessage(CustomMessage('FxvadVersion'), [Binds]);
        PlanText := PlanText + ' ' + CustomMessage('FxvadRemoval') + ' ' +
          CustomMessage('FxvadWithout');
      end;
    2: PlanText := CustomMessage('FxvadWhyCurrent');
    3: PlanText := CustomMessage('FxvadWhyFxsound');
    5:
      begin
        Other := OtherField(PlanValue(Lines, 'other', 'working'), 1);
        if Other <> '' then
          Other := ' (' + Other + ')';
        PlanText := FmtMessage(CustomMessage('FxvadWhyOther'), [Other]);
      end;
    6:
      begin
        Other := PlanValue(Lines, 'other', 'broken');
        if Other = '' then
          Other := PlanValue(Lines, 'other', 'any');
        Problem := OtherField(Other, 0);
        if Problem <> '' then
          Problem := ' (' + FmtMessage(CustomMessage('FxvadProblemCode'), [Problem]) + ')';
        // (No line of [Code] may begin with a bracket: Inno would take it for a section.)
        Other := OtherField(Other, 2);
        PlanText := FmtMessage(CustomMessage('FxvadWhyOtherBroken'), [Other, Problem]) + Cable;
      end;
    7: PlanText := CustomMessage('FxvadWhyDisabled');
    8: PlanText := CustomMessage('FxvadWhyUpdate');
    11: PlanText := CustomMessage('FxvadWhyArm') + Cable;
    30: PlanText := CustomMessage('FxvadWhyRestart');
  else
    PlanText := CustomMessage('FxvadWhyUnknown') + Cable;
  end;
  if PlanOffered then
    Log('The driver is offered')
  else
    Log('The driver is not offered: plan exit code ' + IntToStr(Code));
end;

// The task's Check.
function DriverOffered: Boolean;
begin
  if not PlanDone then
  begin
    PlanDone := True;
    DecidePlan;
  end;
  Result := PlanOffered;
end;

// Whether CrossFX's own device or record is there, so that DriverStep runs "install --owned-only"
// when the task is not chosen: CrossFX's record exists, or the plan found CrossFX's device (exits
// 2, 7, 8 and 30), with its record or with only its tag, which an uninstall that kept the device
// leaves (rev 2 section 3.4.3 item 4: a later CrossFX setup recognises it, row 4). That run never
// creates a device; it rebuilds the record from the tag, then updates, repairs or commits.
function OwnedOnlyWanted: Boolean;
begin
  if not PlanDone then
    DriverOffered;
  Result := CrossFxRecordExists or
    (PlanRan and ((PlanCode = 2) or (PlanCode = 7) or (PlanCode = 8) or (PlanCode = 30)));
end;

// The package's Check (1.2.1): installed with CrossFX on every non-ARM64 machine, chosen or
// not, so that "Install driver" in Settings can install the driver later; the task decides only
// whether the driver itself is installed now (DriverStep).
function DriverPackageWanted: Boolean;
begin
  Result := not IsArm64;
end;

// Text as RTF: the three special characters escaped, everything outside ASCII as \uN? (RTF's
// signed 16-bit code units; the default \uc1 skips the "?").
function RtfText(const S: String): String;
var
  I, C: Integer;
begin
  Result := '';
  for I := 1 to Length(S) do
  begin
    C := Ord(S[I]);
    if (S[I] = '\') or (S[I] = '{') or (S[I] = '}') then
      Result := Result + '\' + S[I]
    else if C > 127 then
    begin
      if C > 32767 then
        C := C - 65536;
      Result := Result + '\u' + IntToStr(C) + '?';
    end
    else
      Result := Result + S[I];
  end;
end;

function IsAsciiLetter(C: Char): Boolean;
begin
  Result := ((C >= 'a') and (C <= 'z')) or ((C >= 'A') and (C <= 'Z'));
end;

// Where the body of the RTF document L begins: past "{\rtf1", the header's control words and its
// groups ({\fonttbl}, {\colortbl}, {\*\generator}, ...), at the first \pard, \par, \plain or \sectd,
// text or control symbol at the document's own level. 0 when L is no RTF or has no body.
function RtfBodyStart(const L: String): Integer;
var
  I, Depth, Start: Integer;
  Word: String;
begin
  Result := 0;
  if Copy(L, 1, 5) <> '{\rtf' then
    Exit;
  I := 2;
  Depth := 1;
  while I <= Length(L) do
  begin
    if L[I] = '{' then
    begin
      Depth := Depth + 1;
      I := I + 1;
    end
    else if L[I] = '}' then
    begin
      Depth := Depth - 1;
      if Depth = 0 then
        Exit;
      I := I + 1;
    end
    else if L[I] = '\' then
    begin
      Start := I;
      I := I + 1;
      Word := '';
      while (I <= Length(L)) and IsAsciiLetter(L[I]) do
      begin
        Word := Word + L[I];
        I := I + 1;
      end;
      if Word = '' then
      begin
        // A control symbol: \' and two hex digits, or one character (\{, \}, \\, \*, \~, ...).
        if (Depth = 1) and (I <= Length(L)) and (L[I] <> '*') then
        begin
          Result := Start;
          Exit;
        end;
        if (I <= Length(L)) and (L[I] = '''') then
          I := I + 3
        else
          I := I + 1;
      end
      else
      begin
        if (Depth = 1) and ((Word = 'pard') or (Word = 'par') or (Word = 'plain') or
          (Word = 'sectd')) then
        begin
          Result := Start;
          Exit;
        end;
        // Its numeric parameter and the one space that ends it.
        if (I <= Length(L)) and (L[I] = '-') then
          I := I + 1;
        while (I <= Length(L)) and (L[I] >= '0') and (L[I] <= '9') do
          I := I + 1;
        if (I <= Length(L)) and (L[I] = ' ') then
          I := I + 1;
      end;
    end
    else if (L[I] = #13) or (L[I] = #10) or (L[I] = ' ') then
      I := I + 1
    else
    begin
      if Depth = 1 then
      begin
        Result := I;
        Exit;
      end;
      I := I + 1;
    end;
  end;
end;

// The driver page's text: the lead paragraph (the source and the AGPL), NOTICE.txt, then
// license.rtf (rev 2 section 3.4.1, design section 12.4), as one RTF document: the first two are
// put in at the start of license.rtf's body. A license.rtf that is no RTF is shown as text.
function DriverPageRtf: String;
var
  Notice: TArrayOfString;
  Raw: AnsiString;
  Licence, Body: String;
  I, At: Integer;
begin
  Body := FmtMessage(CustomMessage('FxvadPageLead'), ['{#FxvadSourceTag}', '{#FxvadSourceCommit}']);
  Body := '\pard\plain\fs18 ' + RtfText(Body) + '\par\par' + #13#10;
  ExtractTemporaryFile('NOTICE.txt');
  if LoadStringsFromFile(ExpandConstant('{tmp}\NOTICE.txt'), Notice) then
    for I := 0 to GetArrayLength(Notice) - 1 do
      Body := Body + RtfText(Notice[I]) + '\par' + #13#10;
  Body := Body + '\par' + #13#10;
  ExtractTemporaryFile('license.rtf');
  if not LoadStringFromFile(ExpandConstant('{tmp}\license.rtf'), Raw) then
    Raw := '';
  Licence := String(Raw);
  At := RtfBodyStart(Licence);
  if At > 0 then
    Result := Copy(Licence, 1, At - 1) + Body + Copy(Licence, At, Length(Licence))
  else
  begin
    StringChangeEx(Licence, #13#10, #10, True);
    Result := '{\rtf1\ansi\deff0{\fonttbl{\f0 Segoe UI;}}' + Body;
    At := Pos(#10, Licence);
    while Licence <> '' do
    begin
      if At = 0 then
        At := Length(Licence) + 1;
      Result := Result + RtfText(Copy(Licence, 1, At - 1)) + '\par' + #13#10;
      Licence := Copy(Licence, At + 1, Length(Licence));
      At := Pos(#10, Licence);
    end;
    Result := Result + '}';
  end;
end;

procedure CreateDriverPages;
begin
  DriverExit := DriverNotRun;
  // After the licence page and before the tasks: why the task is not offered, shown only then.
  PlanPage := CreateOutputMsgPage(wpLicense, CustomMessage('FxvadPlanCaption'),
    CustomMessage('FxvadPlanDescription'), '');
  // After the tasks, while the task is chosen: the driver's notice and licences.
  DriverPage := CreateOutputMsgMemoPage(wpSelectTasks, CustomMessage('FxvadPageCaption'),
    CustomMessage('FxvadPageDescription'), CustomMessage('FxvadPageSubCaption'), '');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if PageID = PlanPage.ID then
    Result := DriverOffered or (PlanText = '')
  else if PageID = DriverPage.ID then
    Result := not WizardIsTaskSelected('fxvad');
end;
#endif

// ------------------------------------------------------------------------------- the APO, its task

var
  Apo: TOffer;
  ApoAsked, ApoPageShown: Boolean;
  // The box as it was last seen, and whether the user or the command line has said anything of it;
  // until then it follows the helper's default and the driver's box.
  ApoTicked, ApoTouched: Boolean;
  // The user's tick was carried out (ApoInstallStep), for the last page.
  ApoDone: Boolean;
  TasksLabel: TNewStaticText;

// The task's text, for its {code:...}, and with it the helper's one question. A silent install
// shows no page and asks nothing: "register --from-installer" refuses such a computer itself.
function ApoTaskText(Param: String): String;
begin
  Result := CustomMessage('ApoTask');
  if WizardSilent then
    Exit;
  if not ApoAsked then
  begin
    ApoAsked := True;
    Apo.Item := 'apo';
    AskOffer('crossfx-apo-setup.exe', ApoHelperSha256, 'APO', Apo);
  end;
  Result := OfferTaskText(Apo, Result);
end;

// Whether CrossFX will play through the driver as far as is known now: its task is ticked, or its
// device is there already (the plan's exits 2, 8 and 30).
function DriverPlays: Boolean;
begin
#ifdef Fxvad
  Result := WizardIsTaskSelected('fxvad') or
    (PlanRan and ((PlanCode = 2) or (PlanCode = 8) or (PlanCode = 30)));
#else
  Result := False;
#endif
end;

// The box, each time the tasks page comes up and each time the driver's box changes: what the user
// or the command line said; else ticked over an installed APO, and otherwise as an install does by
// itself, which leaves the APO out beside a driver that plays.
procedure ShowApoTask;
begin
  if not ApoTouched then
    ApoTicked := Apo.Installed or (Apo.DefaultOn and not DriverPlays);
  ShowOffer(Apo, ApoTaskText(''), ApoTicked);
end;

procedure TasksClicked(Sender: TObject);
begin
  if WizardIsTaskSelected('apo') <> ApoTicked then
  begin
    ApoTicked := not ApoTicked;
    ApoTouched := True;
  end
  else
    ShowApoTask;
end;

// Below the list: what the driver and the APO are, while each is offered.
procedure ShowTasksText;
var
  Text: String;
begin
  Text := '';
  if Apo.Offered then
  begin
    Text := CustomMessage('ApoAbout');
    if Apo.Installed then
      Text := Text + ' ' + CustomMessage('ApoStays');
  end;
#ifdef Fxvad
  if DriverOffered then
  begin
    if Apo.DefaultOn and not Apo.Installed then
      Text := Text + ' ' + CustomMessage('ApoFallback');
    if Text <> '' then
      Text := #13#10#13#10 + Text;
    Text := PlanText + Text;
  end;
#endif
  if Text = '' then
    Exit;
  TasksLabel := TNewStaticText.Create(WizardForm);
  TasksLabel.Parent := WizardForm.SelectTasksPage;
  TasksLabel.AutoSize := False;
  TasksLabel.WordWrap := True;
  TasksLabel.Left := WizardForm.TasksList.Left;
  TasksLabel.Width := WizardForm.TasksList.Width;
  TasksLabel.Caption := Text;
  TasksLabel.AdjustHeight;
  TasksLabel.Top := WizardForm.TasksList.Top + WizardForm.TasksList.Height - TasksLabel.Height;
  WizardForm.TasksList.Height := WizardForm.TasksList.Height - TasksLabel.Height - ScaleY(8);
end;

// The tasks page comes up (after SetTaskDefaults, which may untick the driver).
procedure ShowTasksPage;
begin
  if not ApoPageShown then
  begin
    ApoPageShown := True;
    ApoTicked := WizardIsTaskSelected('apo');
    ApoTouched := ApoTicked or (TaskWord('apo', -1) = 0);
    WizardForm.TasksList.OnClickCheck := @TasksClicked;
    ShowTasksText;
  end;
  ShowApoTask;
end;

// The helper's --apo for the user's choice, '' where nothing was said: the helper then decides as
// it did before there was a task, so a driver that could not be installed still leaves the APO.
function ApoChoice: String;
begin
  Result := '';
  if WizardSilent then
  begin
    if WizardIsTaskSelected('apo') then
      Result := ' --apo=on'
    else if TaskWord('apo', -1) = 0 then
      Result := ' --apo=off';
  end
  else if not Apo.Offered then
    Result := ' --apo=keep'
  else if WizardIsTaskSelected('apo') then
    Result := ' --apo=on'
  else if ApoTouched then
    Result := ' --apo=off';
end;

#ifdef Fxvad
// The finish page's one sentence for the driver step's outcome (rev 2 section 3.4.2, design
// section 3.4): '' when there is nothing to say (a silent install without the driver, which shows
// no page anyway). "Not chosen" says the cable (OD29); the APO step runs separately in 1.2.0.
function DriverOutcome: String;
var
  Cable, Action, Reason: String;
begin
  Result := '';
  Cable := ' ' + CustomMessage('FxvadCable');
  Reason := '';
  // "install --owned-only" that found nothing of CrossFX's (exit 2 with setup.action=none, the
  // helper's row 11): a stale record it deleted, say. Not "up to date", and nothing stays.
  if DriverOwnedOnly and (DriverExit = 2) and (PlanValue(DriverLines, 'action', 'any') = 'none') then
  begin
    if PlanOffered then
      Result := CustomMessage('FxvadNotChosen') + Cable
    else
      Result := PlanText;
    Exit;
  end;
  case DriverExit of
    DriverNotRun:
      if PlanOffered then
        Result := CustomMessage('FxvadNotChosen') + Cable
      else
        // Not offered: the reason the plan page gave (it says the cable where that applies).
        Result := PlanText;
    0:
      begin
        Action := PlanValue(DriverLines, 'action', 'any');
        if Action = 'update' then
          Result := CustomMessage('FxvadDoneUpdated')
        else if Action = 'repair' then
          Result := CustomMessage('FxvadDoneRepaired')
        else
          Result := CustomMessage('FxvadDoneInstalled');
        if HasLine(DriverLines, 'E5: the audio services do not run; the endpoint check is skipped') then
          Result := Result + ' ' + CustomMessage('FxvadDoneAudioStopped');
      end;
    2: Result := CustomMessage('FxvadWhyCurrent');
    3: Result := CustomMessage('FxvadWhyFxsound');
    5: Result := FmtMessage(CustomMessage('FxvadWhyOther'), ['']);
    6: Result := CustomMessage('FxvadDoneOtherBroken') + Cable;
    7: Result := CustomMessage('FxvadWhyDisabled');
    30: Result := CustomMessage('FxvadDoneRestart');
    12: Reason := CustomMessage('FxvadReasonDamaged');
    10: Reason := CustomMessage('FxvadReasonRefused');
    11: Reason := CustomMessage('FxvadReasonArch');
    4, 8, 9, 20: Reason := CustomMessage('FxvadReasonFailed');
    DriverHelperNotStarted:
      Result := FmtMessage(CustomMessage('FxvadFailed'), [CustomMessage('FxvadReasonHelper')]) +
        ' ' + CustomMessage('FxvadSmartAppControl') + Cable;
    21: Result := CustomMessage('FxvadRollbackIncomplete');
  else
    // 13, the time limit, or an abnormal end: the record lets the next run finish or undo it.
    Result := CustomMessage('FxvadNotFinished');
  end;
  if Reason <> '' then
    Result := FmtMessage(CustomMessage('FxvadFailed'), [Reason]) + Cable;
  // An upgrade on which the task was offered and not chosen, and the run found CrossFX's device:
  // it stays (rev 2 section 3.4.4); unticking the task removes nothing. (Exit 2 here is that
  // device up to date: "nothing of CrossFX's" returned above.)
  if DriverOwnedOnly and PlanOffered and ((DriverExit = 0) or (DriverExit = 2) or (DriverExit = 30)) then
    Result := Result + ' ' + CustomMessage('FxvadStays');
end;

// The outcome sentence on the finish page, before "Click Finish" (after the restart question's
// page text, before it), and the controls below the text moved down by the height it adds.
procedure ShowDriverOutcome;
var
  Outcome, Caption, Click: String;
  At, Delta: Integer;
begin
  Outcome := DriverOutcome;
  if ApoDone then
  begin
    // The user's own tick was carried out: CrossFX needs no virtual cable then.
    StringChangeEx(Outcome, ' ' + CustomMessage('FxvadCable'), '', True);
    Outcome := Trim(Outcome + ' ' + CustomMessage('ApoDone'));
  end;
  Log('The finish page''s driver sentence: ' + Outcome);
  if Outcome = '' then
    Exit;
  Caption := WizardForm.FinishedLabel.Caption;
  Click := SetupMessage(msgClickFinish);
  At := Pos(Click, Caption);
  if At > 0 then
    Caption := Copy(Caption, 1, At - 1) + Outcome + #13#10#13#10 + Copy(Caption, At, Length(Caption))
  else
    Caption := Outcome + #13#10#13#10 + Caption;
  WizardForm.FinishedLabel.Caption := Caption;
  Delta := WizardForm.FinishedLabel.AdjustHeight;
  WizardForm.RunList.Top := WizardForm.RunList.Top + Delta;
  WizardForm.YesRadio.Top := WizardForm.YesRadio.Top + Delta;
  WizardForm.NoRadio.Top := WizardForm.NoRadio.Top + Delta;
end;
#endif

// The driver step's outcome for the APO helper's --driver-outcome: this run's exit code, or
// not_run when the driver step did not run (not offered, task unticked, or no driver helper).
function DriverStepOutcomeArg: String;
begin
#ifdef Fxvad
  if (DriverExit = DriverNotRun) or (DriverExit = DriverHelperNotStarted) then
    Result := 'not_run'
  else
    Result := IntToStr(DriverExit);
#else
  Result := 'not_run';
#endif
end;

// The APO install step, after the driver step in ssPostInstall (R4-D43): every x64 edition
// install starts the helper, not as the original user (the setup runs elevated), hidden, waited
// for. Its failure never fails the setup.
procedure ApoInstallStep;
var
  Params, RunId: String;
  Code: Integer;
  Lines: TArrayOfString;
begin
  if IsArm64 then
  begin
    Log('The APO step is skipped: an ARM64 computer');
    Exit;
  end;
  if not FileExists(ExpandConstant('{app}\crossfx-apo-setup.exe')) then
  begin
    Log('The APO step is skipped: crossfx-apo-setup.exe is not in ' + ExpandConstant('{app}'));
    Exit;
  end;
  RunId := NewApoRunId;
  Params := 'register --from-installer --driver-outcome=' + DriverStepOutcomeArg +
    ' --record-id=' + RunId;
  Params := Params + ApoChoice;
  WizardForm.StatusLabel.Caption := CustomMessage('ApoInstalling');
  if RunApoHelper(Params, Code, Lines) then
  begin
    ApoDone := (Code = 0) and WizardIsTaskSelected('apo');
    if (Code <> 0) and (Code <> 2) then
      Log('The APO step ended with exit code ' + IntToStr(Code) + '; CrossFX''s first start reports it')
  end
  else
    Log('The APO step did not run: the helper did not start');
end;

// ------------------------------------------------------------ the wizard's own events, both forms

procedure InitializeWizard;
begin
  EarlierStartMenu := GetPreviousData('StartMenuTask', '');
  EarlierDriver := GetPreviousData('FxvadTask', '');
#ifdef Fxvad
  DriverDeclined := False;
  if RegQueryDWordValue(HKLM64, CrossFxKey, FxvadDeclinedValue, DriverDeclinedDword) then
    DriverDeclined := DriverDeclinedDword <> 0;
  CreateDriverPages;
#endif
end;

// The choices an earlier setup was given, on the tasks page. Inno shows every task at its own
// default (UsePreviousTasks=no), after what /TASKS= or /MERGETASKS= says: here a Start menu
// shortcut or a driver that was declined before is unticked again, unless the command line says
// something of it (fix round 1 of wave 3a, pa6). On a first install and over 1.0, which kept no
// choice, both stay ticked (design section 3.4, "Upgrades from 1.0": no pinning of the cable,
// OD22).
procedure SetTaskDefaults;
begin
  if TaskDefaultsSet then
    Exit;
  TaskDefaultsSet := True;
  if WizardSilent then
    Exit;
  if StartMenuDeclined then
    WizardSelectTasks('!startmenuicon');
#ifdef Fxvad
  if DriverOffered and ((EarlierDriver = 'no') or DriverDeclined) and (TaskSwitch('fxvad') = -1) then
  begin
    Log('The driver was declined or removed before: its task is not ticked');
    WizardSelectTasks('!fxvad');
  end;
#endif
end;

// The two choices kept for the next upgrade. The driver's: when it was offered, what the user
// chose; when it was not, the earlier choice, carried over.
procedure RegisterPreviousData(PreviousDataKey: Integer);
var
  Choice: String;
begin
  if WizardIsTaskSelected('startmenuicon') and StartMenuWanted then
    SetPreviousData(PreviousDataKey, 'StartMenuTask', 'yes')
  else
    SetPreviousData(PreviousDataKey, 'StartMenuTask', 'no');
  Choice := EarlierDriver;
#ifdef Fxvad
  if PlanOffered then
  begin
    if WizardIsTaskSelected('fxvad') then
      Choice := 'yes'
    else
      Choice := 'no';
  end;
#endif
  if Choice <> '' then
    SetPreviousData(PreviousDataKey, 'FxvadTask', Choice);
end;

#ifdef Fxvad
// The driver's pages as they come up: the texts known only now go into their labels, and
// AdjustHeight makes each label as high as its wrapped text at this font, language and DPI (it
// returns the change); without it a label keeps the height of the text it was created with.
procedure ShowDriverPage(CurPageID: Integer);
begin
  if CurPageID = PlanPage.ID then
  begin
    PlanPage.MsgLabel.Caption := PlanText;
    PlanPage.MsgLabel.AdjustHeight;
  end
  else if CurPageID = wpFinished then
    ShowDriverOutcome
  else if (CurPageID = DriverPage.ID) and not DriverPageFilled then
  begin
    DriverPageFilled := True;
    DriverPage.RichEditViewer.RTFText := DriverPageRtf;
  end;
end;
#endif

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectTasks then
  begin
    SetTaskDefaults;
    if not WizardSilent then
      ShowTasksPage;
  end;
#ifdef Fxvad
  ShowDriverPage(CurPageID);
#endif
end;

#ifdef Fxvad
// The helper writes FxvadOutcome at the end of every run that passes its place check. One that
// never started (Smart App Control, security software) or was refused before that check (exit 10)
// writes none, and DriverStep deleted the earlier one. Then this records the helper's own "failed,
// nothing left" (20, crossfx_core::fxvad::OUTCOME_INSTALLER_FAILED), so that CrossFX's first start
// shows install_failed for entry 3 instead of nothing (fix round 2 of wave 3a, R2). The code only:
// Inno's script cannot write a REG_QWORD, and nothing reads FxvadOutcomeTime for a failure.
procedure RecordFailureIfUnrecorded;
begin
  if RegValueExists(HKLM64, CrossFxKey, 'FxvadOutcome') then
    Exit;
  if RegWriteDWordValue(HKLM64, CrossFxKey, 'FxvadOutcome', 20) then
    Log('The helper left no FxvadOutcome for this run: 20 (failed) is recorded for CrossFX''s first start')
  else
    Log('The helper left no FxvadOutcome for this run, and 20 (failed) could not be recorded');
end;

// The driver step, once CrossFX's files are in place (rev 2 sections 3.4.2, 3.4.5): the helper's
// "install" for a chosen task, "install --owned-only" where CrossFX's record or device is there
// (OwnedOnlyWanted: an upgrade updates or repairs that device and adopts one with only its tag,
// and never creates one), else nothing. Elevated, from {app}: never as the original user. Its
// output goes into the setup log; it is its own transaction, and its failure leaves CrossFX
// installed (GetCustomSetupExitCode says so). In 1.2.0 ApoInstallStep runs right after it in
// ssPostInstall (R4-D43).
procedure DriverStep;
var
  Params: String;
  Code: Integer;
begin
  if WizardIsTaskSelected('fxvad') then
    Params := 'install'
  else if OwnedOnlyWanted then
  begin
    Params := 'install --owned-only';
    DriverOwnedOnly := True;
  end
  else
  begin
    Log('The driver step does nothing: the task is not chosen and nothing of CrossFX''s is there');
    Exit;
  end;
  // The helper writes its outcome at the end of every run that passes its place check. One that
  // does not start (Smart App Control, security software) writes none, so an earlier run's value
  // must not stand for this one (fix round 1 of wave 3a, pa7).
  RegDeleteValue(HKLM64, CrossFxKey, 'FxvadOutcome');
  RegDeleteValue(HKLM64, CrossFxKey, 'FxvadOutcomeTime');
  WizardForm.StatusLabel.Caption := CustomMessage('FxvadInstalling');
  if RunHelper(Params, Code, DriverLines) then
    DriverExit := Code
  else
    DriverExit := DriverHelperNotStarted;
  RecordFailureIfUnrecorded;
end;

// Exit 30: the device starts after a restart.
function NeedRestart: Boolean;
begin
  Result := DriverExit = 30;
end;

// The setup's own exit code when the driver step failed, so that silent installs and CI can tell
// (rev 2 section 3.4.2): 100 failed, and nothing of it was left (helper exits 20, 12 and 10, or the
// helper did not start); 101 the rollback is incomplete (21); 102 not finished (13, the time limit;
// also any code outside the helper's table, an abnormal end, after which the record lets the next
// run finish or undo it as after 13). 0 otherwise: done, nothing to do, or not offered.
function GetCustomSetupExitCode: Integer;
begin
  case DriverExit of
    DriverNotRun, 0, 2, 3, 5, 6, 7, 30:
      Result := 0;
    21:
      Result := 101;
    DriverHelperNotStarted, 4, 8, 9, 10, 11, 12, 20:
      Result := 100;
  else
    Result := 102;
  end;
end;
#endif

// For the upgrade's cleanup below: whether the file named Name, which FindFirst found for the mask
// Kind (here in lower case), is of that kind by its own name. Every preset the stores list and
// every notice is, so whatever an earlier version left over of either still goes.
//
// * Its name matches the mask. FindFirst asks Windows, which matches the wildcard against the
//   short 8.3 name it gives a long name as well, as it does on the system drive by default, and by
//   the rules of DOS: *.fac finds a Flat.fac_orig kept by hand by its short name, FLAT~1.FAC, and
//   COPYING.* finds a COPYING without an extension. WildcardMatch does not ignore case, so both
//   sides are lowercased, the name by Lowercase: it folds A-Z alone, as the stores do, and changes
//   nothing else. AnsiLowercase goes through the ANSI code page, which makes a full stop of a
//   look-alike (U+FF0E), and Flat.fac<U+FF0E>fac, no preset, was deleted as a Flat.fac.fac.
// * It is more than an extension. The stores and the self-test take a preset by its extension as
//   Rust's Path::extension gives it, and a name whose only dot is its first character has none:
//   .fac and .toml are never listed, ..fac and .x.toml are. No name COPYING.* or OFL.* matches is
//   only an extension.
// * It does not end in a space or a dot. Windows' path rules drop those from the end of a name, so
//   only a \\?\ path can make such a file, and none of the package's is one; and DeleteFile, whose
//   name goes through those rules, would remove another file: for a 'COPYING.rnnoise ', the
//   COPYING.rnnoise its licence requires to ship with the binary; for a 'COPYING. ', a COPYING
//   without an extension, which the first rule keeps.
function OfKind(const Name, Kind: String): Boolean;
var
  Last: String;
begin
  Last := Copy(Name, Length(Name), 1);
  Result := WildcardMatch(Lowercase(Name), Kind) and
    ((Copy(Name, 1, 1) <> '.') or (Pos('.', Copy(Name, 2, Length(Name))) > 0)) and
    (Last <> ' ') and (Last <> '.');
end;

// What an earlier version installed and this one does not ship: a preset dropped or renamed since,
// a licence of something no longer built in. Setup installs over the old version instead of
// uninstalling it first, and the stores list every .fac and .toml in these folders, so a file left
// over would be a factory preset for good — or, renamed with the same name inside, the one listed
// in place of the new copy. Removed, the folder holds what this version ships, as after an upgrade
// of the .msi.
//
// Only once the installation has succeeded (ssPostInstall), and only the files this version does
// not ship. An installation that fails or is cancelled part-way is rolled back, which deletes every
// file it copied that was not there before it started: had the old presets been cleared first, as
// [InstallDelete] clears them, the new copies would count as new and go with the rollback, leaving
// no presets at all. Only the package's own kinds of file in the package's own folders, too: the
// folder is always Program Files\CrossFX (PrepareToInstall), user presets are kept under
// %APPDATA%, never here, and the uninstaller and its log are left alone. A file is of the kind by
// its own name (OfKind, above), and a name is compared without regard to case, as NTFS compares
// it, so that no shipped file is taken for another.
// Dir is the installation's folder with a backslash, Folder one of its folders, Mask the kind.
procedure RemoveLeftovers(const Dir, Folder, Mask: String);
var
  Found: TFindRec;
  Shipped, Kind, Relative: String;
begin
  Shipped := AnsiLowercase(ShippedFiles);
  Kind := AnsiLowercase(Mask);
  if not FindFirst(Dir + Folder + Mask, Found) then
    Exit;
  try
    repeat
      Relative := Folder + Found.Name;
      if (Found.Attributes and FILE_ATTRIBUTE_DIRECTORY = 0) and OfKind(Found.Name, Kind) and
        (Pos('|' + AnsiLowercase(Relative) + '|', Shipped) = 0) then
      begin
        if DeleteFile(Dir + Relative) then
          Log('Removed ' + Relative + ', which this version does not ship')
        else
          Log('Could not remove ' + Relative + ', which this version does not ship');
      end;
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

// The folders here are the ones the preprocessor lists the shipped files of (Shipped, at the top):
// one cleaned here and not listed there would lose every file in it.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Dir: String;
begin
  if CurStep = ssPostInstall then
  begin
    Dir := ExpandConstant('{app}\');
    RemoveLeftovers(Dir, 'presets\Factsoft\', '*.fac');
    RemoveLeftovers(Dir, 'presets\BonusPresets\', '*.fac');
    RemoveLeftovers(Dir, 'presets\Input\', '*.toml');
    RemoveLeftovers(Dir, '', 'COPYING.*');
    RemoveLeftovers(Dir, '', 'OFL.*');
    RemoveLeftovers(Dir, '', 'UFL.*');
    RemoveLeftovers(Dir, '', 'MIT.*');
#ifdef Fxvad
    // Never touched by RemoveLeftovers: drivers\ is not one of its folders.
    DriverStep;
    // A driver that was offered and not chosen is recorded as declined in HKLM\SOFTWARE\CrossFX
    // (crossfx_core::fxvad::FXVAD_DECLINED): CrossFX shows no reminder and an upgrade leaves the
    // task unticked. A chosen task that installed the driver clears it in the helper.
    if PlanOffered and not WizardIsTaskSelected('fxvad') then
    begin
      if RegWriteDWordValue(HKLM64, CrossFxKey, FxvadDeclinedValue, 1) then
      begin
        if RegQueryDWordValue(HKLM64, CrossFxKey, FxvadDeclinedValue, DriverDeclinedDword) and
           (DriverDeclinedDword = 1) then
          Log('The driver was not chosen: the declined marker is recorded')
        else
          Log('The driver was not chosen, and the declined marker did not read back as 1');
      end
      else
        Log('The driver was not chosen, and the declined marker could not be recorded');
    end;
#endif
    ApoInstallStep;
  end;
end;

// Closing a running CrossFX before the uninstaller removes anything: CloseRunningProgram and
// what it uses, down to CurUninstallStepChanged.
//
// A running CrossFX has crossfx.exe loaded, which cannot be deleted, and it would go on
// playing with its presets deleted from under it, so it is closed first. With the Restart Manager,
// as Setup's CloseApplications closes it for an upgrade and Windows Installer for the .msi: the
// program is asked to end as at log-off, which CrossFX answers as Exit in its menu does,
// giving the default playback device back first.
//
// Only this installation's crossfx.exe running in this session is closed. A first Restart Manager
// session lists every process that has the file open; the ones that run it in this session are
// registered again, by process, in a second one, and only that one is shut down. The first, shut
// down, would also close whatever else has the file open, Explorer reading its icon say, which
// nothing would start again; and with a copy in another user's session in its list, which cannot
// be closed from here (a reboot reason), it would close nothing at all, this session's copy
// included (ERROR_FAIL_NOACTION_REBOOT). FxSound LLC's FxSound.exe, which may be running too, is
// another file and never listed. Not forced: whatever keeps crossfx.exe open is left with it, and
// the file goes when Windows restarts (uninsrestartdelete), which the question says beforehand.
const
  // RM_REBOOT_REASON: nothing keeps the session's processes from being shut down.
  RmRebootReasonNone = 0;
  ProcessQueryLimitedInformation = $1000;
  // The length of the two lists below. A file in use by more processes than that has none closed.
  RmListLength = 16;

type
  // RM_UNIQUE_PROCESS: a process id and the process's start time, a FILETIME, which tells it from a
  // later process given the same id.
  TRmUniqueProcess = record
    ProcessId: Cardinal;
    StartTimeLow: Cardinal;
    StartTimeHigh: Cardinal;
  end;
  // RM_PROCESS_INFO, 668 bytes: the two names have room for CCH_RM_MAX_APP_NAME and
  // CCH_RM_MAX_SVC_NAME characters and a null. Every field is a whole number of four-byte words
  // long, so the record has no padding for Pascal Script to lay out otherwise than the API.
  TRmProcessInfo = record
    Process: TRmUniqueProcess;
    AppName: array[0..255] of Char;
    ServiceShortName: array[0..63] of Char;
    ApplicationType: Cardinal;
    AppStatus: Cardinal;
    TSSessionId: Cardinal;
    Restartable: Cardinal;
  end;
  TRmProcessList = array[0..15] of TRmProcessInfo;
  TRmUniqueProcessList = array[0..15] of TRmUniqueProcess;

var
  // Whether CrossFX may be running in another session, which the uninstaller cannot close: the
  // driver step then keeps CrossFX's device ("forget", rev 2 sections 3.4.3 and 4.7). Also set
  // when the Restart Manager could not list everything that has crossfx.exe open.
  CrossFxElsewhere: Boolean;

// The Restart Manager, and what tells which program a process runs and in which session. FileNames
// is the API's array of string pointers, which is how Pascal Script passes a TArrayOfString; a
// list passed by reference is the pointer to its first element, and a pointer passed as 0 is null.
// RmRegisterResources is declared twice, for the file and for processes.
function RmStartSession(var SessionHandle: Cardinal; SessionFlags: Cardinal;
  SessionKey: String): Cardinal;
  external 'RmStartSession@rstrtmgr.dll stdcall delayload uninstallonly';
function RmRegisterFile(SessionHandle: Cardinal; FileCount: Cardinal;
  FileNames: TArrayOfString; ApplicationCount: Cardinal; Applications: Cardinal;
  ServiceCount: Cardinal; ServiceNames: Cardinal): Cardinal;
  external 'RmRegisterResources@rstrtmgr.dll stdcall delayload uninstallonly';
function RmRegisterProcesses(SessionHandle: Cardinal; FileCount: Cardinal; FileNames: Cardinal;
  ApplicationCount: Cardinal; var Applications: TRmUniqueProcessList; ServiceCount: Cardinal;
  ServiceNames: Cardinal): Cardinal;
  external 'RmRegisterResources@rstrtmgr.dll stdcall delayload uninstallonly';
function RmGetList(SessionHandle: Cardinal; var ProcInfoNeeded: Cardinal; var ProcInfo: Cardinal;
  var AffectedApps: TRmProcessList; var RebootReasons: Cardinal): Cardinal;
  external 'RmGetList@rstrtmgr.dll stdcall delayload uninstallonly';
function RmShutdown(SessionHandle: Cardinal; ActionFlags: Cardinal;
  StatusCallback: Cardinal): Cardinal;
  external 'RmShutdown@rstrtmgr.dll stdcall delayload uninstallonly';
function RmEndSession(SessionHandle: Cardinal): Cardinal;
  external 'RmEndSession@rstrtmgr.dll stdcall delayload uninstallonly';
function GetCurrentProcessId(): Cardinal;
  external 'GetCurrentProcessId@kernel32.dll stdcall uninstallonly';
function ProcessIdToSessionId(ProcessId: Cardinal; var SessionId: Cardinal): Cardinal;
  external 'ProcessIdToSessionId@kernel32.dll stdcall uninstallonly';
function OpenProcess(DesiredAccess: Cardinal; InheritHandle: Cardinal;
  ProcessId: Cardinal): Cardinal;
  external 'OpenProcess@kernel32.dll stdcall uninstallonly';
function QueryFullProcessImageName(Process: Cardinal; Flags: Cardinal; ExeName: String;
  var Size: Cardinal): Cardinal;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall uninstallonly';
function CloseHandle(Handle: Cardinal): Cardinal;
  external 'CloseHandle@kernel32.dll stdcall uninstallonly';

// Whether process ProcessId runs Exe. One this uninstaller may not ask is taken to run another
// program. Paths are compared without regard to case, as NTFS compares them.
function RunsProgram(ProcessId: Cardinal; const Exe: String): Boolean;
var
  Process, Size: Cardinal;
  Image: String;
begin
  Result := False;
  Process := OpenProcess(ProcessQueryLimitedInformation, 0, ProcessId);
  if Process = 0 then
    Exit;
  try
    // In characters, with the terminating null: the longest path Windows has.
    Size := 32768;
    Image := StringOfChar(' ', Size);
    if QueryFullProcessImageName(Process, 0, Image, Size) <> 0 then
      Result := AnsiLowercase(Copy(Image, 1, Size)) = AnsiLowercase(Exe);
  finally
    CloseHandle(Process);
  end;
end;

// The name the Restart Manager gives a process, for the log.
function RmAppName(const Info: TRmProcessInfo): String;
var
  I: Integer;
begin
  Result := '';
  I := 0;
  while (I <= 255) and (Info.AppName[I] <> #0) do
  begin
    Result := Result + Info.AppName[I];
    I := I + 1;
  end;
end;

// Of the first Count processes of InUse, the ones that run Exe in this session, into Copies; returns
// how many there are. Every other one has the file open where it is not closed.
function CopiesHere(const InUse: TRmProcessList; Count: Integer; const Exe: String;
  var Copies: TRmUniqueProcessList): Integer;
var
  ThisSession: Cardinal;
  I: Integer;
  Which: String;
begin
  Result := 0;
  // Should the uninstaller's own session not be known, one no process is in.
  if ProcessIdToSessionId(GetCurrentProcessId(), ThisSession) = 0 then
    ThisSession := $FFFFFFFF;
  for I := 0 to Count - 1 do
  begin
    if (InUse[I].TSSessionId = ThisSession) and
      RunsProgram(InUse[I].Process.ProcessId, Exe) then
    begin
      Copies[Result] := InUse[I].Process;
      Result := Result + 1;
      Which := 'CrossFX in this session';
    end
    else if (InUse[I].TSSessionId <> ThisSession) and
      RunsProgram(InUse[I].Process.ProcessId, Exe) then
    begin
      CrossFxElsewhere := True;
      Which := 'CrossFX in another session, not closed from here';
    end
    else
      Which := 'not closed from here';
    Log('crossfx.exe is in use by ' + RmAppName(InUse[I]) + ', process ' +
      IntToStr(InUse[I].Process.ProcessId) + ' in session ' + IntToStr(InUse[I].TSSessionId) +
      ': ' + Which);
  end;
end;

// The question, unless the uninstaller is silent; Cancel stops the uninstall. Closing: CrossFX
// is about to be closed in this session. Elsewhere: crossfx.exe is in use where it is not.
procedure ConfirmClosing(Closing, Elsewhere: Boolean);
var
  Question: String;
begin
  if UninstallSilent then
    Exit;
  Question := '';
  if Closing then
    Question := CustomMessage('CloseRunning') + #13#10#13#10;
  if Elsewhere then
    Question := Question + CustomMessage('InUseElsewhere') + #13#10#13#10;
  if MsgBox(Question + CustomMessage('GoOn'), mbConfirmation, MB_OKCANCEL) <> IDOK then
    Abort;
end;

procedure CloseRunningProgram;
var
  Session, Needed, Count, Reasons, Status: Cardinal;
  Listed, Own: Integer;
  Exe: String;
  Files: TArrayOfString;
  InUse: TRmProcessList;
  Copies: TRmUniqueProcessList;
  Closing, Elsewhere: Boolean;
begin
  Exe := ExpandConstant('{app}\{#AppExeName}');
  // What has the file open. The session key and its terminating null: 33 characters.
  if RmStartSession(Session, 0, StringOfChar(' ', 33)) <> ErrorSuccess then
  begin
    Log('The Restart Manager did not start; a running CrossFX is not closed');
    Exit;
  end;
  try
    SetArrayLength(Files, 1);
    Files[0] := Exe;
    Needed := 0;
    Count := RmListLength;
    Reasons := 0;
    Status := RmRegisterFile(Session, 1, Files, 0, 0, 0, 0);
    if Status = ErrorSuccess then
      Status := RmGetList(Session, Needed, Count, InUse, Reasons);
  finally
    RmEndSession(Session);
  end;
  Own := 0;
  if Status = ErrorSuccess then
  begin
    Listed := Count;
    if Listed = 0 then
      Exit;
    Log('crossfx.exe is in use; Restart Manager reboot reasons ' + IntToStr(Reasons));
    Own := CopiesHere(InUse, Listed, Exe, Copies);
    Elsewhere := Own < Listed;
  end
  else if Status = ErrorMoreData then
  begin
    Log('crossfx.exe is in use by ' + IntToStr(Needed) + ' processes; none is closed');
    Elsewhere := True;
    CrossFxElsewhere := True;
  end
  else
  begin
    Log('The Restart Manager did not list what has crossfx.exe open (error ' +
      IntToStr(Status) + '); a running CrossFX is not closed');
    Exit;
  end;

  // This session's copies, in a session of their own, closed only when nothing stands in the way.
  Closing := False;
  if (Own > 0) and (RmStartSession(Session, 0, StringOfChar(' ', 33)) = ErrorSuccess) then
  begin
    try
      Needed := 0;
      Count := RmListLength;
      Reasons := 0;
      Status := RmRegisterProcesses(Session, 0, 0, Own, Copies, 0, 0);
      if Status = ErrorSuccess then
        Status := RmGetList(Session, Needed, Count, InUse, Reasons);
      Closing := (Status = ErrorSuccess) and (Count > 0) and (Reasons = RmRebootReasonNone);
      if Closing then
      begin
        ConfirmClosing(True, Elsewhere);
        Status := RmShutdown(Session, 0, 0);
        if Status = ErrorSuccess then
          Log('CrossFX was running in this session and is closed')
        else
          Log('CrossFX did not close (Restart Manager error ' + IntToStr(Status) +
            '); crossfx.exe goes when Windows restarts');
      end
      // Unless it has ended meanwhile, it runs on where it is not closed after all.
      else if (Status <> ErrorSuccess) or (Count > 0) then
      begin
        Log('CrossFX is not closed in this session (Restart Manager error ' +
          IntToStr(Status) + ', reboot reasons ' + IntToStr(Reasons) + ')');
        Elsewhere := True;
      end;
    finally
      RmEndSession(Session);
    end;
  end
  else if Own > 0 then
  begin
    Log('The Restart Manager did not start; CrossFX is not closed in this session');
    Elsewhere := True;
  end;
  if not Closing and Elsewhere then
    ConfirmClosing(False, True);
end;

// --------------------------------------------------------------------------- the driver, uninstall
//
// The uninstaller's driver step (rev 2 section 3.4.3; rev 3 sections 3.2 item 1 and 3.4), in every
// setup program, with the driver or without it (D18), after CloseRunningProgram and before any
// file is removed: the helper's "remove --dry-run", then the question, then "remove" or "forget".
// Never a driver removed while the original FxSound is installed: the helper refuses that itself
// (exit 3, R1), and the uninstaller removes nothing on its own. Its failure never fails the
// uninstall: it is logged, and the last message says what stays and how to remove it.

var
  // Exit 30 from "remove": Windows asks for a restart (UninstallNeedRestart).
  UninstallRestart: Boolean;
  // What the last message says about the driver; '' for nothing.
  UninstallNote: String;

// The helper did not run or did not finish. Only where CrossFX has a record: the note says how to
// remove the device later, and, only when the original FxSound is not installed (Windows Installer
// asked, read-only; a failing query counts as installed), by hand, naming the device the record
// names and warning off every other "FxSound Audio Enhancer" device, which may be the original's
// or another program's (rev 2 section 3.4.3, "If the helper is missing or fails").
procedure DriverNotRemoved;
var
  ProductCode, Instance: String;
  Answer: Cardinal;
begin
  if not CrossFxRecordExists then
  begin
    Log('The driver step did not finish, and CrossFX has no record: nothing to say');
    Exit;
  end;
  UninstallNote := CustomMessage('FxvadNotRemoved');
  ProductCode := StringOfChar(' ', 39);
  try
    Answer := UninstMsiEnumRelatedProducts(FxsoundUpgradeCode, 0, 0, ProductCode);
  except
    Answer := ErrorSuccess;
    Log('Windows Installer could not be asked about the original FxSound: ' + GetExceptionMessage);
  end;
  if Answer <> ErrorNoMoreItems then
  begin
    Log('The original FxSound is installed, or Windows Installer did not say (' +
      IntToStr(Answer) + '): no by-hand removal is suggested');
    Exit;
  end;
  if not RegQueryStringValue(HKLM64, FxvadRecordKey, 'DeviceInstanceId', Instance) then
    Instance := '';
  if Instance <> '' then
    UninstallNote := UninstallNote + #13#10#13#10 + FmtMessage(CustomMessage('FxvadByHand'), [Instance]);
end;

// Exit 9: a program named FxSound.exe runs, but no FxSound product is registered. Retry (True) or
// Ignore, which keeps the record and the device; a silent uninstall keeps them.
// The helper answers 9 before it looks for anything of CrossFX's, so without CrossFX's record
// there is nothing to ask about: logged only. (A device CrossFX's record no longer names, kept by an
// earlier "forget", is then left for a later uninstall, as after Ignore.)
function RetryFxsoundRunning: Boolean;
var
  Labels: TArrayOfString;
begin
  Result := False;
  if not CrossFxRecordExists then
  begin
    Log('A program named FxSound.exe is running, and CrossFX has no record: nothing is asked');
    Exit;
  end;
  if not UninstallSilent then
  begin
    SetArrayLength(Labels, 2);
    Labels[0] := CustomMessage('FxvadRetry');
    Labels[1] := CustomMessage('FxvadIgnore');
    Result := SuppressibleTaskDialogMsgBox(CustomMessage('FxvadFxsoundRunning'), '', mbError,
      MB_RETRYCANCEL, Labels, 0, IDCANCEL) = IDRETRY;
  end;
  if not Result then
  begin
    Log('A program named FxSound.exe is running: the driver is kept');
    UninstallNote := CustomMessage('FxvadKeptRunning');
  end;
end;

// What "remove" or "forget" ended with: True to start again (exit 9, Retry).
function DriverVerbDone(const Verb: String; Code: Integer; const Lines: TArrayOfString): Boolean;
var
  Kept: String;
begin
  Result := False;
  case Code of
    0, 2:
      Log('The driver step: ' + Verb + ' done');
    3:
      begin
        // R1: the record went, CrossFX's tagged device stays for a later CrossFX to remove.
        Kept := PlanValue(Lines, 'kept', 'any');
        if Kept <> '' then
          UninstallNote := FmtMessage(CustomMessage('FxvadKeptForFxsound'), [Kept]);
      end;
    9:
      Result := RetryFxsoundRunning;
    15:
      // R2d: CrossFX runs in a session nobody is at; the device is kept.
      UninstallNote := CustomMessage('FxvadKeptElsewhere');
    30:
      begin
        Log('The driver step: Windows asks for a restart');
        UninstallRestart := True;
      end;
  else
    DriverNotRemoved;
  end;
end;

// The names CrossFX gave VB-Audio's virtual cable, for what crossfx.exe --uninstalling, before
// this, was not let put back: where only an administrator may change them. Nothing to do, on
// nearly every PC, is exit code 2. No outcome of it stops the uninstall.
procedure CableNamesUninstallStep;
var
  Code: Integer;
  Lines: TArrayOfString;
begin
  RunHelper('cable-names --restore', Code, Lines);
end;

procedure DriverUninstallStep;
var
  Code, Answer, Default: Integer;
  Lines: TArrayOfString;
  Verb: String;
  Again: Boolean;
begin
  if UninstallProgressForm <> nil then
    UninstallProgressForm.StatusLabel.Caption := CustomMessage('FxvadRemoving');
  repeat
    Again := False;
    if not RunHelper('remove --dry-run', Code, Lines) then
    begin
      DriverNotRemoved;
      Exit;
    end;
    Verb := '';
    case Code of
      // CrossFX's device; 4: another installer has since put a driver on it; 15: CrossFX runs
      // in a session nobody is at (R2d), kept without a question.
      0, 4:
        if CrossFxElsewhere then
        begin
          Log('CrossFX may be running in another session: the device is kept');
          Verb := 'forget';
          UninstallNote := CustomMessage('FxvadKeptElsewhere');
        end
        else
        begin
          if Code = 0 then
            Default := IDYES
          else
            Default := IDNO;
          if UninstallSilent then
            Answer := Default
          else if Default = IDYES then
            Answer := SuppressibleMsgBox(CustomMessage('FxvadRemoveQuestion'), mbConfirmation,
              MB_YESNO, Default)
          else
            Answer := SuppressibleMsgBox(CustomMessage('FxvadRemoveQuestion'), mbConfirmation,
              MB_YESNO or MB_DEFBUTTON2, Default);
          if Answer = IDYES then
            Verb := 'remove'
          else
            Verb := 'forget';
        end;
      15:
        begin
          Log('CrossFX runs in a session nobody is at: the device is kept');
          Verb := 'forget';
          UninstallNote := CustomMessage('FxvadKeptElsewhere');
        end;
      // Nothing of CrossFX's.
      2:
        Log('The driver step: nothing of CrossFX''s is installed');
      // The original FxSound is installed: "remove" changes nothing on the system and deletes the
      // record (R1).
      3:
        Verb := 'remove';
      9:
        Again := RetryFxsoundRunning;
    else
      DriverNotRemoved;
    end;
    if Verb <> '' then
    begin
      if RunHelper(Verb, Code, Lines) then
        Again := DriverVerbDone(Verb, Code, Lines)
      else
        DriverNotRemoved;
    end;
  until not Again;
end;

// The repair before anything is removed (1.1.5; the owner's "the uninstaller lowers the device
// itself"): {app}\crossfx.exe --uninstalling, hidden, as the uninstalling user (elevated, as the
// whole uninstaller runs), while the file is still there. It does what the crash guard does after
// a crash, once: a real device the user levelled with "Level" that a run left raised (a power
// cut, a kill that took the guard with it) goes down to the level it was heard at, unless the user
// has moved it since, and the default devices the claimed-defaults record names as CrossFX's go
// back. Its lines and exit code go into the uninstall log; it always exits with 0 and ends itself
// within 15 seconds, and whatever comes of it, the uninstall goes on.
procedure RepairBeforeUninstall;
var
  Exe: String;
  Code, I: Integer;
  Output: TExecOutput;
begin
  Exe := ExpandConstant('{app}\{#AppExeName}');
  if not FileExists(Exe) then
  begin
    Log('The repair before the uninstall: crossfx.exe is not there');
    Exit;
  end;
  Log('The repair before the uninstall: crossfx.exe --uninstalling');
  try
    if ExecAndCaptureOutput(Exe, '--uninstalling', ExpandConstant('{app}'), SW_HIDE,
      ewWaitUntilTerminated, Code, Output) then
    begin
      for I := 0 to GetArrayLength(Output.StdOut) - 1 do
        Log('crossfx.exe: ' + Output.StdOut[I]);
      for I := 0 to GetArrayLength(Output.StdErr) - 1 do
        Log('crossfx.exe: ' + Output.StdErr[I]);
      Log('crossfx.exe --uninstalling ended with exit code ' + IntToStr(Code));
    end
    else
      Log('crossfx.exe --uninstalling did not start: ' + SysErrorMessage(Code));
  except
    Log('crossfx.exe --uninstalling did not start: ' + GetExceptionMessage);
  end;
end;

// --------------------------------------------------------------------------- the APO, uninstall
//
// The uninstaller's APO step (R4-D43): "unhook --restart-audio" first, before the driver's remove
// and before any file is removed; the helper reads the effective-mode record, unhooks, removes
// its registry traces and restarts Audiosrv by D18 when it may. Only after exit 0 or 2 (phase 2
// finished) are the APO's files removed -- the final crossfx_apo.dll, the staged .new, the
// previous .old and the helper -- a file still mapped in audiodg through RemoveApoFile's
// set-aside name. Exit 3
// is pending removal: phase 1 cleared the lists, COM/context keys wait for a Windows restart and
// the helper's scheduled finalizer finishes and removes the files after it; the files stay
// loadable and the note says so. On any other outcome the files stay loadable and the last
// message says so (rev 4 review corrections).

var
  // What the last message says about the APO; '' for nothing.
  ApoUninstallNote: String;

// A file in use is renamed first (a mapped DLL can be) and removed under that name at the next
// Windows start, never under its own: nothing takes the queued removal back, so CrossFX installed
// again before the restart would lose its new file at that start.
procedure RemoveApoFile(const Path: String);
var
  I: Integer;
  Aside: String;
begin
  if not FileExists(Path) then
    Exit;
  if DeleteFile(Path) then
  begin
    Log('Removed ' + Path);
    Exit;
  end;
  I := 0;
  repeat
    Aside := Path + '.' + IntToStr(I) + '.del';
    I := I + 1;
  until not FileExists(Aside);
  if not RenameFile(Path, Aside) then
  begin
    Log('Could not remove or rename ' + Path + '; it stays');
    Exit;
  end;
  try
    // DestFile '': the file is deleted when Windows next starts.
    RestartReplace(Aside, '');
    Log('Renamed ' + Path + ' to ' + Aside + ', to be removed at the next Windows start');
    UninstallRestart := True;
  except
    Log('Could not schedule the removal of ' + Aside + ': ' + GetExceptionMessage);
  end;
end;

procedure ApoUninstallStep;
var
  Pending: Cardinal;
  Code: Integer;
  Lines: TArrayOfString;
  Success: Boolean;
begin
  if IsArm64 then
    Exit;
  if not FileExists(ExpandConstant('{app}\crossfx-apo-setup.exe')) then
  begin
    Log('The APO step: crossfx-apo-setup.exe is not there; no APO file is removed here');
    Exit;
  end;
  if UninstallProgressForm <> nil then
    UninstallProgressForm.StatusLabel.Caption := CustomMessage('ApoRemoving');
  Success := False;
  if RunApoHelper('unhook --restart-audio', Code, Lines) then
  begin
    Success := (Code = 0) or (Code = 2);
    if Code = 3 then
    begin
      ApoUninstallNote := CustomMessage('ApoPendingFinish');
      UninstallRestart := True;
      Log('The APO step: removal finishes after Windows restart (pending); the APO files stay loadable until then');
    end
    else if not Success then
      Log('The APO step: unhook ended with exit code ' + IntToStr(Code) +
        '; the APO files stay loadable');
  end
  else
    Log('The APO step: the helper did not start; the APO files stay loadable');
  // As the .msi's ApoRestartCheck: a removal left pending needs the restart whatever the exit code.
  if RegQueryDWordValue(HKLM64, CrossFxKey + '\EngineState', 'PendingRemoval', Pending) and
    (Pending = 1) then
    UninstallRestart := True;
  if not Success then
  begin
    if ApoUninstallNote = '' then
      ApoUninstallNote := CustomMessage('ApoNotRemoved');
  end
  else
  begin
    RemoveApoFile(ExpandConstant('{app}\crossfx_apo.dll'));
    RemoveApoFile(ExpandConstant('{app}\crossfx_apo.dll.new'));
    RemoveApoFile(ExpandConstant('{app}\crossfx_apo.dll.old'));
    RemoveApoFile(ExpandConstant('{app}\crossfx_apo.dll.old.prev'));
    RemoveApoFile(ExpandConstant('{app}\crossfx-apo-setup.exe'));
  end;
end;

// Exit 30 from "remove".
function UninstallNeedRestart: Boolean;
begin
  Result := UninstallRestart;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  case CurUninstallStep of
    // After the user has confirmed the uninstall and before anything is removed; Cancel on the
    // question leaves everything as it was. Then, with CrossFX closed, the repair of what a run
    // left raised (RepairBeforeUninstall: crossfx.exe --uninstalling, while it is still there),
    // the driver step, before any file goes (the helper runs from {app}), and the helper's
    // outcome values, which the [Registry] rows do not cover; the record (Fxvad) is the helper's
    // alone and is never deleted here. No [UninstallRun] row: nothing runs but this code (rev 2
    // section 3.4.3).
    usUninstall:
      begin
        CloseRunningProgram;
        RepairBeforeUninstall;
        CableNamesUninstallStep;
        ApoUninstallStep;
        DriverUninstallStep;
        RegDeleteValue(HKLM64, CrossFxKey, 'FxvadOutcome');
        RegDeleteValue(HKLM64, CrossFxKey, 'FxvadOutcomeTime');
        // A real uninstall leaves no choice for a later install: a fresh setup starts at its
        // defaults (the driver task ticked), not on a decline from an uninstalled copy.
        RegDeleteValue(HKLM64, CrossFxKey, FxvadDeclinedValue);
      end;
    // What CrossFX writes for itself, not the setup, so the uninstaller does not know of it:
    // the "Launch on system startup" Run value, which left behind would start a program that is no
    // longer there at every log-in, and the registration and icon of its notifications, which
    // would keep a sender of that name in Windows' notification settings. Only a real uninstall
    // gets here: an upgrade installs over the old version without uninstalling it, and the
    // setting survives. HKCU and %LOCALAPPDATA% are the uninstalling user's, which is the user who
    // ran CrossFX unless an administrator's account was used to elevate.
    //
    // In %LOCALAPPDATA%\CrossFX (Settings::local_dir()) the files CrossFX keeps for itself go: the
    // notifications' icon, the crash guard's restart mark and logs, the last panic's files and the
    // last update check. What records the user's own choices stays, as %APPDATA%\CrossFX does:
    // browser.toml (the browser script's key, kept on purpose so that an installed script works
    // again after a reinstall), claimed-defaults.toml (the defaults CrossFX holds, with the user's
    // own picks in it), fxvad-defaults-done.toml (the first defaults done, so that a reinstall
    // over a device that stayed never moves a role the user has picked since) and
    // cable-names.toml (the names the virtual cable had before CrossFX, there only while one could
    // not be put back) and fxsound-level.toml (the level CrossFX left on the FxSound device, 18.3, and, since 1.1.2,
    // the real devices the user levelled with "Level": where each was heard, and whether a run
    // left it raised). The last is the record by which a device left raised is lowered: by
    // RepairBeforeUninstall above, which leaves it saying the device is down, and by the next
    // start of CrossFX where that could not (another account's files, a device unplugged then);
    // it is kept, as it holds the user's choice of levelling, and a reinstall finds a device the
    // user has moved since to be the user's. The .msi does the same (crossfx.wxs, UninstallRepair
    // and ForgetLocalFiles; wave 5).
    usPostUninstall:
      begin
        RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run',
          '{#AutostartValue}');
        RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER,
          'Software\Classes\AppUserModelId\{#AppUserModelId}');
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\{#NotificationIcon}'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\guard-restart.toml'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\guard.log'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\guard.old.log'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\last-panic.txt'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\last-panic-guard.txt'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\update-check.toml'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\opra.jsonl'));
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\opra.toml'));
        // CrossFX's scratch files, its own whatever file they were written for: <name>.toml.tmp
        // and .<name>.<pid>.<n>.tmp, which a write leaves when CrossFX is killed between the
        // write and the rename. Nothing ever reads them back.
        DelTree(ExpandConstant('{localappdata}\{#AppDirName}\*.tmp'), False, True, False);
        // Only when that left it empty: the user's files above may still be there.
        RemoveDir(ExpandConstant('{localappdata}\{#AppDirName}'));
        // What stays of the driver and how to remove it, before Windows' "removed" message; in
        // the log only when the uninstall is silent.
        if UninstallNote <> '' then
        begin
          Log('The driver: ' + UninstallNote);
          if not UninstallSilent then
            SuppressibleMsgBox(UninstallNote, mbInformation, MB_OK, IDOK);
        end;
        if ApoUninstallNote <> '' then
        begin
          Log('The APO: ' + ApoUninstallNote);
          if not UninstallSilent then
            SuppressibleMsgBox(ApoUninstallNote, mbInformation, MB_OK, IDOK);
        end;
      end;
  end;
end;
