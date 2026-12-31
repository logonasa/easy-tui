# easy-tui

A terminal file manager written in Rust: rich previews, several panels, background operations, search inside files, and network and cloud storage opened as ordinary folders.

**English** · [Русский](README.ru.md)

![A tour of easy-tui](docs/images/en/tour.gif)

| | |
|---|---|
| ![Image preview](docs/images/en/photo.png) | ![PDF preview](docs/images/en/pdf.png) |
| ![Search inside files](docs/images/en/search.png) | ![Storage](docs/images/en/storage.png) |

## Features

- **Previews:** code, Markdown, images, PDF, Office documents, archives, audio and video.
- **Quick edits** in the preview, and log files that update as they grow.
- **Interrupted copies continue** where they stopped, even after a restart or an unplugged drive.
- **Drive test:** real speed and real capacity of a USB stick, and which program keeps a file or drive busy.
- **Tidy up a folder:** Downloads sorted into Photos, Documents, Archives and so on, by your own rules.
- **Converter:** shrink a video, turn HEIC photos into JPG, extract sound to MP3.
- **Trash as a folder:** see where each file came from and put it back.
- **Panels:** as many as fit, with a sidebar for pinned folders and disks.
- **Background operations:** copying, moving and archiving with progress, a speed graph, pause, speed limit and cancelling. You get a notification when a long one ends.
- **Search:** by file name and, live as you type, inside files.
- **Storage:** S3 and MinIO, SMB, NFS, SFTP, FTP, WebDAV, Google Drive, OneDrive, Dropbox and more.
- **Archives as folders:** look inside and copy out single files without extracting everything.
- **Your own commands** on any keys, and a searchable list of everything on `F1`.
- **The computer name** in the window title and in the bottom left corner, with its own color for each computer, so SSH windows are easy to tell apart. `show_host = false` in `config.toml` hides it.
- **Built-in terminal** that follows the current folder, with text selection by mouse.
- **Mouse and drag and drop**, also between windows in terminals that support it.
- **English and Russian** interface, chosen from the system language.

Runs on Linux, macOS, Windows and FreeBSD.

## Installation

