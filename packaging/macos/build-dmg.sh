#!/bin/bash
# Собирает dist/easy-tui-<версия>-<процессор>.dmg со всеми утилитами внутри.
# Работает на маке и на Linux; для Linux всё нужное есть в образе из packaging/macos/linux.
#
#   packaging/macos/build-dmg.sh           для процессора этого мака (на Linux — оба)
#   packaging/macos/build-dmg.sh all       два файла: Apple Silicon и Intel
#   packaging/macos/build-dmg.sh arm64 | x86_64
#
# С платным аккаунтом разработчика Apple можно подписать и заверить (тогда команда xattr друзьям не нужна):
#   SIGN_ID="Developer ID Application: …" NOTARY_PROFILE=<профиль notarytool> packaging/macos/build-dmg.sh
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
SIGN_ID=${SIGN_ID:--}
NOTARY_PROFILE=${NOTARY_PROFILE:-}
APP_PATH=/Applications/easy-tui.app
TOOLS="fzf 7zz pdftoppm pdftotext pdfinfo ffmpeg ffprobe ffplay"
MAMBA=https://github.com/mamba-org/micromamba-releases/releases/download/2.10.0-1
# rclone — официальная сборка: в conda-forge она без поддержки монтирования
RCLONE=1.76.1
FONT=JetBrainsMonoNerdFontMono-Regular.ttf
FONT_URL=https://github.com/ryanoasis/nerd-fonts/raw/v3.4.0/patched-fonts/JetBrainsMono/Ligatures/Regular/$FONT
FONT_LICENSE_URL=https://raw.githubusercontent.com/JetBrains/JetBrainsMono/v2.304/OFL.txt

[ "$(uname -s)" = Darwin ] && MAC=1 || MAC=

say() { printf '\n==> %s\n' "$*"; }
die() { printf 'Ошибка: %s\n' "$*" >&2; exit 1; }

sha() { if [ $MAC ]; then shasum -a 256 "$1"; else sha256sum "$1"; fi | cut -d' ' -f1; }

# fetch <адрес> <sha256> <файл>
fetch() {
  if [ ! -f "$3" ]; then
    curl -fL --retry 3 --progress-bar -o "$3.part" "$1" || die "не скачался $1"
    mv "$3.part" "$3"
  fi
  [ "$(sha "$3")" = "$2" ] || { rm -f "$3"; die "контрольная сумма не совпала: $1"; }
}

