# Changelog

## [0.2.0] — 2026-12-11

### Added

- Нативное Qt-приложение вместо веб-интерфейса; сборка `TranslateBook.exe` через PyInstaller.
- Windows-установщик (Inno Setup): шаг ввода API-ключа, добавление в `PATH`, запуск после установки.
- Сборка Qt UI перед упаковкой в release CI; Qt smoke test и `ruff` в CI.
- Проверка payload при переводе и версия из git-тега.

### Changed

- Unix-паковка: убран `booktrans-ui`, версия обновляется BSD-sed-совместимым способом.

## [0.1.0] — 2026-12-11

### Added

- Пайплайн перевода книг через LLM: `EPUB` / `PDF` / `MD` / `TXT` → `MD` / `TXT` / `EPUB`.
- Чанкинг по предложениям, `--resume`, оффлайн `--dry-run`, OpenAI-совместимый API.
- CI на stable, MSRV 1.87.
