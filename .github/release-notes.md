A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.11.0

- **Music.** `Enter` on a song plays it right here, then the rest of the folder, while you go on working with files. The bar at the bottom shows the song, the time and what comes next.
- **Player controls.** `v` pauses from any window, `<` and `>` switch songs, `M` goes to the player for seeking, volume and repeat. The mouse works too: click the line or the buttons, turn the wheel for volume.
- **Tidy up (`i o`) sorts by format.** `Documents/PDF`, `Music/FLAC`, `Photos/JPG/2026-12`. Scripts and data files (JSON, YAML, XML) get folders of their own, archives stay together. Press it inside an already sorted folder to split it by format.
- **Your rules are safe.** The new rules replace `tidy.toml` only if you have not changed it. `{ext}` in a folder name stands for the format.

Over SSH the music plays on the computer easy-tui runs on. To open songs in your usual player instead, set `play_music = false` in `config.toml`.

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

## Что нового в 0.11.0

- **Музыка.** `Enter` на песне включает её прямо здесь, за ней играют остальные песни папки, а вы продолжаете работать с файлами. Полоска внизу показывает песню, время и что будет дальше.
- **Управление.** `v` ставит на паузу из любого окна, `<` и `>` переключают песни, `M` переходит к плееру: перемотка, громкость, повтор. Работает и мышь: щелчок по линии и кнопкам, колесо меняет громкость.
- **Порядок в папке (`i o`) теперь и по форматам.** `Документы/PDF`, `Музыка/FLAC`, `Фото/JPG/2026-12`. У скриптов и данных (JSON, YAML, XML) свои папки, архивы лежат вместе. Нажмите внутри уже разложенной папки, и она поделится по форматам.
- **Ваши правила в сохранности.** Новые правила заменяют `tidy.toml`, только если вы его не меняли. `{ext}` в имени папки означает формат.

По SSH музыка играет на том компьютере, где запущен easy-tui. Чтобы песни открывал привычный плеер, поставьте `play_music = false` в `config.toml`.

### Установка на Arch Linux, Manjaro, EndeavourOS

Скачайте файл для своего процессора: `x86_64` — Intel/AMD, `aarch64` — ARM. В папке с файлом выполните:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

Вторая команда ставит утилиты для поиска, архивов, музыки, превью PDF и видео, сетевых и облачных хранилищ. Без них программа запустится, но эти возможности работать не будут.

Запуск: `easy-tui`. Обновление: скачайте новый файл и повторите первую команду. Удаление: `sudo pacman -R easy-tui`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
