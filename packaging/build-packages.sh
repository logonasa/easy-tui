#!/bin/bash
# Собирает на Linux x86_64 пакеты в dist/:
#   linux    .deb, .rpm, .apk, .pkg.tar.zst (Arch) для x86_64 и aarch64
#   windows  установщик со всеми утилитами и отдельный easy-tui.exe
#   freebsd  .pkg для FreeBSD 14 и новее (amd64)
#
#   packaging/build-packages.sh                 всё
#   packaging/build-packages.sh linux windows   только указанное
#
# Нужны rustup, curl, python3 и (Debian/Ubuntu): gcc-mingw-w64-x86-64-win32 nsis clang lld
# dmg собирается отдельно, на маке или в образе Docker: packaging/macos/build-dmg.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
WORK=$ROOT/target/packages
CACHE=$WORK/cache
export VERSION
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
NFPM=2.49.2
# rclone — официальная сборка: в conda-forge она без поддержки монтирования
RCLONE=1.76.1
FREEBSD=14.4
TOOLS="fzf 7zz pdftoppm pdftotext pdfinfo ffmpeg ffprobe ffplay"
FONT=JetBrainsMonoNerdFontMono-Regular.ttf
mkdir -p "$CACHE" dist

say() { printf '\n==> %s\n' "$*"; }
die() { printf 'Ошибка: %s\n' "$*" >&2; exit 1; }
need() { local c; for c in "$@"; do command -v "$c" >/dev/null || die "не найдена программа $c"; done; }

# fetch <адрес> <sha256> <файл>
fetch() {
  if [ ! -f "$3" ]; then
    curl -fsSL --retry 3 -o "$3.part" "$1" || die "не скачался $1"
    mv "$3.part" "$3"
  fi
  [ "$(sha256sum "$3" | cut -d' ' -f1)" = "$2" ] || { rm -f "$3"; die "контрольная сумма не совпала: $1"; }
}

compile() {
  rustup target add "$1" 2>/dev/null
  cargo build --release --locked -p easy-tui --target "$1"
}

linux() {
  fetch "https://github.com/goreleaser/nfpm/releases/download/v$NFPM/nfpm_${NFPM}_Linux_x86_64.tar.gz" \
    494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15 "$CACHE/nfpm.tgz"
  tar -xzf "$CACHE/nfpm.tgz" -C "$CACHE" nfpm
  local pair triple format
  for pair in amd64:x86_64 arm64:aarch64; do
    export ARCH=${pair%:*} STAGE=$WORK/linux-${pair%:*}
    triple=${pair#*:}-unknown-linux-musl
    say "Linux ${pair#*:}"
    # rust-lld идёт вместе с Rust, отдельный кросс-компилятор не нужен
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld compile "$triple"
    mkdir -p "$STAGE"
    cp "target/$triple/release/easy-tui" "$STAGE/easy-tui"
    for format in deb:deb rpm:rpm apk:apk archlinux:pkg.tar.zst; do
      "$CACHE/nfpm" package -f packaging/linux/nfpm.yaml -p "${format%%:*}" \
        -t "dist/easy-tui-$VERSION-linux-${pair#*:}.${format#*:}"
    done
  done
}

freebsd() {
  need clang ld.lld python3
  say "FreeBSD"
  local sys=$WORK/freebsd-$FREEBSD
  fetch "https://download.freebsd.org/releases/amd64/$FREEBSD-RELEASE/base.txz" \
    769f60a6eea2938ad6b7943cfbcc17dfaf7d1f7ba59a32b869a00349302df853 "$CACHE/freebsd-$FREEBSD.txz"
  if [ ! -d "$sys" ]; then
    rm -rf "$sys.part" && mkdir -p "$sys.part"
    tar --warning=no-unknown-keyword -xJf "$CACHE/freebsd-$FREEBSD.txz" -C "$sys.part" ./lib ./usr/lib
    # у libutil в FreeBSD 14 и 15 разные версии: без .so компоновщик встроит её в программу
    rm "$sys.part/usr/lib/libutil.so"
    mv "$sys.part" "$sys"
  fi
  printf '#!/bin/sh\nexec clang --target=x86_64-unknown-freebsd%s --sysroot="%s" -fuse-ld=lld "$@"\n' "$FREEBSD" "$sys" >"$WORK/freebsd-cc"
  chmod +x "$WORK/freebsd-cc"
  CARGO_TARGET_X86_64_UNKNOWN_FREEBSD_LINKER=$WORK/freebsd-cc compile x86_64-unknown-freebsd
  python3 packaging/freebsd/make-pkg.py "$VERSION" target/x86_64-unknown-freebsd/release/easy-tui "$ROOT" \
    "dist/easy-tui-$VERSION-freebsd-amd64.pkg"
}

# Копирует только те библиотеки, от которых утилиты действительно зависят.
dlls() {
  local env=$1 dst=$2 again=1 seen=" " f name src
  while [ "$again" = 1 ]; do
    again=0
    for f in "$dst"/*; do
      case $seen in *" ${f##*/} "*) continue ;; esac
      seen="$seen${f##*/} "
      for name in $(x86_64-w64-mingw32-objdump -p "$f" | sed -n 's/^\s*DLL Name: //p'); do
        # часть Windows 10 и новее
        case $name in api-ms-win-*) continue ;; esac
        [ -n "$(find "$dst" -maxdepth 1 -iname "$name")" ] && continue
        src=$(find "$env/Library/bin" "$env" -maxdepth 1 -iname "$name" | head -1)
        # чего нет в наборе, то входит в Windows; список остаётся для проверки глазами
        if [ -z "$src" ]; then
          printf '%s\n' "$name" | tr 'A-Z' 'a-z' >>"$WORK/system-dlls"
          continue
        fi
        cp -L "$src" "$dst/"
        again=1
      done
    done
  done
}