Packages are on the [releases page](https://github.com/logonasa/easy-tui/releases). `x86_64` and `amd64` mean Intel/AMD, `aarch64` and `arm64` mean ARM.

| System | File | How to install |
|---|---|---|
| Windows 10/11 | `…-windows-x86_64-setup.exe` | double-click; fzf, 7-Zip, poppler, ffmpeg and rclone are included |
| Windows, portable | `…-windows-x86_64.exe` | just run it; install the tools separately |
| macOS 13+ | `…-arm64.dmg` (Apple silicon), `…-x86_64.dmg` (Intel) | drag to Applications, then run the command below; tools are included |
| Debian, Ubuntu | `…-linux-….deb` | `sudo apt install ./file.deb` |
| Fedora, RHEL, openSUSE | `…-linux-….rpm` | `sudo dnf install ./file.rpm`; openSUSE: `sudo zypper install --allow-unsigned-rpm ./file.rpm` |
| Arch, Manjaro, EndeavourOS | `…-linux-….pkg.tar.zst` | `sudo pacman -U ./file.pkg.tar.zst`, then `sudo pacman -S --needed fzf 7zip poppler ffmpeg rclone fuse3` |
| Alpine Linux | `…-linux-….apk` | `apk add --allow-untrusted ./file.apk`, then `apk add fzf 7zip poppler-utils ffmpeg rclone fuse3` |
| FreeBSD 14 and 15 | `…-freebsd-amd64.pkg` | `pkg add ./file.pkg`, then `pkg install fzf 7-zip poppler-utils ffmpeg rclone` |

The packages are not signed. On macOS, run this once after installing:

```sh
xattr -dr com.apple.quarantine /Applications/easy-tui.app
```

On Windows, SmartScreen shows a warning: choose “More info”, then “Run anyway”.

### From source

You need a recent stable [Rust](https://rustup.rs). No system libraries are required.

```sh
cargo install --locked --path crates/easy-tui
easy-tui --check      # shows which tools were found and what your terminal supports
```

To build the packages: `packaging/build-packages.sh` on Linux x86_64 (Linux, Windows, FreeBSD) and `packaging/macos/build-dmg.sh all` on a Mac, or on Linux in the Docker image from `packaging/macos/linux`. The requirements are listed at the top of each script.

## Optional tools

easy-tui works without any of them; only the matching feature is missing.

| Tool | Used for | Debian/Ubuntu | Alpine | Homebrew | Windows | FreeBSD |
|---|---|---|---|---|---|---|
| fzf | `f` search (otherwise built in) | `fzf` | `fzf` | `fzf` | `winget install junegunn.fzf` | `fzf` |
| 7-Zip | `A`, `E`, 7z/rar/iso previews | `7zip` | `7zip` | `sevenzip` | `winget install 7zip.7zip` | `7-zip` |
| poppler | PDF previews | `poppler-utils` | `poppler-utils` | `poppler` | `scoop install poppler` | `poppler-utils` |
| ffmpeg | `i v` converter, media details and thumbnails, HEIC/AVIF | `ffmpeg` | `ffmpeg` | `ffmpeg` | `winget install Gyan.FFmpeg` | `ffmpeg` |
| rclone | `g s` storage | `rclone fuse3` | `rclone fuse3` | `rclone` | `winget install Rclone.Rclone WinFsp.WinFsp` | `rclone` |
| LibreOffice | opening documents, `.doc` previews | `libreoffice` | `libreoffice` | `--cask libreoffice` | `winget install TheDocumentFoundation.LibreOffice` | `libreoffice` |

Icons need a [Nerd Font](https://www.nerdfonts.com) selected in your terminal. Without one, set `icons = "unicode"` or `"ascii"`. On macOS and Windows, plain icons are used automatically when no Nerd Font is installed.

## Keys

`F1` lists every command, including your own changes: type a word, even a similar one (“zip” finds “Compress”), and `Enter` runs it. After `g` or `s`, a hint lists what can follow. Shortcuts also work with the Russian keyboard layout.

| Keys | Action |
|---|---|
| `t` `Tab` `Shift+Tab` `w` | new panel, next, previous, close |
| `S` | sidebar; `m` pins the current folder |
| `Ctrl+c` `Ctrl+x` | copy, cut |
| `Ctrl+v` / `p` | paste, asking about taken names / paste without asking, keeping both (`file_1.txt`) |
| `Shift+↑↓`, `Ctrl+↑↓`, `Space`, `Ctrl+a` | range, move without clearing, one file, everything |
| `d` / `D` | move to trash / delete permanently |
| `g t` | open the trash: restore, delete for good, empty |
| `e` | edit text right in the preview |
| `r` `a` | rename (several files open in your editor), create (`name/` makes a folder) |
| `f` | find a file by name in this folder and below (fzf) |
| `F` | filter the list as you type; an empty filter shows everything |
| `/` `n` `N` | jump to a matching name, next, previous |
| `g r` | search inside files |
| `g s` | network and cloud storage |
| `g f` | frequent folders: type a few letters to go there |
| `g k` | edit keys and your own commands |
| `F2` | safely eject a USB stick or external drive |
| `s s` `s c` `s z` `s n` | sort by modification time, creation time, size, name |
| `g h` `g d` `g c` `g Space` `g g` `G` | home, downloads, configuration, go to a path, top, bottom |
| `Enter` on an archive | open it as a folder, extract it or open it in another app; `→` opens it right away |
| `A` `E` | compress, extract |
| `L` | speed limit for copying and cloud uploads |
| `u` | undo the last move, rename, move to trash or permission change |
| `i h` | previous versions of a file edited here |
| `i n` | folder snapshot: what appeared, changed or vanished |
| `i o` | tidy up: sort the files of this folder into subfolders |
| `i v` | convert video, photos or audio |
| `i w` | which programs are using a file, folder or drive |
| `i t` | test a USB drive: speed and real capacity |
| `i u` `i d` `i c` `i s` `i p` `i f` | disk usage, duplicate files, checksums, sync, permissions, compare |
| `` ` ``, `Ctrl+]` or `F12` | built-in terminal, return from it |
| `J` `K` | scroll the preview, turn PDF pages |
| `+` `-` | wider or narrower preview; you can also drag its border with the mouse |
| `z` | full-screen preview: `↑` `↓` scroll, `←` `→` switch files, `Esc` goes back |

In the side windows the same keys act on the window itself: in Processes `Space` pauses and resumes, `L` limits the speed, `Enter` opens the details with a speed graph or the error, `d` cancels or removes a task and `D` clears finished ones; in Clipboard `d` removes an item; in Pinned `J`/`K` change the order.

### Pause, speed limit and notifications

Press `P` to go to the Processes window. The selected operation has buttons for the keyboard and the mouse: `Space` pauses it, `L` sets a limit, `d` cancels it.

- A paused operation lets the next one in the queue start.
- The limit applies to everything, cloud uploads included, or to one operation if you clear the checkbox. It lasts until you close easy-tui.
- Archiving can be paused but not limited. Uploads to a cloud can be limited but not paused.
- When an operation longer than 10 seconds ends while you are in another window, a system notification appears. Change the time with `notify_after` in `config.toml`; `0` turns notifications off. On Linux this needs `notify-send` or a terminal with notifications. In tmux over SSH they don't appear.

### Previous versions

Each time you edit a file in the preview (`e`) and save it, the previous content is kept. `i h` lists the versions of the file and shows what changed in each one.

- `Enter` brings a version back. The current file becomes a version too, so nothing is lost.
- `c` saves the version next to the file, `Tab` compares it with the file as it is now.
- Only saves made in easy-tui are kept: up to 50 per file (`keep_versions` in `config.toml`, 0 turns it off) and 200 MB in total. A renamed or moved file starts a new list.

### Folder snapshot

`i n` remembers the open folder with everything inside. Press it there again later to see what appeared (`+`), changed (`~`) or vanished (`-`). `Enter` goes to the file, `s` takes a new snapshot.

A snapshot keeps names, sizes and times, not contents, so it cannot bring a file back.

### Tidying up a folder

`i o` shows how the files of the open folder, for example Downloads, would be sorted: photos by month taken (`Photos/2026-12`), then videos, music, documents, archives and programs. Nothing moves until you press `Enter`, and `u` puts everything back.

- `Space` leaves a file or a whole group out, `→` and `←` expand and collapse a group.
- Folders, unfinished downloads, files without a rule and files that appeared today stay where they are. `n` includes today's files.
- `e` opens the rules, `tidy.toml`. You can add your own, for example invoices by year:

```toml
[[rule]]
folder = "Accounting/{year}"
name = ["*invoice*", "*receipt*"]
```

The first matching rule wins, so put yours above the others. If a name is taken, the file gets a number.

### Converter

Select one or several files and press `i v`. The arrow keys change the settings, and the window shows the approximate size of the result before you start. `Enter` starts, progress is in the Processes window, where you can pause or cancel.

- **Video:** shrink to MP4 (H.264), extract sound to MP3 or without quality loss.
- **Photos:** HEIC, AVIF, PNG, WebP and others to JPG or PNG, smaller if you like. The date and place can be removed, for example before publishing.
- **Audio:** to MP3.

The originals stay. Several photos go into a `JPG` or `PNG` folder, everything else is saved next to the original. Video and audio need ffmpeg. HEIC and AVIF are opened by macOS itself, and on other systems by ImageMagick or ffmpeg.

### Resuming interrupted copies

If the drive or network disappears, the disk fills up or you quit, the copy stays in the Processes window. Press `P`, then `Space` to resume it, also after a restart. `d` forgets it.

- Finished files are not copied again, and a file of 8 MB or more continues from the middle. Files that might not have reached the drive are compared first.
- In cloud storage an unfinished file starts over, because half a file cannot be added to there.
- Extracting, copying out of an archive and moving within one drive don't resume.

### Busy files and drives

When a drive cannot be ejected, easy-tui lists the programs that keep it busy. `Enter` closes the selected one, and once nothing is in the way the drive is ejected. If a program doesn't react, a second `Enter` kills it and its unsaved work is lost. `i w` shows the same list for any file or folder. Programs of other users are visible only to an administrator. On Windows a file that could not be deleted opens this list too.

### Testing a USB drive

Select the drive in the sidebar (`S`) and press `i t`.

- **Quick** measures reading and writing in about a minute.
- **Full** fills the free space, reads everything back and shows whether the capacity is real. It can take hours, you can pause it with `Space`, and it is available only for removable drives.

The test writes only to free space and removes its files. But a fake drive that lies about its size can overwrite its own files during the full test, so copy them somewhere else first.

### Search inside files

Open a folder, press `g`, then `r`, and start typing. Results are grouped by file, and the selected place is shown on the right.

- All files in the folder and below are searched, including hidden ones. Binary files and `.git` are skipped.
- Text in PDF, Word (`.docx`), PowerPoint (`.pptx`) and LibreOffice (`.odt`, `.odp`) files is searched too. PDF needs `pdftotext` from poppler. Scans without a text layer cannot be searched; their number is shown above the results.
- `↑` `↓` go from place to place, `Tab` to the next file. `Enter` or a second click opens the place in the preview: the line, the PDF page or the paragraph.
- Lowercase text ignores case; a capital letter makes the search case-sensitive. Regular expressions work: `error|warning`.
- Files listed in `.gitignore` are searched only if nothing was found elsewhere.
- The first 5000 lines are shown.

### When names are taken

Pasting with `Ctrl+v` shows all taken names in one list: what you are pasting, what is already there and which is newer. `Space` or a click changes the decision for a file: replace, skip or keep both. `a` applies it to all, `Enter` starts, `Esc` cancels the paste. Identical files are skipped by default, and an older file never replaces a newer one unless you choose so. Files inside folders with the same name are listed too.

### Trash

Press `g t` or click “Trash” at the bottom of the sidebar. The latest deletions come first, and the preview shows where a file came from and when it was deleted.

- `Enter` puts the file back. If the name is taken there, the restored file gets `_1`.
- `D` deletes the selected items for good, `C` empties the trash. Both ask first.
- `→` opens a deleted folder, so you can copy out a single file.
- You can drop files onto “Trash” with the mouse.
- **macOS:** files deleted in Finder go back to their place too. If the program asks for a folder instead, or cannot delete an item for good, give your terminal Full Disk Access (System Settings → Privacy & Security) and restart it.

### Editing in the preview

Press `e` on a text file. `Ctrl+s` saves, `Esc` leaves and asks if there are unsaved changes. `Ctrl+z` and `Ctrl+y` undo and redo, `Shift` with arrows or the mouse selects, `Ctrl+c`, `Ctrl+x` and `Ctrl+v` copy, cut and paste, using the whole line when nothing is selected. Text from other programs is pasted by your terminal: `Cmd+V` or `Ctrl+Shift+V`.

If another program changes the file meanwhile, easy-tui asks instead of overwriting it. The encoding and line endings stay as they were. The limit is 2 MB; for larger files use your editor with `Enter`.

### Live logs

A `.log` file opens at its end, and new lines appear by themselves. Errors are red, warnings yellow. Scroll up (`K` or the wheel) and the log pauses, with a count of new lines at the bottom; go back to the end and it is live again. Logs in storage and archives do not update by themselves.

### Tools

All of them start with `i`. Lists and checkboxes work with the mouse too.

- **`i u`: disk usage.** Folders and files, largest first. `Enter` goes inside, `d` moves to trash. Other disks mounted inside the folder are not counted.
- **`i d`: duplicate files** in the folder and below, compared by content. `a` marks every copy except the oldest, `d` moves marked files to trash. The last copy cannot be deleted. `.git` folders are skipped.
- **`i c`: SHA-256 checksums** of the selected files. `y` copies them, `s` saves `SHA256SUMS.txt`, and pasting a checksum from a website tells you whether it matches. On a `SHA256SUMS.txt` file the same keys check everything in the list.
- **`i s`: sync.** Copies files that are missing or older in the next panel. You see the list first; `Enter` starts, `Tab` swaps direction. Nothing is deleted, and files that are newer in the destination are left alone unless you mark them. Files of the same size count as identical if the source is not newer.
- **`i p`: permissions and owner** (not on Windows). Toggle boxes with Space or the mouse, or type digits: `7` `5` `5`. “And everything inside” does not make ordinary files executable and keeps folders accessible.
- **`i f`: compare files.** Mark two files with `Space`, or one in each of two panels. A single file from a git repository is compared with the last commit, any other with the file of the same name in another panel. `n` and `N` go to the next and previous change, `a` shows the whole file, `Tab` switches between side by side and one column. The limit is 10 MB per file.

**Undo, `u`,** first shows what will be restored. It remembers the last 50 actions for a month, even after you restart the program: file names are stored in `undo.json`, which only you can read (on Linux in `~/.local/state/easy-tui`, on macOS in `~/Library/Application Support/easy-tui`, on Windows in `%LOCALAPPDATA%\easy-tui`). Permanent deletion (`D`), copying and pastes that replaced existing files cannot be undone.

**Git:** inside a repository the branch is shown next to the path, and files are marked `M` modified, `?` new, `A` added, `U` conflict. Turn it off with `git_status = false`.

### Archives as folders

`Enter` on an archive lets you open it as a folder, extract it or open it in another app; `→` or `l` opens it right away. Inside you can view, filter, sort and copy: `Ctrl+c`, go to an ordinary folder, `Ctrl+v`. Only what you need is extracted. `E` extracts the whole archive, `←` at its top level goes back to the folder.

- Archives inside archives open too, and so do encrypted ones: easy-tui asks for the password and remembers it until you leave the archive.
- You cannot change an archive from inside. A file opened with `Enter` is a copy, and edits do not reach the archive.
- Getting a file out of a compressed `.tar.gz` or `.tar.xz` takes longer, because such archives are read from the start.
- `zip`, `tar` and `tar.gz` need nothing extra; other formats need 7-Zip.

### Your own commands

`g k` opens `keymap.toml` in your editor. In the `[commands]` section, each line is one command:

```toml
[commands]
"x d" = "df -Th"
"x b" = "btop"
"x w" = { run = "wc -l {}", title = "Count lines" }
"x e" = { run = "code {}", title = "Open in VS Code", mode = "detach" }
```

- Commands run in the open folder, and `{}` becomes the selected files. It needs no quotes around it.
- Output appears in the window at the bottom, and `` ` `` closes it. Programs like `btop` expand to the full screen. `mode = "suspend"` gives the command the whole terminal, `mode = "detach"` starts a separate app.
- New keys work as soon as you save the file. If there is a mistake, the old keys stay and easy-tui shows where it is.
- After `x`, a hint lists your commands; `F1` has them too. If a key already has a default action, yours wins.
- Commands run in PowerShell on Windows and in `sh` everywhere else.

### Storage

`g s` lists your connections. A connected storage is an ordinary folder, so previews, copying, search and the terminal all work in it. It appears in the sidebar; `↑3` next to its name means that three files are still uploading. A red name with `!1` means a file still fails after five attempts; select the storage in the sidebar to see which one at the bottom of the screen. S3 keeps files only inside buckets, so easy-tui puts folders at its top level, but not files.

| Key | Action |
|---|---|
| `Enter` | connect and open |
| `n` | new connection |
| `x` | disconnect; if files are still uploading, press `x` again to disconnect anyway |
| `d` | forget the connection; files in the storage stay |

There are forms for S3 and MinIO, SMB, NFS, SFTP, FTP/FTPS, WebDAV (Nextcloud, ownCloud), Google Drive, OneDrive and SharePoint, Dropbox, Yandex Disk, Mail.ru Cloud, Box, pCloud, MEGA, Backblaze B2 and Azure Blob. “Other” starts the rclone setup wizard for the rest. Connections already set up in rclone are listed too.

- **Clouds** open a sign-in page in the browser. Over SSH, run the command from the hint (such as `rclone authorize "dropbox"`) on your own computer and paste the result into “Token”.
- **Google Drive** needs your own Client ID, because Google is retiring the shared rclone key. [How to get one](https://rclone.org/drive/#making-your-own-client-id).
- **SFTP** verifies the server only if it is already in `~/.ssh/known_hosts`, so connect to a new server once with plain `ssh` first.
- **NFS** is mounted by the system. Without root you need the sudo password, and on Linux the `nfs-common` or `nfs-utils` package. The mount stays after you quit. Not supported on Windows.
- **Writes** go through a disk cache (up to 10 GB in `~/.cache/rclone`) and upload in the background. easy-tui warns you if you quit before they finish; they resume the next time you connect the same storage.
- **Deleting** is permanent: there is no trash in a storage. Folder sizes are not calculated, and binary files over 50 MB are not downloaded for previews.
- **Passwords** are kept in `rclone.conf`, readable only by you. They are obscured, not encrypted; S3 keys and cloud tokens are stored as is. An encrypted `rclone.conf` is not supported.
- **Windows** also needs [WinFsp](https://winfsp.dev): `winget install WinFsp.WinFsp`. macOS needs nothing extra.

Tested so far: S3, MinIO, SMB, SFTP, FTP, WebDAV and NFS. Sign-in to the commercial clouds has not been tested with real accounts yet, so reports are welcome.

### Mouse, and drag and drop

A click selects a row, a second click opens it, and the wheel scrolls.

**Inside easy-tui** you can drag files in any terminal with mouse support: onto a folder, another panel, the sidebar or the built-in terminal (which receives the quoted paths). Dragging a selected file takes the whole selection. When you drop, a menu offers to move or copy; with `Ctrl` files are copied right away, and `Esc` cancels. To skip the menu, set `drop_action = "move"` or `"copy"`.

**Between windows** easy-tui uses the [kitty protocol](https://sw.kovidgoyal.net/kitty/dnd-protocol/), so the terminal has to support it; `easy-tui --check` tells you.

- Drag files past the edge of the window to give them to another program. They are always copied.
- Over SSH the contents travel through the terminal itself. easy-tui asks first, because keys do not work until the transfer is done and only closing the tab stops it. Use `scp` for large files.

### Copying from the built-in terminal

Drag over text and release: it is in the system clipboard. A double click copies a word, path or address, a triple click a line. To include text that has scrolled away, turn the wheel while holding the button.

On your own computer this works in any terminal (Linux needs `wl-copy`, `xclip` or `xsel`). Over SSH it uses OSC 52: in iTerm2 turn on Settings → General → Selection → “Applications in terminal may access clipboard”. The macOS Terminal does not support it.

### Good to know

- **easy-tui starts with the panels from last time,** with the same folders and sorting. `easy-tui folder` or `easy-tui .` opens just that folder and leaves the saved panels alone. Turn it off with `restore_panels = false`.
- **Disks and storage in the sidebar** show their file system, used space and total size. The bar is green, yellow from 75% and red from 90%. S3 has no total size, and FTP and some WebDAV servers do not report one. Storage is checked once a minute. In a short window each disk takes one line, without the bar.
- **`F2` ejects the drive** selected in the sidebar, or the one you are browsing. easy-tui asks first and warns you if the same device has other volumes, because they are ejected too. The system disk cannot be ejected. If the drive is in use, Linux and macOS show by which program. On Windows this works for USB drives; on FreeBSD it is not available.
- **Frequent folders, `g f`,** are remembered automatically once you stay in a folder for a couple of seconds. The more often and recently you visit, the higher they are. `Delete` removes one from the list. The lists of folders and panels are stored next to `undo.json`, and only you can read them.
- **Copy text from the preview with the mouse:** hold the button and select, and the text is on the clipboard when you let go. Double-click takes a word, triple-click a line. Line numbers and visual line breaks are left out, tabs are kept. This does not work for images or for PDF pages shown as images. `preview_wrap = false` turns off line wrapping.
- **Files copied in Explorer, Finder or a Linux file manager** can be pasted with `Ctrl+v` or `p`. If you copied something in easy-tui later, that is pasted instead. On Linux this needs `xclip` or `wl-clipboard`. It does not work over SSH.
- **On Windows the terminal handles `Ctrl+v` itself,** so `Ctrl+c` and `Ctrl+x` put the paths of the selected files on the system clipboard, and easy-tui recognizes them when you paste. Any other pasted text never runs commands.
- **`Ctrl+v` merges folders:** files with the same name are replaced, the others stay.
- When moving between disks, the original is removed only after the size of the copy is checked; `verify_content = true` compares the bytes.
- Zip passwords are ASCII only, a limitation of 7-Zip. Use 7z for anything else.

## Stay in the last folder after quitting

**bash and zsh** (`~/.bashrc`, `~/.zshrc`):

```sh
et() {
  local f d; f="$(mktemp)" || return
  easy-tui --cwd-file="$f" "$@"
  d="$(cat "$f"; printf x)"; d="${d%x}"; rm -f "$f"
  [ -n "$d" ] && [ "$d" != "$PWD" ] && cd -- "$d"
}
```

**fish** (`~/.config/fish/functions/et.fish`):

```fish
function et
    set -l f (mktemp)
    easy-tui --cwd-file=$f $argv
    set -l d (cat $f | string collect)
    rm -f $f
    test -n "$d"; and cd -- $d
end
```

**PowerShell** (`$PROFILE`):

```powershell
function et {
    $f = New-TemporaryFile
    easy-tui "--cwd-file=$f" @args
    $d = Get-Content $f -Raw -Encoding utf8
    Remove-Item $f
    if ($d) { Set-Location -LiteralPath $d }
}
```

## Configuration

Files are created on the first start in `~/.config/easy-tui/` (or `$XDG_CONFIG_HOME`), on Windows in `%APPDATA%\easy-tui\`:

- `config.toml`: general settings; `language` is `"auto"` (same as the system), `"en"` or `"ru"`;
- `keymap.toml`: keys and your own commands (`g k`); conflicts are reported at startup;
- `theme.toml`: colors and gradients; other palettes go to `themes/<name>.toml`;
- `open.toml`: what files are opened with;
- `tidy.toml`: rules for tidying up folders (`i o`);
- `pins.toml`: pinned folders.

Commented copies are in [config/](config).

### Graphics

easy-tui asks the terminal what it supports: Kitty, iTerm2 or Sixel graphics, otherwise half blocks. You can choose with `graphics` in `config.toml`. With half blocks, PDF files are shown as text. On Windows, images need Windows Terminal 1.22 or newer (`winget install Microsoft.WindowsTerminal`). In tmux, add `set -g allow-passthrough on`.

## Limitations

- On Windows the built-in terminal does not follow the panel folder and does not accept commands while a shell is open.
- Exchanging files with other windows does not work inside tmux or on Windows; dragging inside easy-tui does.
- kitty 0.51.1 on X11 rejects files from other windows, as it does for its own `kitten dnd`. It works on Wayland.

## License

[MIT](LICENSE). The programs bundled with the Windows and macOS versions have [their own licenses](THIRD-PARTY.md). The code comments are in Russian; issues and pull requests in English or Russian are welcome.
