<h1 align="center"><img src="static/rhythm.svg" width="36" height="36" align="top" alt=""> Voice Dictator</h1>

<p align="center">
  <a href="CHANGELOG.md"><img src=".github/readme-img/badges/version.svg" alt="Версия 0.2.3"></a>
  <a href="#быстрый-старт"><img src=".github/readme-img/badges/platform.svg" alt="Windows x64"></a>
  <a href="src-tauri/tauri.conf.json"><img src=".github/readme-img/badges/tauri.svg" alt="Tauri 2"></a>
  <a href="#сборка"><img src=".github/readme-img/badges/rust.svg" alt="Rust 1.88+"></a>
  <a href="LICENSE"><img src=".github/readme-img/badges/license.svg" alt="Лицензия MIT"></a>
</p>

<p align="center">
  <strong>Голосовой ввод в редакторах и чатах</strong><br>
  Распознавание речи и правка текста через OpenAI API
</p>

<p align="center">
  <a href=".github/readme-img/vd_dictation.gif"><img src=".github/readme-img/vd_dictation.gif" width="960" alt="Запуск Voice Dictator с рабочего стола, запись по сочетанию клавиш, вставка в заметку и открытие настроек из трея"></a><br>
  <sub>Демонстрация на тестовых данных</sub>
</p>

## Быстрый старт