windows() {
  need makensis x86_64-w64-mingw32-gcc x86_64-w64-mingw32-objdump
  say "Windows"
  compile x86_64-pc-windows-gnu
  local exe=target/x86_64-pc-windows-gnu/release/easy-tui.exe
  cp "$exe" "dist/easy-tui-$VERSION-windows-x86_64.exe"

  say "Windows: установщик"
  local env=$WORK/win-env stage=$WORK/win-stage t src d
  fetch https://github.com/mamba-org/micromamba-releases/releases/download/2.10.0-1/micromamba-linux-64 \
    73ffc9f5294c552c6abf3c647a014e3076a19e6dccd01286302e923a1cba9d1d "$CACHE/micromamba"
  chmod +x "$CACHE/micromamba"
  rm -rf "$env" "$stage" "$WORK/system-dlls"
  mkdir -p "$stage/tools/bin" "$stage/tools/etc" "$stage/tools/share" "$stage/tools/licenses" "$stage/font"
  MAMBA_ROOT_PREFIX=$WORK/mamba "$CACHE/micromamba" create -y --no-rc -p "$env" --relocate-prefix 'C:\easy-tui\tools' \
    --platform win-64 -f packaging/windows/tools-x86_64.lock >"$WORK/win-tools.log" 2>&1 ||
    { tail -20 "$WORK/win-tools.log" >&2; die "утилиты не скачались"; }
  for t in $TOOLS; do
    src=$(find "$env/Library/bin" "$env/bin" -maxdepth 1 -name "$t.exe" | head -1)
    [ -n "$src" ] || die "нет $t.exe"
    cp -L "$src" "$stage/tools/bin/"
  done
  # SDL2 из этого набора подгружает SDL3 на ходу, в списке зависимостей её нет
  cp -L "$env/Library/bin/SDL3.dll" "$stage/tools/bin/"
  dlls "$env" "$stage/tools/bin"
  fetch "https://downloads.rclone.org/v$RCLONE/rclone-v$RCLONE-windows-amd64.zip" \
    dd427474e0cdb8bf1461c742340c893f153ec7bede92e5c1c80659248ec1dfa8 "$CACHE/rclone-$RCLONE-win.zip"
  python3 -I -c 'import sys, zipfile
z = zipfile.ZipFile(sys.argv[1])
open(sys.argv[2], "wb").write(z.read(next(n for n in z.namelist() if n.endswith("/rclone.exe"))))' \
    "$CACHE/rclone-$RCLONE-win.zip" "$stage/tools/bin/rclone.exe"
  cp -RL "$env/Library/etc/fonts" "$stage/tools/etc/fonts"
  cp -RL "$env/share/poppler" "$stage/tools/share/poppler"
  for d in "$WORK"/mamba/pkgs/https/conda.anaconda.org/conda-forge/*/*/info/licenses "$WORK"/mamba/pkgs/*/info/licenses; do
    [ -d "$d" ] || continue
    cp -R "$d" "$stage/tools/licenses/$(basename "$(dirname "$(dirname "$d")")")"
  done
  cp packaging/windows/tools-x86_64.lock "$stage/tools/licenses/sources.txt"
  fetch "https://raw.githubusercontent.com/rclone/rclone/v$RCLONE/COPYING" 8cd2e9e750b90a04b7d82dbbca3930c696ae0309d7c10464f90a44f45754cd04 "$CACHE/rclone-COPYING"
  mkdir -p "$stage/tools/licenses/rclone-$RCLONE"
  cp "$CACHE/rclone-COPYING" "$stage/tools/licenses/rclone-$RCLONE/COPYING"
  fetch "https://github.com/ryanoasis/nerd-fonts/raw/v3.4.0/patched-fonts/JetBrainsMono/Ligatures/Regular/$FONT" \
    f01031f40e48dc29e1112e6b0b0450a2c6cd097f3f35cfff05c55cb311f8034c "$CACHE/$FONT"
  fetch https://raw.githubusercontent.com/JetBrains/JetBrainsMono/v2.304/OFL.txt \
    30f0c136e3c88e422d0791acd97238870f9054a9729bc34cf2ff0d4ed8cac4ad "$CACHE/OFL.txt"
  cp "$CACHE/$FONT" "$CACHE/OFL.txt" "$stage/font/"
  cp "$exe" README.md LICENSE THIRD-PARTY.md "$stage/"
  makensis -V2 -INPUTCHARSET UTF8 "-DVERSION=$VERSION" "-DSTAGE=$stage" "-DICON=$ROOT/packaging/windows/easy-tui.ico" \
    "-DOUT=$ROOT/dist/easy-tui-$VERSION-windows-x86_64-setup.exe" packaging/windows/installer.nsi
}

need cargo rustup curl
[ $# -gt 0 ] || set -- linux windows freebsd
for x in "$@"; do
  case $x in
    linux | windows | freebsd) "$x" ;;
    *) die "непонятный параметр $x: можно linux, windows, freebsd" ;;
  esac
done
say "Готово"
ls -lh dist
