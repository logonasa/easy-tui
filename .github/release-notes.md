A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.9.0

- **Pause any operation.** Press `Space` in the Processes window or click the button. While one operation is paused, the next one in the queue starts.
- **Speed limit (`L`).** Choose 1, 5 or 20 MB/s or type your own, for everything including cloud uploads or for a single copy.
- **Operation details (`Enter`).** A large window with a speed graph, the current file, the number of files and the time left.
- **Notifications.** When an operation longer than 10 seconds ends while you are in another window, your system tells you. Change the time or turn it off with `notify_after` in the settings.

## Downloads

| System | File |
|---|---|
| Windows 10/11, Server | `windows-x86_64-setup.exe` (tools included) or `windows-x86_64.exe` (no installation) |
| macOS 13+, Apple silicon | `arm64.dmg` |
| macOS 13+, Intel | `x86_64.dmg` |
| Debian, Ubuntu | `.deb` |
| Fedora, RHEL, openSUSE | `.rpm` |
| Arch, Manjaro, EndeavourOS | `.pkg.tar.zst` |
| Alpine | `.apk` (not for Android) |
| FreeBSD 14 and 15 | `.pkg` |

For Linux and FreeBSD, `x86_64` and `amd64` mean Intel/AMD, `aarch64` means ARM.

- **Windows:** images need Windows Terminal 1.22 or newer: `winget install Microsoft.WindowsTerminal`. Network storage also needs WinFsp: `winget install WinFsp.WinFsp`.
- **macOS:** after installing, run once: `xattr -dr com.apple.quarantine /Applications/easy-tui.app`
- The packages are not signed. Checksums are in `SHA256SUMS.txt`.
- `third-party-sources.tar` holds the source code of the bundled tools. You don't need it to run easy-tui.

### Installing on Arch Linux, Manjaro, EndeavourOS

Download the file for your processor: `x86_64` for Intel/AMD, `aarch64` for ARM. In the folder with the file, run:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

The second command installs the tools for search, archives, PDF and video previews, and network and cloud storage. easy-tui starts without them, but those features won't work.

To start: `easy-tui`. To update: download the new file and repeat the first command. To remove: `sudo pacman -R easy-tui`.

---

## Что нового в 0.9.0

- **Пауза для любой операции.** `Space` в окне Processes или кнопка мышью. Пока одна операция на паузе, начинается следующая из очереди.
- **Лимит скорости (`L`).** 1, 5, 20 МБ/с или своё значение: для всего сразу, включая выгрузку в облака, или для одного копирования.
- **Подробности операции (`Enter`).** Большое окно с графиком скорости, текущим файлом, числом файлов и оставшимся временем.
- **Уведомления.** Если операция шла дольше 10 секунд и закончилась, пока вы в другом окне, система об этом скажет. Время меняет `notify_after` в настройках, там же можно выключить.

### Установка на Arch Linux, Manjaro, EndeavourOS

Скачайте файл для своего процессора: `x86_64` — Intel/AMD, `aarch64` — ARM. В папке с файлом выполните:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

Вторая команда ставит утилиты для поиска, архивов, превью PDF и видео, сетевых и облачных хранилищ. Без них программа запустится, но эти возможности работать не будут.

Запуск: `easy-tui`. Обновление: скачайте новый файл и повторите первую команду. Удаление: `sudo pacman -R easy-tui`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
