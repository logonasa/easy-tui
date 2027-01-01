<div align="center">

<img src="packaging/icon.svg" width="120" alt="">

# easy-tui

**Файловый менеджер для терминала.**<br>
Превью, панели, копирование в фоне, поиск внутри документов и облачные хранилища, с клавиатуры или мышью.

<img alt="Linux" src="https://img.shields.io/badge/Linux-8ec07c?style=flat-square&labelColor=282828"> <img alt="macOS" src="https://img.shields.io/badge/macOS-fabd2f?style=flat-square&labelColor=282828"> <img alt="Windows" src="https://img.shields.io/badge/Windows-83a598?style=flat-square&labelColor=282828"> <img alt="FreeBSD" src="https://img.shields.io/badge/FreeBSD-fb4934?style=flat-square&labelColor=282828"> <img alt="Rust" src="https://img.shields.io/badge/Rust-fe8019?style=flat-square&labelColor=282828"> <img alt="MIT" src="https://img.shields.io/badge/лицензия-MIT-b8bb26?style=flat-square&labelColor=282828">

[English](README.md) · **Русский**

[Установка](#установка) · [Первые клавиши](#первые-клавиши) · [Руководство](docs/guide.ru.md)

<img src="docs/images/ru/tour.webp" width="100%" alt="easy-tui в работе">

</div>

## Как это выглядит

<table>
<tr>
<td width="50%" valign="top">

<img src="docs/images/ru/tidy.webp" alt="Порядок в папке">

**Порядок в папке**<br>
`i o` раскладывает Загрузки по видам и форматам, фото ещё и по месяцам. Сначала показывает план, а `u` возвращает всё как было.

</td>
<td width="50%" valign="top">

<img src="docs/images/ru/search.webp" alt="Поиск внутри документов">

**Поиск внутри документов**<br>
`g r` ищет в текстах, PDF, Word, PowerPoint и LibreOffice и сразу показывает найденное место.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/ru/replace.webp" alt="Замена текста во многих файлах">

**Замена текста во многих файлах**<br>
`Ctrl+R` в поиске `g r`: каждая строка показана как есть и какой станет. Лишнее снимается, а `u` возвращает всё.

</td>
<td width="50%" valign="top">

<img src="docs/images/ru/find.webp" alt="Поиск по виду, размеру и дате">

**Поиск по виду, размеру и дате**<br>
`g w` найдёт, скажем, видео больше 1 ГБ старше года. Отметьте найденное и сразу скопируйте, перенесите или удалите.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/ru/convert.webp" alt="Преобразование">

**Преобразование**<br>
`i v` сжимает видео, превращает фото HEIC в JPG, вытаскивает звук в MP3. Сколько займёт результат, видно заранее.

</td>
<td width="50%" valign="top">

<img src="docs/images/ru/copy.webp" alt="Копирование под контролем">

**Копирование под контролем**<br>
Пауза, лимит и график скорости. Если пропал диск или вы закрыли программу, копирование потом продолжится с того же места.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/ru/versions.webp" alt="Правка с возвратом">

**Правка с возвратом**<br>
Файл правится прямо в превью. `i h` показывает прошлые версии и что в них менялось, и возвращает любую.

</td>
<td width="50%" valign="top">

<img src="docs/images/ru/archive.webp" alt="Архив как папка">

**Архив как папка**<br>
В zip или 7z можно зайти, как в папку, и скопировать один файл, не распаковывая остальное.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/ru/music.webp" alt="Музыка">

**Музыка**<br>
`Enter` на песне включает её и остальные песни папки, а вы продолжаете работать с файлами.

</td>
<td width="50%" valign="top">

<img src="docs/images/ru/storage.png" alt="Хранилища">

**Сеть и облака**<br>
`g s` открывает S3, SMB, NFS, SFTP, WebDAV, Google Drive и другие как обычные папки.

</td>
</tr>
</table>

## А ещё

- **Превью** кода, Markdown, картинок, PDF, документов Office, архивов, звука и видео.
- **Хранилища** как обычные папки: S3 и MinIO, SMB, NFS, SFTP, FTP, WebDAV, Google Drive, OneDrive, Dropbox.
- **Переименование по правилам** (`R`): замена, номера, дата съёмки. Новые имена видны заранее.
- **Корзина как папка:** видно, откуда каждый файл, и его можно вернуть.
- **Снимок папки** (`i n`): позже увидите, что в ней появилось, изменилось и пропало.
- **Диски:** сколько занято, безопасное извлечение (`F2`), настоящая скорость и объём (`i t`), какая программа держит флешку (`i w`).
- **Что занимает место, одинаковые файлы, контрольные суммы, синхронизация папок, сравнение файлов, права** — всё на клавише `i`.
- **Журналы** обновляются в превью сами.
- **Встроенный терминал** и свои команды на любых клавишах.
- **Имя компьютера** на каждом окне: сессии SSH не перепутать.
- **Мышь и перетаскивание,** интерфейс на русском и английском.

## Установка

Linux, macOS, FreeBSD:

```sh
curl -fsSL https://raw.githubusercontent.com/logonasa/easy-tui/main/install.sh | sh
```

Windows, в PowerShell:

```powershell
irm https://raw.githubusercontent.com/logonasa/easy-tui/main/install.ps1 | iex
```

Скрипт сам выберет пакет для вашей системы, проверит контрольную сумму и поставит утилиты. Чтобы обновиться, запустите его ещё раз. Если нет curl (Alpine): `wget -qO- https://raw.githubusercontent.com/logonasa/easy-tui/main/install.sh | sh`. На серверах можно обойтись без утилит: `… | sh -s -- --no-tools`.

### Сразу на много компьютеров

Запишите хосты в файл, по одному в строке (`root@10.0.0.5` или имя из `~/.ssh/config`), и запустите с любого компьютера, у которого есть к ним ключи SSH:

```sh
wget https://raw.githubusercontent.com/logonasa/easy-tui/main/install.sh
sh install.sh --hosts hosts.txt --no-tools
```

Хосты с Linux, macOS, FreeBSD и Windows можно смешивать. В конце видно, где не получилось и почему. При повторном запуске хосты с последней версией пропускаются.

### Вручную

Пакеты лежат в [релизах](https://github.com/logonasa/easy-tui/releases). Процессор: `x86_64` и `amd64` — Intel/AMD, `aarch64` и `arm64` — ARM.

| Система | Файл | Установка |
|---|---|---|
| Windows 10/11 | `…-windows-x86_64-setup.exe` | двойной щелчок; fzf, 7-Zip, poppler, ffmpeg и rclone внутри |
| Windows, без установки | `…-windows-x86_64.exe` | просто запустить; утилиты ставятся отдельно |
| macOS 13+ | `…-arm64.dmg` (Apple Silicon), `…-x86_64.dmg` (Intel) | перетащить в «Программы» и выполнить команду ниже; утилиты внутри |
| Debian, Ubuntu | `…-linux-….deb` | `sudo apt install ./файл.deb` |
| Fedora, RHEL, openSUSE | `…-linux-….rpm` | `sudo dnf install ./файл.rpm`, в openSUSE `sudo zypper install --allow-unsigned-rpm ./файл.rpm` |
| Arch, Manjaro, EndeavourOS | `…-linux-….pkg.tar.zst` | `sudo pacman -U ./файл.pkg.tar.zst`, затем `sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3` |
| Alpine | `…-linux-….apk` | `apk add --allow-untrusted ./файл.apk`, затем `apk add fzf 7zip poppler-utils ffmpeg ffplay rclone fuse3` |
| FreeBSD 14 и 15 | `…-freebsd-amd64.pkg` | `pkg add ./файл.pkg`, затем `pkg install fzf 7-zip poppler-utils ffmpeg rclone` |

Пакеты не подписаны. На маке после установки один раз выполните:

```sh
xattr -dr com.apple.quarantine /Applications/easy-tui.app
```

Windows покажет SmartScreen: «Подробнее» → «Выполнить в любом случае». `.apk` — это Alpine Linux, а не Android.

fzf, 7-Zip, poppler, ffmpeg и rclone не обязательны: без них программа работает, не будет только связанной с ними возможности. [Что для чего](docs/guide.ru.md#необязательные-утилиты).

### Из исходников

Нужен свежий стабильный [Rust](https://rustup.rs). Системных библиотек не требуется.

```sh
cargo install --locked --path crates/easy-tui
easy-tui --check      # что найдено в системе и что умеет терминал
```

Так же и обновлять, после `git pull`. Как собрать пакеты и dmg, написано [в руководстве](docs/guide.ru.md#сборка-из-исходников).

## Первые клавиши

| Клавиши | Действие |
|---|---|
| `↑` `↓` `Enter` `←` | двигаться, открыть, назад |
| `Space` | выделить файлы |
| `Ctrl+c` `Ctrl+x` `Ctrl+v` | копировать, вырезать, вставить |
| `d` `u` | в корзину, отменить |
| `f` `g r` `g w` | найти файл по имени, текст внутри файлов, файлы по виду, размеру и дате |
| `e` | править файл в превью |
| `t` | ещё одна панель |
| `i` | инструменты: порядок, преобразование, сравнение, место на диске… |
| `g s` | сетевые и облачные хранилища |
| `F1` | все команды с поиском |

Остальное — в **[руководстве](docs/guide.ru.md)**: все клавиши, подключение хранилищ, свои команды, настройка.

## Лицензия

[MIT](LICENSE). У программ, вложенных в версии для Windows и macOS, [свои лицензии](THIRD-PARTY.md).