[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
command -v unzip >/dev/null || die "не найдена программа unzip"
if [ $MAC ]; then
  xcode-select -p >/dev/null 2>&1 || die "нужны инструменты Apple: xcode-select --install"
  NEED="cargo rustup codesign hdiutil otool"
else
  [ "$SIGN_ID$NOTARY_PROFILE" = - ] || die "подпись разработчика пока делается только на маке"
  [ "$(uname -m)" = x86_64 ] || die "на Linux сборка рассчитана на процессор x86_64"
  NEED="cargo rustup clang ld64.lld llvm-objdump rcodesign mkfs.hfsplus fsck.hfsplus hfsplus dmg python3"
fi
for c in $NEED; do
  command -v "$c" >/dev/null || die "не найдена программа $c"
done

HOST=$(uname -m)
# оболочка под Rosetta представляется как x86_64
[ $MAC ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] && HOST=arm64
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
[ -n "$VERSION" ] || die "не нашёл версию в Cargo.toml"
CACHE=$ROOT/target/dmg/cache
mkdir -p "$CACHE" "$ROOT/dist"

sign() {
  local f
  if [ ! $MAC ]; then
    for f in "$@"; do rcodesign sign "$f" >"$CACHE/sign.log" 2>&1 || { cat "$CACHE/sign.log" >&2; die "не подписался $f"; }; done
  elif [ "$SIGN_ID" = - ]; then
    codesign --force --sign - "$@"
  else
    codesign --force --options runtime --timestamp --sign "$SIGN_ID" "$@"
  fi
}

build() {
  local arch=$1 triple cpu cpu_ru mm mm_sum rc rc_sum
  case $arch in
    arm64)
      triple=aarch64-apple-darwin; cpu="Apple silicon (M1 or newer)"; cpu_ru="процессор Apple (M1 и новее)"
      rc=arm64; rc_sum=f8a11796fca19cf93e8f2ea9975c63ce976b48975af3f3ccf734441479eac292 ;;
    x86_64)
      triple=x86_64-apple-darwin; cpu="Intel processor"; cpu_ru="процессор Intel"
      rc=amd64; rc_sum=e87e6578a46f1f4fc6c47f06cc998b738c6ef4499ead8409f1a85fef63386213 ;;
  esac
  case $MAC$HOST in
    x86_64) mm=micromamba-linux-64; mm_sum=73ffc9f5294c552c6abf3c647a014e3076a19e6dccd01286302e923a1cba9d1d ;;
    1arm64) mm=micromamba-osx-arm64; mm_sum=488515013ecdeb3756bb81439a58d612866abecd0b3f3bbbc69de5e31a04efff ;;
    *) mm=micromamba-osx-64; mm_sum=0d6a447ffb45a422089b10da0ee284a975e3c511e8445d561ce527626c542324 ;;
  esac
  local work=$ROOT/target/dmg/$arch
  local stage=$work/stage
  local app=$stage/easy-tui.app
  local res=$app/Contents/Resources
  local out=$ROOT/dist/easy-tui-$VERSION-$arch.dmg

  say "[$arch] Собираю easy-tui"
  rustup target add "$triple"
  # remap: чтобы имя пользователя этого мака не осталось внутри программы
  # на Linux вместо библиотек Apple — списки функций, которыми пользуется программа
  [ $MAC ] || export SDKROOT=$HERE/linux/sdk CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER=$HERE/linux/mac-clang.sh \
    CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER=$HERE/linux/mac-clang.sh
  (cd "$ROOT" && MACOSX_DEPLOYMENT_TARGET=13.0 RUSTFLAGS="--remap-path-prefix=$HOME=~" \
    cargo build --release --locked -p easy-tui --target "$triple")

  say "[$arch] Скачиваю утилиты"
  fetch "$MAMBA/$mm" "$mm_sum" "$CACHE/$mm"
  chmod +x "$CACHE/$mm"
  # пути внутри утилит сразу указывают на место установки у друзей
  rm -rf "$work/env" "$stage"
  mkdir -p "$work"
  MAMBA_ROOT_PREFIX=$work/mamba "$CACHE/$mm" create -y --no-rc -p "$work/env" \
    --relocate-prefix "$APP_PATH/Contents/Resources/tools" --platform "$(plat "$arch")" \
    -f "$HERE/tools-$arch.lock" >"$work/tools.log" 2>&1 || { tail -20 "$work/tools.log" >&2; die "утилиты не скачались"; }

  say "[$arch] Складываю приложение"
  mkdir -p "$app/Contents/MacOS" "$res/tools/bin" "$res/tools/lib" "$res/tools/etc" "$res/tools/share" "$res/licenses"
  cp "$ROOT/target/$triple/release/easy-tui" "$app/Contents/MacOS/easy-tui"
  sed "s/@VERSION@/$VERSION/g" "$HERE/Info.plist" >"$app/Contents/Info.plist"
  cp "$HERE/easy-tui.icns" "$HERE/easy-tui.command" "$res/"
  chmod +x "$res/easy-tui.command"
  local t
  for t in $TOOLS; do cp -L "$work/env/bin/$t" "$res/tools/bin/$t"; done
  # SDL2 из этого набора подгружает SDL3 на ходу, в списке зависимостей её нет
  cp -L "$work/env/lib/libSDL3.dylib" "$res/tools/lib/libSDL3.dylib"
  libs "$work/env" "$res/tools"
  fetch "https://downloads.rclone.org/v$RCLONE/rclone-v$RCLONE-osx-$rc.zip" "$rc_sum" "$CACHE/rclone-$rc.zip"
  unzip -p "$CACHE/rclone-$rc.zip" '*/rclone' >"$res/tools/bin/rclone"
  chmod +x "$res/tools/bin/rclone"
  fetch "https://raw.githubusercontent.com/rclone/rclone/v$RCLONE/COPYING" 8cd2e9e750b90a04b7d82dbbca3930c696ae0309d7c10464f90a44f45754cd04 "$CACHE/rclone-COPYING"
  mkdir -p "$res/licenses/rclone-$RCLONE"
  cp "$CACHE/rclone-COPYING" "$res/licenses/rclone-$RCLONE/COPYING"
  cp -RL "$work/env/etc/fonts" "$res/tools/etc/fonts"
  cp -RL "$work/env/share/poppler" "$res/tools/share/poppler"
  local d
  for d in "$work"/mamba/pkgs/*/info/licenses "$work"/mamba/pkgs/https/conda.anaconda.org/conda-forge/*/*/info/licenses; do
    [ -d "$d" ] || continue
    t=$(basename "$(dirname "$(dirname "$d")")")
    cp -R "$d" "$res/licenses/$t"
  done
  cp "$HERE/tools-$arch.lock" "$res/licenses/sources.txt"
  cp "$ROOT/LICENSE" "$ROOT/THIRD-PARTY.md" "$res/licenses/"
  chmod -R u+w "$app"

  say "[$arch] Подписываю"
  [ ! $MAC ] || xattr -cr "$app"
  sign "$res"/tools/lib/*.dylib "$res"/tools/bin/*
  sign "$app"
  [ ! $MAC ] || codesign --verify --deep --strict "$app"

  if [ ! $MAC ]; then
    say "[$arch] Проверяю файлы программы (запустить их можно только на маке)"
    python3 "$HERE/linux/check.py" "$app" "$arch" 13.0
  elif [ "$arch" = "$HOST" ] || arch "-$arch" /usr/bin/true 2>/dev/null; then
    say "[$arch] Проверяю, что всё запускается"
    selftest "$app"
  else
    say "[$arch] Проверка запуском пропущена: этот мак не выполняет программы $arch"
  fi

  if [ -n "$NOTARY_PROFILE" ]; then
    say "[$arch] Заверяю приложение в Apple"
    ditto -c -k --keepParent "$app" "$work/app.zip"
    xcrun notarytool submit "$work/app.zip" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$app"
  fi

  say "[$arch] Делаю dmg"
  local font="$stage/Icon font"
  mkdir -p "$font"
  fetch "$FONT_URL" f01031f40e48dc29e1112e6b0b0450a2c6cd097f3f35cfff05c55cb311f8034c "$CACHE/$FONT"
  fetch "$FONT_LICENSE_URL" 30f0c136e3c88e422d0791acd97238870f9054a9729bc34cf2ff0d4ed8cac4ad "$CACHE/OFL.txt"
  cp "$CACHE/$FONT" "$CACHE/OFL.txt" "$font/"
  sed "s/@CPU@/$cpu/" "$HERE/readme.txt" >"$stage/READ ME FIRST.txt"
  sed "s/@CPU@/$cpu_ru/" "$HERE/readme.ru.txt" >"$stage/Сначала прочитай.txt"
  ln -s /Applications "$stage/Applications"
  if [ $MAC ]; then
    hdiutil create -quiet -ov -fs HFS+ -format UDZO -imagekey zlib-level=9 -volname "easy-tui $VERSION" -srcfolder "$stage" "$out"
    hdiutil verify -quiet "$out"
  else
    image "$stage" "$work/image.hfs" "$out"
  fi
  # иначе macOS найдёт здесь вторую копию приложения и может открыть её вместо установленной
  rm -rf "$stage"
  if [ "$SIGN_ID" != - ]; then
    codesign --force --timestamp --sign "$SIGN_ID" "$out"
  fi
  if [ -n "$NOTARY_PROFILE" ]; then
    xcrun notarytool submit "$out" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$out"
  fi
  READY="$READY
  $out ($(du -h "$out" | cut -f1 | tr -d ' '))"
}

# Диск HFS+ и его сжатие без hdiutil
image() {
  local stage=$1 hfs=$2 out=$3
  # HFS+ хранит «й» и «ё» двумя знаками
  python3 - "$stage" <<'PY'
import os, sys, unicodedata
for d, dirs, files in os.walk(sys.argv[1], topdown=False):
    for n in dirs + files:
        m = unicodedata.normalize("NFD", n)
        if m != n:
            os.rename(os.path.join(d, n), os.path.join(d, m))
PY
  rm -f "$hfs" "$out"
  truncate -s "$(($(du -sm --apparent-size "$stage" | cut -f1) * 21 / 20 + 16))M" "$hfs"
  mkfs.hfsplus -v "easy-tui $VERSION" "$hfs" >/dev/null
  hfsplus --symlinks clone_link "$hfs" addall "$stage" / >/dev/null
  fsck.hfsplus -fn "$hfs" || die "файловая система dmg с ошибками"
  dmg --compression zlib --level 9 build "$hfs" "$out" >/dev/null
  rm -f "$hfs"
}

plat() { case $1 in arm64) echo osx-arm64 ;; *) echo osx-64 ;; esac; }

# Копирует только те библиотеки, от которых утилиты действительно зависят.
libs() {
  local env=$1 dst=$2 again=1 f name
  while [ "$again" = 1 ]; do
    again=0
    for f in "$dst"/bin/* "$dst"/lib/*; do
      [ -f "$f" ] || continue
      case " $SEEN " in *" ${f##*/} "*) continue ;; esac
      SEEN="$SEEN ${f##*/}"
      for name in $(if [ $MAC ]; then otool -L "$f"; else llvm-objdump --macho --dylibs-used "$f"; fi | awk 'NR > 1 { print $1 }'); do
        case $name in
          /usr/lib/* | /System/*) continue ;;
          @rpath/*) name=${name##*/} ;;
          *) die "$(basename "$f") ссылается на $name" ;;
        esac
        [ -e "$dst/lib/$name" ] && continue
        [ -e "$env/lib/$name" ] || die "нет библиотеки $name для $(basename "$f")"
        cp -L "$env/lib/$name" "$dst/lib/$name"
        again=1
      done
    done
  done
}

