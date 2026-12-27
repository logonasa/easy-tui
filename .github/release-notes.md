A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.7.0

- **Disks in the sidebar show their file system, used space and total size.** The bar turns yellow at 75% and red at 90%. This works for USB drives and for connected storage such as SMB, NFS, SFTP and cloud drives, if the server reports its size.
- **Safe ejection (`F2`).** easy-tui asks first and warns you if the same device has other volumes. If the drive is in use, Linux and macOS show by which program.
- **Stuck uploads are visible.** If a file cannot be uploaded to a storage, the storage name turns red and easy-tui tells you which file and what to do.
- **Files can no longer be pasted at the top level of S3,** where only buckets are allowed. They used to wait in the upload queue forever.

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

## Что нового в 0.7.0

- **У дисков в боковой панели видны файловая система, занятое место и общий размер.** Полоска желтеет с 75% и краснеет с 90%. Работает для флешек и для подключённых хранилищ: SMB, NFS, SFTP, облачных дисков, если сервер сообщает размер.
- **Безопасное извлечение (`F2`).** Программа спросит подтверждение и предупредит, если на том же устройстве есть другие разделы. Если диск занят, на Linux и macOS видно, какой программой.
- **Видно, что застряло при выгрузке.** Если файл не загружается в хранилище, имя хранилища краснеет, а программа подсказывает, какой это файл и что делать.
- **В корень S3 больше нельзя вставить файл:** там бывают только бакеты, и файл вечно висел бы в очереди.

### Установка на Arch Linux, Manjaro, EndeavourOS

Скачайте файл для своего процессора: `x86_64` — Intel/AMD, `aarch64` — ARM. В папке с файлом выполните:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

Вторая команда ставит утилиты для поиска, архивов, превью PDF и видео, сетевых и облачных хранилищ. Без них программа запустится, но эти возможности работать не будут.

Запуск: `easy-tui`. Обновление: скачайте новый файл и повторите первую команду. Удаление: `sudo pacman -R easy-tui`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
