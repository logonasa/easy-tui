<div align="center">

<img src="packaging/icon.svg" width="120" alt="">

# easy-tui

**A file manager for your terminal.**<br>
Previews, panels, background copying, search inside documents and cloud storage, all from the keyboard or the mouse.

<img alt="Linux" src="https://img.shields.io/badge/Linux-8ec07c?style=flat-square&labelColor=282828"> <img alt="macOS" src="https://img.shields.io/badge/macOS-fabd2f?style=flat-square&labelColor=282828"> <img alt="Windows" src="https://img.shields.io/badge/Windows-83a598?style=flat-square&labelColor=282828"> <img alt="FreeBSD" src="https://img.shields.io/badge/FreeBSD-fb4934?style=flat-square&labelColor=282828"> <img alt="Rust" src="https://img.shields.io/badge/Rust-fe8019?style=flat-square&labelColor=282828"> <img alt="MIT" src="https://img.shields.io/badge/license-MIT-b8bb26?style=flat-square&labelColor=282828">

**English** · [Русский](README.ru.md)

[Install](#installation) · [First keys](#first-keys) · [Guide](docs/guide.md)

<img src="docs/images/en/tour.webp" width="100%" alt="easy-tui in action">

</div>

## See it in action

<table>
<tr>
<td width="50%" valign="top">

<img src="docs/images/en/tidy.webp" alt="Tidy up a folder">

**Tidy up a folder**<br>
`i o` sorts Downloads into folders by type and format, photos also by month. You see the plan first, and `u` puts everything back.

</td>
<td width="50%" valign="top">

<img src="docs/images/en/search.webp" alt="Search inside documents">

**Search inside documents**<br>
`g r` looks inside text files, PDF, Word, PowerPoint and LibreOffice, and shows the place it found.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/en/replace.webp" alt="Replace text in many files">

**Replace text in many files**<br>
`Ctrl+R` in the `g r` search shows every line as it is and as it will be. Skip what you don't need, and `u` brings it all back.

</td>
<td width="50%" valign="top">

<img src="docs/images/en/find.webp" alt="Find files by kind, size and date">

**Find files by kind, size and date**<br>
`g w` finds, say, videos over 1 GB older than a year. Mark them and copy, move or delete them at once.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/en/convert.webp" alt="Convert files">

**Convert files**<br>
`i v` shrinks a video, turns HEIC photos into JPG or extracts sound to MP3. The expected size is shown before you start.

</td>
<td width="50%" valign="top">

<img src="docs/images/en/copy.webp" alt="Copying under control">

**Copying under control**<br>
Pause, speed limit and a speed graph. If a drive disappears or you quit, the copy continues later from the same place.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/en/versions.webp" alt="Edit and go back">

**Edit and go back**<br>
Edit a file right in the preview. `i h` shows its previous versions, what changed in each, and brings any of them back.

</td>
<td width="50%" valign="top">

<img src="docs/images/en/archive.webp" alt="Archives as folders">

**Archives as folders**<br>
Go into a zip or 7z like into a folder and copy out a single file, without extracting the rest.

</td>
</tr>
<tr>
<td width="50%" valign="top">

<img src="docs/images/en/music.webp" alt="Music">

**Music**<br>
`Enter` on a song plays it and the rest of the folder while you go on working with files.

</td>
<td width="50%" valign="top">

<img src="docs/images/en/storage.png" alt="Storage">

**Network and cloud storage**<br>
`g s` opens S3, SMB, NFS, SFTP, WebDAV, Google Drive and others as ordinary folders.

</td>
</tr>
</table>

## And also

- **Previews** of code, Markdown, images, PDF, Office documents, archives, audio and video.
- **Storage** opened as ordinary folders: S3 and MinIO, SMB, NFS, SFTP, FTP, WebDAV, Google Drive, OneDrive, Dropbox.
- **Renaming by rules** (`R`): replace text, add numbers or the date a photo was taken. You see the new names first.
- **Trash as a folder:** see where each file came from and put it back.
- **Folder snapshots** (`i n`): find out later what appeared, changed or vanished.
- **Drives:** used space, safe ejecting (`F2`), real speed and real capacity (`i t`), which program keeps a drive busy (`i w`).
- **Disk usage, duplicates, checksums, folder sync, file comparison, permissions,** all behind the `i` key.
- **Logs** that update in the preview as they grow.
- **A built-in terminal** and your own commands on any keys.
- **The computer name** on every window, so SSH sessions are easy to tell apart.
- **Mouse, drag and drop,** English and Russian interface.

## Installation

Linux, macOS, FreeBSD:

```sh
curl -fsSL https://raw.githubusercontent.com/logonasa/easy-tui/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/logonasa/easy-tui/main/install.ps1 | iex
```

The script picks the package for your system, verifies its checksum and installs the tools too. Run it again to update. No curl (Alpine)? `wget -qO- https://raw.githubusercontent.com/logonasa/easy-tui/main/install.sh | sh`. On servers you can skip the tools: `… | sh -s -- --no-tools`.

### Many computers at once

Put the hosts into a file, one per line (`root@10.0.0.5` or a name from `~/.ssh/config`), and run this from any computer with SSH keys to them:

```sh
wget https://raw.githubusercontent.com/logonasa/easy-tui/main/install.sh
sh install.sh --hosts hosts.txt --no-tools
```

Linux, macOS, FreeBSD and Windows hosts can be mixed. At the end you see which ones failed and why. Running it again skips the hosts that are already up to date.

### By hand

Packages are on the [releases page](https://github.com/logonasa/easy-tui/releases). `x86_64` and `amd64` mean Intel/AMD, `aarch64` and `arm64` mean ARM.

| System | File | How to install |
|---|---|---|
| Windows 10/11 | `…-windows-x86_64-setup.exe` | double-click; fzf, 7-Zip, poppler, ffmpeg and rclone are included |
| Windows, portable | `…-windows-x86_64.exe` | just run it; install the tools separately |
| macOS 13+ | `…-arm64.dmg` (Apple silicon), `…-x86_64.dmg` (Intel) | drag to Applications, then run the command below; tools are included |
| Debian, Ubuntu | `…-linux-….deb` | `sudo apt install ./file.deb` |
| Fedora, RHEL, openSUSE | `…-linux-….rpm` | `sudo dnf install ./file.rpm`; openSUSE: `sudo zypper install --allow-unsigned-rpm ./file.rpm` |
| Arch, Manjaro, EndeavourOS | `…-linux-….pkg.tar.zst` | `sudo pacman -U ./file.pkg.tar.zst`, then `sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3` |
| Alpine Linux | `…-linux-….apk` | `apk add --allow-untrusted ./file.apk`, then `apk add fzf 7zip poppler-utils ffmpeg ffplay rclone fuse3` |
| FreeBSD 14 and 15 | `…-freebsd-amd64.pkg` | `pkg add ./file.pkg`, then `pkg install fzf 7-zip poppler-utils ffmpeg rclone` |

The packages are not signed. On macOS, run this once after installing:

```sh
xattr -dr com.apple.quarantine /Applications/easy-tui.app
```

On Windows, SmartScreen shows a warning: choose “More info”, then “Run anyway”.

fzf, 7-Zip, poppler, ffmpeg and rclone are optional: without them easy-tui works, only the matching feature is missing. [What each tool is for](docs/guide.md#optional-tools).

### From source

You need a recent stable [Rust](https://rustup.rs). No system libraries are required.

```sh
cargo install --locked --path crates/easy-tui
easy-tui --check      # shows which tools were found and what your terminal supports
```

To build the packages: `packaging/build-packages.sh` on Linux x86_64 (Linux, Windows, FreeBSD) and `packaging/macos/build-dmg.sh all` on a Mac, or on Linux in the Docker image from `packaging/macos/linux`. The requirements are listed at the top of each script.

## First keys

| Keys | Action |
|---|---|
| `↑` `↓` `Enter` `←` | move, open, go back |
| `Space` | select files |
| `Ctrl+c` `Ctrl+x` `Ctrl+v` | copy, cut, paste |
| `d` `u` | move to trash, undo |
| `f` `g r` `g w` | find a file by name, text inside files, files by kind, size and date |
| `e` | edit a file in the preview |
| `t` | one more panel |
| `i` | tools: tidy up, convert, compare, disk usage… |
| `g s` | network and cloud storage |
| `F1` | all commands, searchable |

Everything else is in the **[guide](docs/guide.md)**: every key, storage setup, your own commands, configuration.

## License

[MIT](LICENSE). The programs bundled with the Windows and macOS versions have [their own licenses](THIRD-PARTY.md). The code comments are in Russian; issues and pull requests in English or Russian are welcome.
