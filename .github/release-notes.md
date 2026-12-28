A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.8.0

- **Pasting no longer overwrites silently.** `Ctrl+V` shows all taken names in one list, with sizes and which file is newer. For each one choose replace, skip or keep both, or press `a` to apply the choice to all.
- **Trash inside the program (`g t`).** See where each file came from and when it was deleted, put it back, look into deleted folders, or empty the trash. On macOS this includes files deleted in Finder.
- **Edit text right in the preview (`e`).** With undo, syntax colors and mouse selection. If another program changes the file meanwhile, easy-tui asks instead of overwriting it.
- **Live logs.** A `.log` file opens at its end and new lines appear by themselves, with errors in red and warnings in yellow. Scroll up to pause.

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

## Что нового в 0.8.0

- **Вставка больше ничего не затирает молча.** `Ctrl+V` показывает все совпавшие имена одним списком: размеры и какой файл новее. Для каждого можно выбрать «заменить», «пропустить» или «оставить оба», а `a` ставит всем так же.
- **Корзина внутри программы (`g t`).** Видно, откуда файл и когда удалён. Его можно вернуть, заглянуть в удалённую папку или очистить корзину. На macOS работает и для файлов, удалённых в Finder.
- **Правка текста прямо в превью (`e`).** С отменой, подсветкой и выделением мышью. Если файл тем временем изменила другая программа, easy-tui спросит, а не затрёт её правку.
- **Живой журнал.** Файл `.log` открывается с конца, новые строки появляются сами, ошибки красные, предупреждения жёлтые. Прокрутите вверх, и журнал замрёт.

### Установка на Arch Linux, Manjaro, EndeavourOS

Скачайте файл для своего процессора: `x86_64` — Intel/AMD, `aarch64` — ARM. В папке с файлом выполните:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

Вторая команда ставит утилиты для поиска, архивов, превью PDF и видео, сетевых и облачных хранилищ. Без них программа запустится, но эти возможности работать не будут.

Запуск: `easy-tui`. Обновление: скачайте новый файл и повторите первую команду. Удаление: `sudo pacman -R easy-tui`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
