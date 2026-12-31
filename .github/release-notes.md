A terminal file manager with previews, panels and background operations. English and Russian interface.

## What's new in 0.10.0

- **Interrupted copies continue.** If the drive or network disappears, the disk fills up or you quit, press `P`, then `Space` to go on from the same place, even after a restart.
- **Who is using it (`i w`).** If a drive cannot be ejected, see which programs keep it busy and close them right there. Works for files and folders too.
- **Search inside PDF and Word (`g r`).** PowerPoint and LibreOffice files too. Results are grouped by file, with the found place shown next to them.
- **Tidy up a folder (`i o`).** Sorts Downloads into folders, photos by month. You see the plan first, and `u` puts everything back. The rules are yours to change.
- **Converter (`i v`).** Shrink a video, turn iPhone photos into JPG, extract sound to MP3. The expected size is shown before you start.
- **Previous versions (`i h`).** Every save in the built-in editor keeps the old content. See what changed and bring any version back.
- **Folder snapshot (`i n`).** Remember a folder and later see what appeared, changed or vanished.
- **Computer name on every window.** It is in the window title and at the bottom left, in its own color, so SSH windows no longer get mixed up.
- **USB drive test (`i t`).** Real reading and writing speed, and whether the capacity is real or the drive is a fake.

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

## Что нового в 0.10.0

- **Докачка.** Если пропал диск или сеть, кончилось место или вы закрыли программу, нажмите `P`, затем `Space`, и копирование продолжится с того же места, даже после перезапуска.
- **Кто держит (`i w`).** Если флешка не извлекается, видно, какие программы её заняли, и их можно закрыть прямо там. Работает и для файлов с папками.
- **Поиск внутри PDF и Word (`g r`).** А ещё в PowerPoint и LibreOffice. Найденное собрано по файлам, рядом видно само место.
- **Порядок в папке (`i o`).** Раскладывает Загрузки по папкам, фото по месяцам. Сначала показывает план, `u` возвращает всё как было. Правила можно менять.
- **Преобразование (`i v`).** Сжать видео, превратить фото с iPhone в JPG, вытащить звук в MP3. Сколько займёт результат, видно заранее.
- **Прошлые версии (`i h`).** Каждое сохранение во встроенном редакторе оставляет прежнее содержимое. Видно, что менялось, и любую версию можно вернуть.
- **Снимок папки (`i n`).** Запомните папку, а позже увидите, что в ней появилось, изменилось и пропало.
- **Имя компьютера на каждом окне.** В заголовке и слева внизу, у каждого имени свой цвет: окна разных серверов по SSH больше не перепутать.
- **Проверка флешки (`i t`).** Настоящая скорость чтения и записи и честный ли объём, или это подделка.

### Установка на Arch Linux, Manjaro, EndeavourOS

Скачайте файл для своего процессора: `x86_64` — Intel/AMD, `aarch64` — ARM. В папке с файлом выполните:

```bash
sudo pacman -U ./easy-tui-*-linux-x86_64.pkg.tar.zst
sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3
```

Вторая команда ставит утилиты для поиска, архивов, превью PDF и видео, сетевых и облачных хранилищ. Без них программа запустится, но эти возможности работать не будут.

Запуск: `easy-tui`. Обновление: скачайте новый файл и повторите первую команду. Удаление: `sudo pacman -R easy-tui`.

**Windows:** для картинок нужен Windows Terminal 1.22 или новее. **macOS:** после установки один раз выполните команду `xattr` из списка выше.
