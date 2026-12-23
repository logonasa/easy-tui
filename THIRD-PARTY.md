# Third-party software

easy-tui itself is under the [MIT license](LICENSE). The Windows installer and the macOS dmg also contain separate programs, which easy-tui starts as ordinary commands. They are unmodified and keep their own licenses.

| Program | License | Source code |
|---|---|---|
| ffmpeg, ffprobe (with x264 and x265) | GPL-2.0-or-later | [ffmpeg.org](https://ffmpeg.org/download.html), [x264](https://code.videolan.org/videolan/x264), [x265](https://bitbucket.org/multicoreware/x265_git) |
| poppler (pdftoppm, pdftotext, pdfinfo) | GPL-2.0-or-later | [poppler.freedesktop.org](https://poppler.freedesktop.org) |
| 7-Zip | LGPL-2.1-or-later with the unRAR restriction | [7-zip.org](https://www.7-zip.org/download.html) |
| fzf | MIT | [junegunn/fzf](https://github.com/junegunn/fzf) |
| rclone | MIT | [rclone/rclone](https://github.com/rclone/rclone) |
| JetBrains Mono Nerd Font | OFL-1.1 | [ryanoasis/nerd-fonts](https://github.com/ryanoasis/nerd-fonts) |

The programs and the libraries they need, except rclone and the font, are builds from [conda-forge](https://conda-forge.org). Exact versions are in the lock files: [Windows](packaging/windows/tools-x86_64.lock), [macOS arm64](packaging/macos/tools-arm64.lock), [macOS x86_64](packaging/macos/tools-x86_64.lock). Each conda-forge package holds the recipe with the address and checksum of its source code.

The source code of the GPL, LGPL and MPL programs and libraries, with the build recipes and patches, is attached to every release as `easy-tui-…-third-party-sources.tar`. It is made by [fetch-sources.py](packaging/fetch-sources.py).

The full license texts are installed together with the programs: `tools\licenses` on Windows, `easy-tui.app/Contents/Resources/licenses` on macOS.

The Linux and FreeBSD packages contain only easy-tui.

easy-tui is built with Rust libraries, listed with exact versions in [Cargo.lock](Cargo.lock); their source code is on [crates.io](https://crates.io). Two of them, nucleo-matcher and option-ext, are under MPL-2.0, the others under permissive licenses.
