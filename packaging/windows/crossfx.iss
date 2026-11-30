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
;   /DDriverStageDir=<dir>    only in a build with the driver (manifest.toml's bundle = true, or
;                             CI's opt-in): the driver tree staged apart from StageDir,
;                             <dir>\drivers\fxvad\{LICENSE,license.rtf,NOTICE.txt} and
;                             <dir>\drivers\fxvad\x64\{fxvad.inf,fxvad.sys,fxvadntamd64.cat},
;                             the INF with the CRLF line ends its catalog signs (D27). Without it
;                             the setup carries no driver byte, no task and no driver page.
;   /DCiServerDriverTest=1    a CI-only build, never uploaded: the driver is offered on Windows
;                             Server too, where it cannot load, to test the rollback there
;   /DIconFile=<file>         assets\windows\crossfx.ico
;   /DOutputDir=<dir> /DOutputBaseFilename=<name>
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
; The stage is packed by one wildcard here, by the .msi and by the .zip, which carries neither the
; helper nor the driver (section 3.1): both are named below, from places of their own.
#if FileExists(StageDir + "\crossfx-driver-setup.exe")
  #error The stage holds crossfx-driver-setup.exe: the helper is passed as HelperFile, never staged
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
VersionInfoDescription={#AppName} Setup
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
; The one shortcut goes straight into the Start menu's program list, not into a folder of its own.
DisableProgramGroupPage=yes
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExeName}
LicenseFile={#StageDir}\LICENSE
SetupIconFile={#IconFile}
WizardStyle=modern
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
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

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Messages]
; The last page, with the one sentence about the device CrossFX plays through after the standard
; text, so that the layout makes room for it above the "Launch" box. NoIcons is the same page
; after a /NOICONS install.
english.FinishedLabel=Setup has finished installing [name] on your computer. The application may be launched by selecting the installed shortcut.%n%nCrossFX needs a virtual playback device, which it does not install: VB-Audio's VB-CABLE (https://vb-audio.com/Cable/) or another virtual cable, or the FxSound Audio Enhancer driver that comes with the original FxSound. While the original FxSound runs, CrossFX leaves the speakers to it.
english.FinishedLabelNoIcons=Setup has finished installing [name] on your computer.%n%nCrossFX needs a virtual playback device, which it does not install: VB-Audio's VB-CABLE (https://vb-audio.com/Cable/) or another virtual cable, or the FxSound Audio Enhancer driver that comes with the original FxSound. While the original FxSound runs, CrossFX leaves the speakers to it.
russian.FinishedLabel=Программа [name] установлена на ваш компьютер. Приложение можно запустить с помощью ярлыка в меню «Пуск».%n%nДля работы CrossFX нужно виртуальное устройство воспроизведения, которое программа не устанавливает сама: VB-CABLE от VB-Audio (https://vb-audio.com/Cable/), другой виртуальный кабель или драйвер FxSound Audio Enhancer из оригинального FxSound. Пока работает оригинальный FxSound, CrossFX уступает ему динамики.
russian.FinishedLabelNoIcons=Программа [name] установлена на ваш компьютер.%n%nДля работы CrossFX нужно виртуальное устройство воспроизведения, которое программа не устанавливает сама: VB-CABLE от VB-Audio (https://vb-audio.com/Cable/), другой виртуальный кабель или драйвер FxSound Audio Enhancer из оригинального FxSound. Пока работает оригинальный FxSound, CrossFX уступает ему динамики.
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
; The uninstaller's question before it removes anything (CloseRunningProgram): CloseRunning when
; it is about to close CrossFX in this session, InUseElsewhere when crossfx.exe is in use
; where it cannot close it, either or both, then GoOn.
english.CloseRunning=CrossFX is running and will be closed so that it can be uninstalled. Like Exit in its menu, it first gives the default playback device back.
russian.CloseRunning=Программа CrossFX запущена. Для удаления она будет закрыта — так же, как по команде «Закрыть» в её меню: сначала она вернёт прежнее устройство воспроизведения по умолчанию.
english.InUseElsewhere=CrossFX's program file is in use where this uninstaller cannot close it, by CrossFX in another user's session for example, and may stay until Windows restarts.
russian.InUseElsewhere=Файл программы CrossFX занят там, где программа удаления не может его освободить, — например, копией CrossFX в сеансе другого пользователя — и может остаться до перезагрузки Windows.
english.GoOn=Click OK to go on, or Cancel to keep CrossFX installed.
russian.GoOn=Нажмите «OK», чтобы продолжить, или «Отмена», чтобы не удалять CrossFX.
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
russian.FxvadAbout=FxSound Audio Enhancer — виртуальный аудиодрайвер режима ядра от FxSound LLC; он не изменён и подписан через Microsoft (подпись attestation).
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
russian.FxvadWhyHelper=Не удалось запустить помощник установки драйвера (его заблокировала программа защиты или Smart App Control).
english.FxvadWhyUnknown=The setup could not check this computer's FxSound drivers, so it does not offer one (the setup log has the details).
russian.FxvadWhyUnknown=Программе установки не удалось проверить драйверы FxSound на этом компьютере, поэтому она не предлагает установить драйвер (подробности — в журнале установки).
english.FxvadCable=CrossFX then uses a virtual cable: Settings > Experimental > Audio mode.
russian.FxvadCable=Тогда CrossFX работает через виртуальный кабель: «Настройки > Экспериментальное > Режим звука».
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
#endif

#ifdef Fxvad
[Tasks]
; Ticked in the wizard; DriverOffered hides it where it is not offered and, in a silent install,
; unless /TASKS or /MERGETASKS names it (OD2). It decides only whether a driver is installed for
; the first time: an upgrade follows CrossFX's record whatever it says (DriverStep).
Name: "fxvad"; Description: "{cm:FxvadTask}"; GroupDescription: "{cm:FxvadGroup}"; Check: DriverOffered
#endif

[Files]
; First, so that a solid archive need not unpack anything else before them: the copies the wizard
; extracts into {tmp} (ExtractTemporaryFile), the helper for its read-only plan and the driver's
; notice and licence for its page.
Source: "{#HelperFile}"; DestName: "crossfx-driver-setup.exe"; Flags: dontcopy noencryption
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
#ifdef Fxvad
; FxSound LLC's licences and the notice, whenever the setup carries the driver, chosen or not (F2).
Source: "{#FxvadDir}\LICENSE"; DestDir: "{app}\drivers\fxvad"; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\license.rtf"; DestDir: "{app}\drivers\fxvad"; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\NOTICE.txt"; DestDir: "{app}\drivers\fxvad"; Flags: ignoreversion uninsrestartdelete
; The package, by name and nothing else from the driver tree (F1): when the task is chosen or
; CrossFX's record says its device is installed (an upgrade repairs or updates it from these).
Source: "{#FxvadDir}\x64\fxvad.inf"; DestDir: "{app}\drivers\fxvad\x64"; Check: DriverFilesWanted; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\x64\fxvad.sys"; DestDir: "{app}\drivers\fxvad\x64"; Check: DriverFilesWanted; Flags: ignoreversion uninsrestartdelete
Source: "{#FxvadDir}\x64\fxvadntamd64.cat"; DestDir: "{app}\drivers\fxvad\x64"; Check: DriverFilesWanted; Flags: ignoreversion uninsrestartdelete
#endif

[Registry]
; The edition, recorded and never inferred (D18): the app trusts these only when it runs from the
; installed crossfx.exe. HKLM\SOFTWARE\CrossFX also holds the helper's FxvadOutcome and its record
; (Fxvad), which only the helper writes; the key goes only once it is empty.
Root: HKLM64; Subkey: "SOFTWARE\CrossFX"; ValueType: string; ValueName: "Edition"; ValueData: "setup"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKLM64; Subkey: "SOFTWARE\CrossFX"; ValueType: dword; ValueName: "FxvadBundled"; ValueData: "{#FxvadBundled}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Comment: "System-wide audio enhancement"

[Run]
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

function MsiEnumRelatedProducts(UpgradeCode: String; Reserved: Cardinal; Index: Cardinal;
  ProductCode: String): Cardinal;
  external 'MsiEnumRelatedProductsW@msi.dll stdcall delayload setuponly';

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
  // CrossFX's record of the device its helper installed (crossfx_core::fxvad::RECORD_KEY): it
  // exists only while CrossFX owns something, and only the helper writes it.
  FxvadRecordKey = 'SOFTWARE\CrossFX\Fxvad';
  // DriverExit before the step ran, and when the helper did not start at all.
  DriverNotRun = -1;
  DriverHelperNotStarted = -2;
  NtWorkstation = 1;

var
  PlanDone, PlanOffered, DriverLabelPlaced, DriverPageFilled: Boolean;
  // While the task is offered, the text below it; otherwise why it is not offered ('' in a silent
  // install, which shows no page).
  PlanText: String;
  PlanPage: TOutputMsgWizardPage;
  DriverPage: TOutputMsgMemoWizardPage;
  DriverLabel: TNewStaticText;
  // The helper's exit code at ssPostInstall, DriverNotRun or DriverHelperNotStarted; the finish
  // page and GetCustomSetupExitCode read it, and DriverLines are its output lines.
  DriverExit: Integer;
  DriverLines: TArrayOfString;

function CrossFxRecordExists: Boolean;
begin
  Result := RegKeyExists(HKLM64, FxvadRecordKey);
end;

// A silent install installs the driver only when /TASKS= or /MERGETASKS= names "fxvad" (or
// "*fxvad") and no later "!fxvad" takes it back (OD2; Inno's own syntax for both switches).
function SilentAsksDriver: Boolean;
var
  I, Comma: Integer;
  Arg, Name: String;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    Arg := ParamStr(I);
    if CompareText(Copy(Arg, 1, 7), '/TASKS=') = 0 then
      Arg := Copy(Arg, 8, Length(Arg))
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
      if (CompareText(Name, 'fxvad') = 0) or (CompareText(Name, '*fxvad') = 0) then
        Result := True
      else if CompareText(Name, '!fxvad') = 0 then
        Result := False;
    end;
  end;
end;

function IsWorkstation: Boolean;
var
  Version: TWindowsVersion;
begin
  GetWindowsVersionEx(Version);
  Result := Version.ProductType = NtWorkstation;
end;

// Whether Lines came from the helper: its first line ("CrossFX <version>, driver helper (x64)")
// or its own error line. Anything else is cmd.exe's or Windows' word that it did not start.
function FromHelper(const Lines: TArrayOfString): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 0 to GetArrayLength(Lines) - 1 do
    if ((Copy(Lines[I], 1, 8) = 'CrossFX ') and (Pos(', driver helper (', Lines[I]) > 0)) or
      (Copy(Lines[I], 1, 22) = 'crossfx-driver-setup: ') then
      Result := True;
end;

// The value of the helper's line "setup.<Key>=<value>" (the helper's json::setup_lines), the
// first one Accept takes; '' when there is none. Accept: 'any', or for "other" lines 'working'
// (no problem code) or 'broken' (one).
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

procedure LogLines(const Lines: TArrayOfString);
var
  I: Integer;
begin
  for I := 0 to GetArrayLength(Lines) - 1 do
    Log('driver helper: ' + Lines[I]);
end;

// The helper's read-only "plan --summary" from {tmp} (rev 2 section 3.4.1): its exit code into
// Code and its lines into Lines; False when it did not run at all. As the original user first, so
// that a DLL planted in {tmp} could at most run unelevated: through cmd.exe, which writes the
// output into a file, since ExecAsOriginalUser captures none. That works where the original user
// is the one who elevated, whose {tmp} it is. Elevated otherwise, which is the over-the-shoulder
// case: {tmp} is then in the administrator's profile, which the original user cannot write. The
// helper restricts its own DLL search either way (rev 2 section 3.2.1).
function RunPlan(var Code: Integer; var Lines: TArrayOfString): Boolean;
var
  Helper, OutFile: String;
  Started: Boolean;
  Output: TExecOutput;
begin
  Result := False;
  Helper := ExpandConstant('{tmp}\crossfx-driver-setup.exe');
  OutFile := ExpandConstant('{tmp}\fxvad-plan.txt');
  try
    ExtractTemporaryFile('crossfx-driver-setup.exe');
  except
    Log('The driver helper could not be extracted: ' + GetExceptionMessage);
    Exit;
  end;
  DeleteFile(OutFile);
  try
    // /d: no AutoRun command of the user's runs first.
    Started := ExecAsOriginalUser(ExpandConstant('{cmd}'), '/d /c ""' + Helper +
      '" plan --summary > "' + OutFile + '" 2>&1"', ExpandConstant('{tmp}'), SW_HIDE,
      ewWaitUntilTerminated, Code);
  except
    Started := False;
    Log('The plan did not start as the original user: ' + GetExceptionMessage);
  end;
  if Started and LoadStringsFromFile(OutFile, Lines) and FromHelper(Lines) then
  begin
    Log('The driver plan ran as the original user: exit code ' + IntToStr(Code));
    LogLines(Lines);
    Result := True;
    Exit;
  end;
  Log('The driver plan did not run as the original user; running it elevated');
  try
    if ExecAndCaptureOutput(Helper, 'plan --summary', ExpandConstant('{tmp}'), SW_SHOWNORMAL,
      ewWaitUntilTerminated, Code, Output) then
    begin
      Lines := Output.StdOut;
      Log('The driver plan ran elevated: exit code ' + IntToStr(Code));
      LogLines(Output.StdOut);
      LogLines(Output.StdErr);
      Result := True;
    end
    else
      Log('The driver helper did not start: ' + SysErrorMessage(Code));
  except
    Log('The driver helper did not start: ' + GetExceptionMessage);
  end;
end;

// Whether the task is offered, and PlanText, decided once (DriverOffered's cache; Inno calls a
// task's Check more than once). Offered only where the helper would install a new device (plan
// exit 0), on a client edition of Windows, not on ARM64, and in a silent install only when asked
// for. Memory integrity decides nothing (OD23, design section 14).
procedure DecidePlan;
var
  Code: Integer;
  Lines: TArrayOfString;
  Cable, Binds, Other, Problem: String;
begin
  PlanOffered := False;
  PlanText := '';
  Cable := ' ' + CustomMessage('FxvadCable');
  if WizardSilent and not SilentAsksDriver then
  begin
    Log('A silent install without /MERGETASKS="fxvad": the driver is not offered');
    Exit;
  end;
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
  if not RunPlan(Code, Lines) then
  begin
    PlanText := CustomMessage('FxvadWhyHelper') + Cable;
    Exit;
  end;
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

// The package's Check: the task is chosen, or CrossFX's record exists, whose device an upgrade
// updates or repairs from these files (rev 2 section 3.4.4).
function DriverFilesWanted: Boolean;
begin
  Result := WizardIsTaskSelected('fxvad') or CrossFxRecordExists;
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

procedure InitializeWizard;
begin
  DriverExit := DriverNotRun;
  // After the licence page and before the tasks: why the task is not offered, shown only then.
  PlanPage := CreateOutputMsgPage(wpLicense, CustomMessage('FxvadPlanCaption'),
    CustomMessage('FxvadPlanDescription'), '');
  // After the tasks, while the task is chosen: the driver's notice and licences.
  DriverPage := CreateOutputMsgMemoPage(wpSelectTasks, CustomMessage('FxvadPageCaption'),
    CustomMessage('FxvadPageDescription'), CustomMessage('FxvadPageSubCaption'), '');
  // Below the task, while it is offered: what the driver is, the version, when it is removed.
  DriverLabel := TNewStaticText.Create(WizardForm);
  DriverLabel.Parent := WizardForm.SelectTasksPage;
  DriverLabel.AutoSize := False;
  DriverLabel.WordWrap := True;
  DriverLabel.Visible := False;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if PageID = PlanPage.ID then
    Result := DriverOffered or (PlanText = '')
  else if PageID = DriverPage.ID then
    Result := not WizardIsTaskSelected('fxvad');
end;

procedure CurPageChanged(CurPageID: Integer);
var
  Height: Integer;
begin
  if CurPageID = PlanPage.ID then
    PlanPage.MsgLabel.Caption := PlanText
  else if (CurPageID = wpSelectTasks) and DriverOffered and not DriverLabelPlaced then
  begin
    DriverLabelPlaced := True;
    DriverLabel.Left := WizardForm.TasksList.Left;
    DriverLabel.Width := WizardForm.TasksList.Width;
    DriverLabel.Caption := PlanText;
    // AdjustHeight fits the label's height to its wrapped text (and returns the change).
    DriverLabel.AdjustHeight;
    Height := DriverLabel.Height;
    DriverLabel.Top := WizardForm.TasksList.Top + WizardForm.TasksList.Height - Height;
    WizardForm.TasksList.Height := WizardForm.TasksList.Height - Height - ScaleY(8);
    DriverLabel.Visible := True;
  end
  else if (CurPageID = DriverPage.ID) and not DriverPageFilled then
  begin
    DriverPageFilled := True;
    DriverPage.RichEditViewer.RTFText := DriverPageRtf;
  end;
end;

// The driver step, once CrossFX's files are in place (rev 2 sections 3.4.2, 3.4.5): the helper's
// "install" for a chosen task, "install --owned-only" where CrossFX's record exists (an upgrade
// updates or repairs that device, and never creates one), else nothing. Elevated, from {app}:
// never as the original user. Its output goes into the setup log; it is its own transaction, and
// its failure leaves CrossFX installed (GetCustomSetupExitCode says so). Nothing runs after it
// in 1.1.0 (no APO step, D25).
procedure DriverStep;
var
  Params: String;
  Output: TExecOutput;
begin
  if WizardIsTaskSelected('fxvad') then
    Params := 'install'
  else if CrossFxRecordExists then
    Params := 'install --owned-only'
  else
  begin
    Log('The driver step does nothing: the task is not chosen and CrossFX has no record');
    Exit;
  end;
  WizardForm.StatusLabel.Caption := CustomMessage('FxvadInstalling');
  Log('The driver step: crossfx-driver-setup.exe ' + Params);
  try
    if ExecAndCaptureOutput(ExpandConstant('{app}\crossfx-driver-setup.exe'), Params,
      ExpandConstant('{app}'), SW_SHOWNORMAL, ewWaitUntilTerminated, DriverExit, Output) then
    begin
      DriverLines := Output.StdOut;
      LogLines(Output.StdOut);
      LogLines(Output.StdErr);
      Log('The driver step ended with exit code ' + IntToStr(DriverExit));
    end
    else
    begin
      Log('The driver helper did not start: ' + SysErrorMessage(DriverExit));
      DriverExit := DriverHelperNotStarted;
    end;
  except
    Log('The driver helper did not start: ' + GetExceptionMessage);
    DriverExit := DriverHelperNotStarted;
  end;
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
//   sides are lowercased.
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
  Result := WildcardMatch(AnsiLowercase(Name), Kind) and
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
#endif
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

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  case CurUninstallStep of
    // After the user has confirmed the uninstall and before anything is removed; Cancel on the
    // question leaves everything as it was.
    usUninstall:
      CloseRunningProgram;
    // What CrossFX writes for itself, not the setup, so the uninstaller does not know of it:
    // the "Launch on system startup" Run value, which left behind would start a program that is no
    // longer there at every log-in, and the registration and icon of its notifications, which
    // would keep a sender of that name in Windows' notification settings. Only a real uninstall
    // gets here: an upgrade installs over the old version without uninstalling it, and the
    // setting survives. HKCU and %LOCALAPPDATA% are the uninstalling user's, which is the user who
    // ran CrossFX unless an administrator's account was used to elevate.
    usPostUninstall:
      begin
        RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run',
          '{#AutostartValue}');
        RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER,
          'Software\Classes\AppUserModelId\{#AppUserModelId}');
        DeleteFile(ExpandConstant('{localappdata}\{#AppDirName}\{#NotificationIcon}'));
        // Only when that left it empty: the record of the defaults CrossFX holds,
        // claimed-defaults.toml, may still be there, with the user's own picks in it.
        RemoveDir(ExpandConstant('{localappdata}\{#AppDirName}'));
      end;
  end;
end;