selftest() {
  local bin=$1/Contents/Resources/tools/bin log
  log=$(mktemp)
  run() { "$@" </dev/null >"$log" 2>&1 || { cat "$log" >&2; rm -f "$log"; die "не запустилась ${1##*/}"; }; }
  run "$bin/fzf" --version
  run "$bin/7zz" i
  run "$bin/pdftoppm" -v
  run "$bin/pdftotext" -v
  run "$bin/pdfinfo" -v
  run "$bin/rclone" version
  run "$bin/ffprobe" -version
  run "$bin/ffplay" -version
  run "$bin/ffmpeg" -v error -f lavfi -i testsrc=d=0.1 -frames:v 1 -f image2pipe -c:v png -
  # чистый PATH: easy-tui должен найти именно встроенные утилиты
  run env PATH=/usr/bin:/bin "$1/Contents/MacOS/easy-tui" --check
  [ "$(grep -c 'Resources/tools/bin/' "$log")" -ge 7 ] || { cat "$log" >&2; rm -f "$log"; die "easy-tui не видит встроенные утилиты"; }
  rm -f "$log"
}

case ${1:-host} in
  host) if [ $MAC ]; then ARCHS=$HOST; else ARCHS="arm64 x86_64"; fi ;;
  all) ARCHS="arm64 x86_64" ;;
  arm64 | x86_64) ARCHS=$1 ;;
  *) die "непонятный параметр $1: можно arm64, x86_64 или all" ;;
esac

READY=
for a in $ARCHS; do
  SEEN=
  build "$a"
done
printf '\nГотово:%s\n' "$READY"
