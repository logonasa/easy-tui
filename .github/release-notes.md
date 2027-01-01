A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.12.0

- **Replace text in many files.** In the `g r` search press `Ctrl+R` (or `g R` right away): every line is shown as it is and as it will be. Skip any with `Space`. Nothing changes until you press `Enter`.
- **Find files by kind, size and date (`g w`).** For example, videos over 1 GB not changed for more than a year. Mark what you found and copy, move or delete it at once.
- **Rename by rules (`R`).** Replace a part of the name, add numbers or the date a photo was taken. You see the new names first, and existing files are never overwritten.
- **Everything can be undone.** `u` brings back both the old text and the old names.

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

The second command installs the tools for search, archives, music, PDF and video previews, and network and cloud storage. easy-tui starts without them, but those features won't work.

To start: `easy-tui`. To update: download the new file and repeat the first command. To remove: `sudo pacman -R easy-tui`.

---

## Что нового в 0.12.0

- **Замена текста во многих файлах.** В поиске `g r` нажмите `Ctrl+R` (или сразу `g R`): каждая строка показана как есть и какой станет. Лишнее снимается через `Space`, а до `Enter` ничего не меняется.
- **Поиск по виду, размеру и дате (`g w`).** Например, видео больше 1 ГБ, которые не менялись больше года. Найденное можно отметить и сразу скопировать, перенести или удалить.
- **Переименование по правилам (`R`).** Заменить часть имени, пронумеровать, добавить дату съёмки. Новые имена видны заранее, занятые не перезаписываются.
- **Всё можно вернуть.** `u` отменяет и замену текста, и переименование.

### Установка на Arch Linux, Manjaro, EndeavourOS

Скачайте файл для своего процессора: `x86_64` — Intel/AMD, `aarch64` — ARM. В папке с файлом выполните:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

Вторая команда ставит утилиты для поиска, архивов, музыки, превью PDF и видео, сетевых и облачных хранилищ. Без них программа запустится, но эти возможности работать не будут.

Запуск: `easy-tui`. Обновление: скачайте новый файл и повторите первую команду. Удаление: `sudo pacman -R easy-tui`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
