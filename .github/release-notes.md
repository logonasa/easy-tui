A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.6.0

- **Archives as folders.** Press `Enter` on an archive to open it without extracting, extract it, or open it in another app. Copy out just the files you need with `Ctrl+C` and `Ctrl+V`.
- **Your own commands on any keys (`g k`).** One line such as `"x d" = "df -Th"` is enough, and it works as soon as you save the file.
- **`F1` runs commands** and finds them by similar words: "zip" finds "Compress".
- **Frequent folders (`g f`).** Type a few letters to jump to a folder you use often.
- **File comparison (`i f`).** Compare two marked files, or one file with the last git commit.
- **Panels from last time open at startup.** Turn it off with `restore_panels = false`.

## Downloads

| System | File |
|---|---|
| Windows 10/11, Server | `windows-x86_64-setup.exe` (tools included) or `windows-x86_64.exe` (no installation) |
| macOS 13+, Apple silicon | `arm64.dmg` |
| macOS 13+, Intel | `x86_64.dmg` |
| Debian, Ubuntu | `.deb` |
| Fedora, RHEL, openSUSE | `.rpm` |
| Alpine | `.apk` (not for Android) |
| FreeBSD 14 and 15 | `.pkg` |

For Linux and FreeBSD, `x86_64` and `amd64` mean Intel/AMD, `aarch64` means ARM.

- **Windows:** images need Windows Terminal 1.22 or newer: `winget install Microsoft.WindowsTerminal`. Network storage also needs WinFsp: `winget install WinFsp.WinFsp`.
- **macOS:** after installing, run once: `xattr -dr com.apple.quarantine /Applications/easy-tui.app`
- The packages are not signed. Checksums are in `SHA256SUMS.txt`.
- `third-party-sources.tar` holds the source code of the bundled tools. You don't need it to run easy-tui.

---

## Что нового в 0.6.0

- **Архив как папка.** `Enter` на архиве предлагает открыть его без распаковки, распаковать или отдать другой программе. Нужные файлы копируются через `Ctrl+C` и `Ctrl+V`.
- **Свои команды на клавишах (`g k`).** Достаточно строки вроде `"x d" = "df -Th"`, она работает сразу после сохранения файла.
- **`F1` запускает команды** и находит их по похожим словам: «упаковать» приведёт к «Сжать».
- **Частые папки (`g f`).** Пара букв, и вы в нужной папке.
- **Сравнение файлов (`i f`).** Два отмеченных файла или файл с последним коммитом git.
- **При запуске открываются панели прошлого раза.** Отключается: `restore_panels = false`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
