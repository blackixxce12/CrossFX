CrossFX for Windows
===================

CrossFX is the FxSound audio enhancer, ported to Rust: the equalizer, the effects and the
factory presets of the original FxSound for everything Windows plays. It is made by the CrossFX
contributors and is not FxSound LLC's FxSound; the two can be installed side by side.

It runs on 64-bit Windows 10 version 1703 (build 15063) or later and on Windows 11.

CrossFX needs a virtual playback device, which it does not install: VB-Audio's VB-CABLE
(https://vb-audio.com/Cable/, donationware that you install yourself) or another virtual cable,
or the FxSound Audio Enhancer driver that comes with the original FxSound. While the original
FxSound runs, CrossFX leaves the speakers to it: it neither processes their sound nor changes the
default playback device.

The microphone has a lane of its own, which needs a second virtual cable: CrossFX writes the
processed voice to its playback side, and call and recording applications record from its
recording side. The lane is off until you pick a microphone. In front of its voice chain an echo
canceller takes the sound you hear out of the microphone, so that the other side of a call does
not hear themselves, even with headphones. It is on until you switch it off in Settings >
Microphone > Echo cancellation, and it takes the echo from the playback device you hear, which
CrossFX finds by itself; if it picks the wrong one, or finds none, choose it under Echo reference
on the same page. Where the microphone supports it, CrossFX captures it in RAW mode, without
Windows' own processing such as Voice Clarity. The voice may then sound quieter than in 1.0: raise
the voice preset's makeup gain, or run Settings > Microphone > Calibrate microphone... again. If
you calibrated the microphone in 1.0, calibrate it again: that calibration was measured on the
sound Windows had already processed. Settings from 1.0 that had the microphone lane switched on
bring it up at the first start of 1.1, without asking again.

The speed modes Normal, Slowed, Speed and Slowed + Reverb play tracks in web players slower or
faster, the pitch moving with the speed; Slowed + Reverb adds a hall reverb. They work through a
small script CrossFX gives the browser. Requires Tampermonkey or Violentmonkey (one manager per
browser profile). ScriptCat should work but is not officially supported: it has not been checked
yet. Install the script once with Settings > Browser > Install the browser script... and press
Install in the manager; in Chrome, Edge, Brave and the other Chromium browsers, also turn on the
manager's "Allow User Scripts" switch once. The same page sets each mode's speed, the reverb
strength, whether the mode is remembered after a restart, and whether the speed modes are shown
at all. With speed modes in use CrossFX listens on 127.0.0.1 (port 27463, 21463, 23463 or 25463)
for its browser script; nothing is reachable from the network and nothing leaves the computer.
In Tampermonkey and Violentmonkey the script never updates itself from that port. Greasemonkey
is not supported. CrossFX answers only programs of your own account: a browser started as
administrator while CrossFX is not may get no answer and play at normal speed, so start both the
same way. To remove the script, delete "CrossFX speed modes" in the manager: uninstalling CrossFX
does not remove it (players then play at normal speed). The script's key, browser.toml in
%LOCALAPPDATA%\CrossFX, stays behind on purpose, like the settings.

What is in this folder

  crossfx.exe       the program
  presets\          the factory presets: Factsoft and BonusPresets (.fac), Input (.toml)
  LICENSE           CrossFX's licence, the GNU Affero General Public License 3 or later
  COPYING.rnnoise   BSD-3-Clause, for the RNNoise noise suppression built into crossfx.exe
  OFL.noto          SIL Open Font License 1.1, for the Noto fonts built into crossfx.exe
  OFL.manrope       SIL Open Font License 1.1, for the Manrope font built into crossfx.exe
  UFL.ubuntu        Ubuntu Font Licence 1.0, for the Ubuntu Light font built into crossfx.exe
  MIT.hack          MIT and Bitstream Vera licences, for the Hack font built into crossfx.exe
  MIT.emoji-icons   MIT licence, for the icons (from emoji-icon-font) built into crossfx.exe
  THIRD-PARTY-NOTICES.txt
                    licences and copyright notices of the Rust libraries built into crossfx.exe
  README.txt        this file

The setup program and the .msi install CrossFX into Program Files, and only there, for every
account on the computer; it can be uninstalled from the list of installed apps in Windows Settings.
Uninstalling removes what CrossFX keeps for itself in %LOCALAPPDATA%\CrossFX (the notifications'
icon, the crash guard's logs, the last crash report, unfinished temporary files). It keeps your
settings in %APPDATA%\CrossFX and, in %LOCALAPPDATA%\CrossFX, the files that hold your own
choices: the browser script's key (browser.toml) and the record of the default devices
(claimed-defaults.toml, fxvad-defaults-done.toml). An upgrade keeps everything.
The .zip needs no installation: unpack it into a folder of your own, such as one in your user
folder (%LOCALAPPDATA%\Programs), and run crossfx.exe, keeping the presets folder beside it. Not
into a folder other accounts can change, as they can any new folder directly on C:\: whoever
replaces crossfx.exe there decides what runs when you start it. Before deleting a copy from the
.zip, turn off "Launch on system startup" in its settings, or Windows keeps trying to start it at
every login.

Source code, issues and releases: https://github.com/blackixxce12/CrossFX


CrossFX для Windows
===================

CrossFX — это программа для улучшения звука FxSound, перенесённая на Rust: эквалайзер, эффекты
и заводские пресеты оригинального FxSound для всего, что воспроизводит Windows. Её делают
участники проекта CrossFX, и это не FxSound от FxSound LLC; обе программы можно установить на
один компьютер.

Для работы CrossFX нужно виртуальное устройство воспроизведения, которое программа не
устанавливает сама: VB-CABLE от VB-Audio (https://vb-audio.com/Cable/; распространяется за
добровольные пожертвования, устанавливаете его вы сами), другой виртуальный кабель или драйвер
FxSound Audio Enhancer из оригинального FxSound. Пока работает оригинальный FxSound, CrossFX
уступает ему динамики: не обрабатывает их звук и не меняет устройство воспроизведения
по умолчанию.

У микрофона свой тракт, и ему нужен второй виртуальный кабель: CrossFX выводит обработанный
голос на его сторону воспроизведения, а программы для звонков и записи берут звук с его стороны
записи. Тракт выключен, пока вы не выберете микрофон. Перед голосовой цепочкой стоит
эхоподавление: оно убирает из сигнала микрофона звук, который вы слышите, чтобы собеседник не
слышал самого себя, даже если вы в наушниках. Эхоподавление включено, пока вы не выключите его
в разделе «Настройки ▸ Микрофон ▸ Эхоподавление», и берёт эхо с того устройства
воспроизведения, которое вы слышите: CrossFX находит его сам. Если он выбрал не то устройство
или не нашёл никакого, укажите нужное там же, в пункте «Источник эха». Если микрофон
поддерживает режим RAW, CrossFX записывает его без обработки Windows (например, без Voice
Clarity). Голос тогда может звучать тише, чем в 1.0; громкость можно вернуть калибровкой
микрофона («Настройки ▸ Микрофон ▸ Калибровать микрофон...») или компенсирующим усилением
шаблона голоса. Если вы калибровали микрофон в 1.0, откалибруйте его заново: та калибровка
сделана по звуку, уже обработанному Windows. Если в настройках 1.0 тракт микрофона был
включён, при первом запуске 1.1 он заработает сразу, без нового вопроса.

Режимы скорости «Обычный», «Замедленный», «Ускоренный» и «Замедленный + реверб» замедляют или
ускоряют треки в веб-плеерах, а высота звука меняется вместе со скоростью; «Замедленный +
реверб» добавляет ещё и реверберацию. Они работают через небольшой скрипт, который CrossFX
передаёт браузеру. Нужен Tampermonkey или Violentmonkey (один менеджер на профиль браузера).
ScriptCat должен работать, но официально не поддерживается: он ещё не проверен. Установите
скрипт один раз кнопкой «Настройки > Браузер > Установить скрипт для браузера...» и нажмите
«Установить» в менеджере; в Chrome, Edge, Brave и других браузерах на Chromium один раз включите
ещё у менеджера переключатель «Allow User Scripts» («Разрешить пользовательские скрипты»). На
той же странице настраиваются скорость каждого режима, сила реверберации, запоминание режима
после перезапуска и то, показывать ли режимы скорости вообще. Когда режимы скорости
используются, CrossFX слушает адрес 127.0.0.1 (порт 27463, 21463, 23463 или 25463) для своего
скрипта для браузера; из сети к нему не подключиться, и ничего не уходит с компьютера. В
Tampermonkey и Violentmonkey скрипт никогда не обновляется с этого порта. Greasemonkey не
поддерживается. CrossFX отвечает только программам вашей учётной записи: браузер, запущенный
от имени администратора, когда CrossFX запущен без этих прав, может не получить ответа и будет
играть с обычной скоростью, поэтому запускайте их одинаково. Чтобы удалить скрипт, удалите
в менеджере «Режимы скорости CrossFX» (в браузере на английском — «CrossFX speed modes»):
удаление CrossFX его не убирает (плееры тогда играют с обычной скоростью). Ключ скрипта, файл
browser.toml в %LOCALAPPDATA%\CrossFX, намеренно остаётся, как и настройки.

Содержимое этой папки

  crossfx.exe       сама программа
  presets\          заводские пресеты: Factsoft и BonusPresets (.fac), Input (.toml)
  LICENSE           лицензия CrossFX — GNU Affero General Public License версии 3 или более
                    поздней
  COPYING.rnnoise   лицензия BSD-3-Clause для встроенного в crossfx.exe шумоподавления RNNoise
  OFL.noto          SIL Open Font License 1.1 для встроенных в crossfx.exe шрифтов Noto
  OFL.manrope       SIL Open Font License 1.1 для встроенного в crossfx.exe шрифта Manrope
  UFL.ubuntu        Ubuntu Font Licence 1.0 для встроенного в crossfx.exe шрифта Ubuntu Light
  MIT.hack          лицензии MIT и Bitstream Vera для встроенного в crossfx.exe шрифта Hack
  MIT.emoji-icons   лицензия MIT для встроенных в crossfx.exe значков (из emoji-icon-font)
  THIRD-PARTY-NOTICES.txt
                    лицензии и уведомления об авторских правах библиотек Rust, встроенных в
                    crossfx.exe
  README.txt        этот файл

Программа установки и пакет .msi устанавливают CrossFX в Program Files, и только туда, для
всех учётных записей компьютера; удалить его можно из списка установленных приложений в
параметрах Windows. При удалении убирается то, что CrossFX хранит для себя в
%LOCALAPPDATA%\CrossFX (значок уведомлений, журналы защиты от сбоев, отчёт о последнем сбое,
недописанные временные файлы). Остаются ваши настройки в %APPDATA%\CrossFX, а в
%LOCALAPPDATA%\CrossFX — файлы с вашим собственным выбором: ключ скрипта для браузера
(browser.toml) и запись об устройствах по умолчанию (claimed-defaults.toml,
fxvad-defaults-done.toml). При обновлении сохраняется всё.
Архив .zip устанавливать не нужно: распакуйте его в свою папку, например в
папку внутри вашего профиля (%LOCALAPPDATA%\Programs), и запустите crossfx.exe, не отделяя от
него папку presets. Только не в папку, которую могут изменять другие учётные записи, как любую
новую папку прямо на диске C:\: кто заменит там crossfx.exe, тот и решает, что запустится у вас.
Прежде чем удалить копию из архива, выключите в её настройках параметр «Автоматически запускать
при входе в систему», иначе Windows будет пытаться запускать её при каждом входе.

Исходный код, сообщения об ошибках и выпуски: https://github.com/blackixxce12/CrossFX
