# Voice Dictator

[![version](https://img.shields.io/badge/version-0.1.2-blue)](CHANGELOG.md#012)
[![license](https://img.shields.io/badge/license-MIT-green)](LICENSE)
[![platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)](https://tauri.app)
[![tauri](https://img.shields.io/badge/built%20with-Tauri%20v2-24C8DB)](https://tauri.app)
[![rust](https://img.shields.io/badge/rust-1.88%2B-orange)](https://www.rust-lang.org)

Tray-first десктопное приложение для голосовой диктовки.

Выберите поле ввода, нажмите хоткей, произнесите текст и завершите запись.
Приложение отправит команду вставки в исходное поле или покажет текст в окне Result для копирования.
Транскрипция через OpenAI API, опциональное улучшение текста через LLM.
Работает из системного трея, без лишних окон.

## Settings

![Окно настроек Voice Dictator](.github/readme-img/vd_settings_demo.gif)

## Возможности

- Два режима записи: Toggle (нажал-говоришь-нажал) и Push-to-Talk (удержание)
- Онлайн STT через OpenAI API - модель настраивается
- Улучшение текста через LLM: пунктуация, грамматика (отключается)
- В Windows перед автоматической вставкой проверяются исходное поле и содержимое буфера обмена. Пустой буфер или обычный текст восстанавливаются, если пользователь за это время ничего не скопировал
- В режиме Toggle запись автоматически останавливается после паузы (по умолчанию 10 секунд). Для определения речи используется встроенный Silero VAD. В режиме удержания запись завершается при отпускании клавиш или по лимиту времени
- Если до порога автостопа речь не обнаружена, произошёл обрыв микрофона или отказал детектор, приложение сообщает об этом и не отправляет запись на распознавание
- Сохранённые в процессе диктовки настройки действуют со следующей записи. Горячую клавишу можно поменять после завершения диктовки
- Настройки через UI: хоткей, язык, модели STT и LLM, параметры записи
- Онбординг при первом запуске
- Уведомления о начале записи и результате диктовки

## Как получить текст

В Windows оставьте курсор в исходном поле. Если фокус изменился, поле нельзя определить или в буфере есть файлы, изображение либо форматированный текст, откроется **Result**. В macOS и Linux проверка поля и версии буфера пока недоступна, поэтому результат также открывается в этом окне. Нажмите **Copy**, чтобы скопировать текст. По умолчанию окно закрывается через 10 секунд. Чтобы оставить его открытым, снимите флажок **Auto-close**.

Если Windows отклонила сочетание клавиш, но текст остался в буфере, появится подсказка о ручной вставке через `Ctrl+V`. Уведомление **Paste command sent** означает, что команда отправлена. Редактор не подтверждает приём текста.

До начала отправки клавиш обработку можно отменить повторным нажатием хоткея или через **Cancel Processing** в трее. Если вставка уже началась, приложение завершит её и освободит буфер перед следующей записью.

## Стек

- **Tauri v2 + Rust** - бэкенд, системная интеграция
- **Svelte / SvelteKit** - UI настроек
- **OpenAI API** - STT (Whisper) + улучшение текста (Responses API)
- **cpal** - захват аудио (WASAPI / CoreAudio / ALSA)
- **Windows UI Automation, Win32 и enigo** для проверки поля, временной записи в буфер и отправки `Ctrl+V`
- **arboard** для копирования по кнопке Copy

## Требования

- Windows 10+ (проверено), macOS / Linux X11 (в процессе)
- API-ключ OpenAI
- [Rust toolchain](https://rustup.rs/)
- Node.js 18+

## Запуск для разработки

```bash
npm install
npm run tauri dev
```

При первом запуске приложение откроет окно Settings - введи API-ключ OpenAI.

## Windows-скрипты

В корне проекта есть `.bat`-скрипты для частых задач:

- `dev.bat` - запуск приложения в режиме разработки через `npm run tauri dev`
- `build.bat` - сборка portable exe в `dist/`
- `test.bat` - запуск Rust unit-тестов в `src-tauri/`
- `fmt.bat` - форматирование Rust-кода через `cargo fmt`
- `check-all.bat` - полная проверка перед коммитом: `cargo check`, `cargo clippy`, `cargo test`, `cargo fmt --check`

Для этих скриптов на Windows нужен установленный **Build Tools for Visual Studio 2022** с workload **Desktop development with C++**. Скачать именно версию 2022 можно по прямой ссылке Microsoft: [vs_buildtools.exe](https://aka.ms/vs/17/release/vs_buildtools.exe). Эта ссылка также указана в [Visual Studio 2022 Release History](https://learn.microsoft.com/en-us/visualstudio/releases/2022/release-history) в таблице **Evergreen bootstrappers** -> **Current 17.14** -> **Build Tools**.

Скрипты ожидают стандартный путь к окружению MSVC:

```text
C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat
```

`vcvars64.bat` подготавливает переменные окружения для компилятора и linker'а MSVC. Это нужно Rust/Tauri на Windows для сборки нативного приложения и зависимостей.

## Сборка

```bash
npm run build        # только фронтенд
cargo tauri build    # полный бандл (в src-tauri/)
```

## Лицензия

MIT