[Скачать для Windows x64](https://github.com/neighborstan/voice-dictator/releases/latest) · [Сборка из исходников](#сборка)

Для работы в Windows 10/11 x64 нужны WebView2, микрофон и доступ в интернет.

При первом запуске укажите [ключ API](https://platform.openai.com/settings/organization/api-keys) в разделе **OpenAI**. Сменить сочетание клавиш можно в разделах **Диктовка** и **Запись**.

> После остановки записи Voice Dictator отправляет аудио в OpenAI. Если включена правка, расшифровка уходит отдельным запросом. [Использование API оплачивается отдельно](https://platform.openai.com/settings/organization/billing).

## Диктовка

Если запустить диктовку с клавиатуры, Voice Dictator вставит текст в исходное поле. При запуске из главного окна или трея откроется окно результата. Там можно сравнить расшифровку с правкой и скопировать нужную версию.

<details>
<summary><strong>Режимы записи и автостоп</strong></summary>

В режиме **По нажатию** запись останавливается при повторном нажатии или после паузы в речи (по умолчанию 10 секунд). В режиме **Удержание** паузы не влияют на запись. Она заканчивается, когда вы отпускаете клавиши.

По умолчанию одна запись длится до 60 секунд. В разделе **Запись** можно изменить лимит (10–120 секунд) и порог тишины (1–30 секунд).

<p align="center">
  <a href=".github/readme-img/vd_hold.gif"><img src=".github/readme-img/vd_hold.gif" width="916" alt="Диктовка в режиме удержания и переход к распознаванию при отпускании клавиш"></a>
</p>

</details>

<details>
<summary><strong>Автовставка и фокус ввода</strong></summary>

Во время диктовки можно переключаться между окнами. Перед вставкой Voice Dictator ждёт до секунды, пока фокус вернётся в исходное поле.

Если фокус не вернулся в исходное поле или буфер обмена недоступен, Voice Dictator покажет текст и причину в отдельном окне. Для полей пароля автовставка отключена.

В Windows Terminal и классической консоли Voice Dictator объединяет абзацы в одну строку и вставляет её без нажатия Enter. Если в тексте есть табуляция или другие управляющие символы, откроется окно результата. В редакторах и окне результата абзацы сохраняются.

<p align="center">
  <a href=".github/readme-img/vd_focus.gif"><img src=".github/readme-img/vd_focus.gif" width="832" alt="После переключения между полями текст вставляется в исходное поле заметки"></a>
</p>

</details>

<details>
<summary><strong>Сравнение версий</strong></summary>

В режиме **Сравнение** изменения подсвечены. Оригинал и правку можно скопировать по отдельности.

Если правка отключена, не удалась или ничего не изменила, в окне останется только расшифровка.

<p align="center">
  <a href=".github/readme-img/vd_review.gif"><img src=".github/readme-img/vd_review.gif" width="916" alt="Сравнение расшифровки с правкой и копирование отредактированного текста"></a>
</p>

</details>

<details>
<summary><strong>Трей, автозагрузка и уведомления</strong></summary>

Когда ключ уже сохранён, Voice Dictator запускается в трее. Закрытие главного окна не прерывает запись. Из меню трея можно остановить диктовку, открыть настройки или выйти из приложения.

В разделе **Общие** можно включить запуск при входе в Windows и отключить индикатор диктовки. Ошибки и подсказки для ручной вставки останутся.

По умолчанию автозагрузка выключена. При включении Voice Dictator создаёт ярлык в папке автозагрузки текущего пользователя, при отключении или сбросе настроек удаляет его.

Чтобы сменить копию в автозагрузке, выйдите из приложения через трей, откройте нужный EXE и включите автозагрузку в его настройках.

<p align="center">
  <a href=".github/readme-img/vd_tray.gif"><img src=".github/readme-img/vd_tray.gif" width="916" alt="Управление записью из меню трея и просмотр результата в главном окне"></a>
</p>

</details>

## Настройки

<details>
<summary><strong>Подключение OpenAI и интерфейс</strong></summary>

Voice Dictator проверяет ключ в фоне при запуске и после сохранения. В разделе **OpenAI** можно проверить новый ключ до замены действующего.

При первом запуске включены тёмная тема и английский интерфейс. Тему и язык меню можно сменить в заголовке окна. Язык речи задаётся отдельно.

<p align="center">
  <a href=".github/readme-img/vd_setup.gif"><img src=".github/readme-img/vd_setup.gif" width="916" alt="Первый запуск, смена языка интерфейса и проверка тестового ключа OpenAI"></a>
</p>

</details>

<details>
<summary><strong>Глобальное сочетание клавиш</strong></summary>

Переназначить клавиши можно после завершения диктовки. Если новое сочетание занято, в настройках останется прежнее.

В Windows `Ctrl+V` зарезервировано для вставки. Клавиша `Numpad Equal` не поддерживается.

<p align="center">
  <a href=".github/readme-img/vd_settings_demo.gif"><img src=".github/readme-img/vd_settings_demo.gif" width="916" alt="Назначение нового сочетания клавиш для управления диктовкой"></a>
</p>

</details>

<details>
<summary><strong>Язык речи, модели и правка</strong></summary>

В разделе **Язык и модели** можно по отдельности выбрать модели для распознавания речи и правки текста. В режиме **Авто** язык определяется по записи.

В разделе **Диктовка** изменения языка речи, режима записи и правки сохраняются сразу. Сброс настроек диктовки не затрагивает ключ, язык меню и тему.

<p align="center">
  <a href=".github/readme-img/vd_language.gif"><img src=".github/readme-img/vd_language.gif" width="916" alt="Выбор языка речи и отключение этапа правки"></a>
</p>

</details>

## Справка

<details>
<summary><strong>Ручная вставка</strong></summary>

Подсказка **Вставьте через Ctrl+V** означает, что текст уже в буфере обмена. Если открылось окно результата, скопируйте текст из него. После копирования окно останется открытым.

Статус **Готово** означает, что обработка завершена. Voice Dictator не получает от редактора подтверждения вставки.

<p align="center">
  <a href=".github/readme-img/vd_manual.gif"><img src=".github/readme-img/vd_manual.gif" width="832" alt="Ручное копирование из окна результата после смены активного поля"></a>
</p>

</details>

<details>
<summary><strong>Доступ к API и ошибки распознавания</strong></summary>

Для проверки ключа Voice Dictator запрашивает список моделей. Если проверка прошла, а диктовка не работает, проверьте доступ к выбранной модели, [баланс API](https://platform.openai.com/settings/organization/billing) и [лимиты](https://platform.openai.com/settings/organization/limits).

Последняя ошибка доступна в меню трея. При ответе `401` запись блокируется до замены ключа или успешной проверки. После сетевого сбоя вводить ключ заново не нужно.

<p align="center">
  <a href=".github/readme-img/vd_error.gif"><img src=".github/readme-img/vd_error.gif" width="916" alt="Повторная проверка сохранённого ключа после сетевого сбоя"></a>
</p>

</details>

<details>
<summary><strong>Журнал приложения</strong></summary>

В Windows журналы находятся в `%LOCALAPPDATA%\voicedictator\logs`. Имя файла – `voicedictator.log.ГГГГ-ММ-ДД`, дата по UTC.

Если вместо автовставки открылось окно результата, найдите строку `manual paste required`. В поле `reason` указана причина отказа.

</details>

<details>
<summary><strong>Отмена записи и обработки</strong></summary>

Если отменить диктовку во время записи, аудио не отправится в OpenAI. Распознавание и правку можно прервать из меню трея. Начавшуюся вставку отменить нельзя.

В режиме **По нажатию** обработку можно отменить тем же сочетанием клавиш. Чтобы избежать случайной отмены, приложение игнорирует первое нажатие в течение двух секунд после автостопа.

</details>

<details>
<summary><strong>Обработка и хранение данных</strong></summary>

Паузы в речи определяет локальный детектор Silero VAD. Для распознавания и правки Voice Dictator обращается к `api.openai.com`.

Voice Dictator может разбить запись длиннее 30 секунд на части. Если хотя бы одну из них не удалось распознать, вставки не будет. Если ответ с правкой оборвался или исправленный текст длиннее 5000 символов, останется полная расшифровка.

Ключ API сохраняется в системном хранилище, версии текста – в памяти приложения. Voice Dictator не ведёт историю диктовок. Ключ, аудио и текст в журнал не попадают.

</details>

<details>
<summary><strong>Буфер обмена и поддержка платформ</strong></summary>

В Windows при автовставке текст диктовки заменяет содержимое буфера обмена независимо от формата. Текст остаётся в буфере для повторной вставки через `Ctrl+V`.

Если журнал буфера обмена (`Win+V`) включён, его ведёт Windows. Voice Dictator не очищает журнал и не меняет его настройки.

В macOS и Linux X11 автовставка пока недоступна.

</details>

## Сборка

<details>
<summary><strong>Portable EXE для Windows x64</strong></summary>

Для сборки нужны [Rust 1.88+](https://rustup.rs/), Node.js 22, CMake и [Build Tools for Visual Studio 2022](https://aka.ms/vs/17/release/vs_buildtools.exe) с набором **Desktop development with C++**. Скрипт ищет Build Tools в стандартном каталоге.

```powershell
npm ci
.\build.bat
```

[build.bat](build.bat) берёт версию из [tauri.conf.json](src-tauri/tauri.conf.json). Готовый файл – `dist/Voice Dictator-0.2.3-win-x64-Portable.exe`. Если путь слишком длинный для MSBuild, укажите короткий абсолютный путь в `CARGO_TARGET_DIR`.

</details>

<details>
<summary><strong>Разработка и тесты</strong></summary>

После `npm ci` приложение можно запустить через [dev.bat](dev.bat). Команда `npm run build` собирает только веб-интерфейс.

```powershell
npm run check
.\check-all.bat
node --test tests/portable-build.test.mjs
```

[check-all.bat](check-all.bat) запускает `cargo check`, Clippy, тесты Rust и проверку форматирования. Тесты сборки Portable работают во временных каталогах.

</details>

<details>
<summary><strong>Структура проекта</strong></summary>

- [src/routes](src/routes) и [src/lib](src/lib) – окна, компоненты Svelte и команды интерфейса.
- [src-tauri/src](src-tauri/src) – управление диктовкой, настройками и окнами.
- [audio](src-tauri/src/audio), [stt](src-tauri/src/stt) и [enhance](src-tauri/src/enhance) – запись, распознавание и правка.
- [paste](src-tauri/src/paste) – проверка поля, буфер обмена и вставка.
- [scripts](scripts) и [tests](tests) – сборка Portable и её тесты.

</details>

## Лицензия

[MIT](LICENSE)<br>
Шрифт Noto Sans – [SIL Open Font License 1.1](static/Noto-Sans-OFL.txt)
