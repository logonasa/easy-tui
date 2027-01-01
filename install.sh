#!/bin/sh
# Installs or updates easy-tui on Linux, macOS and FreeBSD. For Windows there is install.ps1.
# Ставит или обновляет easy-tui на Linux, macOS и FreeBSD. Для Windows есть install.ps1.
#
#   sh install.sh                     this computer          | этот компьютер
#   sh install.sh --hosts hosts.txt   many computers by SSH  | много компьютеров по SSH
#
#   --no-tools      without fzf, ffmpeg, rclone and others | без fzf, ffmpeg, rclone и других утилит
#   --version X     this version instead of the latest     | эта версия вместо последней
#   --jobs N        how many hosts at once, 5 by default    | сколько хостов сразу, обычно 5
#
# hosts.txt: one "user@host" or name from ~/.ssh/config per line, # starts a comment.
# Keys must already work; a user other than root needs sudo or doas without a password.
# Ключи должны уже работать; пользователю не root нужен sudo или doas без пароля.
set -eu
REPO=https://github.com/logonasa/easy-tui
RAW=https://raw.githubusercontent.com/logonasa/easy-tui/main
TOOLS=1 VERSION='' HOSTS='' JOBS=5 TMP='' SU='' MNT=''

case "${EASY_TUI_LANG:-${LC_ALL:-${LANG:-}}}" in ru*) RU=1 ;; *) RU=0 ;; esac
t() { if [ $RU = 1 ]; then printf '%s\n' "$1"; else printf '%s\n' "$2"; fi; }
say() { printf '==> '; t "$1" "$2"; }
die() { printf 'easy-tui: ' >&2; t "$1" "$2" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }
cleanup() {
  [ -z "$MNT" ] || hdiutil detach -quiet "$MNT" || true
  [ -z "$TMP" ] || rm -rf "$TMP"
}

get() { # адрес файл
  if has curl; then curl -fsSL --retry 3 --connect-timeout 20 -o "$2" "$1"
  elif has wget; then wget -q -T 60 -O "$2" "$1"
  elif has fetch; then fetch -q -T 60 -o "$2" "$1"
  else die "нужен curl или wget" "curl or wget is needed"; fi
}
sha() {
  if has sha256sum; then sha256sum "$1" | cut -d' ' -f1
  elif has shasum; then shasum -a 256 "$1" | cut -d' ' -f1
  else sha256 -q "$1"; fi
}
# Утилиты по одной: если какой-то нет в репозитории, остальные всё равно встанут.
tools() { # команда… -- пакеты
  [ $TOOLS = 1 ] || return 0
  cmd='' miss=''
  while [ "$1" != -- ]; do cmd="$cmd $1"; shift; done
  shift
  say "Ставлю утилиты: $*" "Installing tools: $*"
  # shellcheck disable=SC2086
  $SU $cmd "$@" </dev/null && return 0
  for p in "$@"; do
    # shellcheck disable=SC2086
    $SU $cmd "$p" </dev/null >/dev/null 2>&1 || miss="$miss $p"
  done
  [ -z "$miss" ] || say "Не нашлись:$miss. Программа работает и без них." "Not available:$miss. easy-tui works without them."
}

# ---- этот компьютер ----
local_install() {
  os=$(uname -s) arch=$(uname -m)
  case $arch in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "для процессора $arch сборки нет" "there is no build for $arch" ;;
  esac
  if [ "$(id -u)" != 0 ]; then
    if has sudo; then SU=sudo; elif has doas; then SU=doas; fi
  fi
  case $os in
    Darwin) if [ $arch = aarch64 ]; then end=arm64.dmg; else end=x86_64.dmg; fi ;;
    FreeBSD)
      [ $arch = x86_64 ] || die "для FreeBSD есть только сборка amd64" "only amd64 is built for FreeBSD"
      end=freebsd-amd64.pkg ;;
    Linux)
      if has apk; then end=apk; elif has pacman; then end=pkg.tar.zst; elif has apt-get; then end=deb
      elif has dnf || has yum || has zypper; then end=rpm; else end=apk; fi
      end=linux-$arch.$end ;;
    *) die "система $os не поддерживается" "$os is not supported" ;;
  esac
  [ "$os" = Darwin ] || [ "$(id -u)" = 0 ] || [ -n "$SU" ] || die "нужен root, sudo или doas" "root, sudo or doas is needed"
  if ! has curl && ! has wget && ! has fetch && has apt-get; then
    say "Ставлю curl" "Installing curl"
    $SU apt-get update -qq </dev/null
    $SU env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl ca-certificates </dev/null >/dev/null
  fi

  TMP=$(mktemp -d "${TMPDIR:-/tmp}/easy-tui.XXXXXX")
  chmod 755 "$TMP" # apt читает пакет от своего пользователя
  if [ -n "$VERSION" ]; then url=$REPO/releases/download/v$VERSION; else url=$REPO/releases/latest/download; fi
  get "$url/SHA256SUMS.txt" "$TMP/sums" || die "не скачивается $url" "cannot download $url"
  # вторая колонка это имя файла: easy-tui-0.11.0-linux-x86_64.deb
  name=$(awk -v e="-$end" '{ n = length($2) - length(e) } n > 0 && substr($2, n + 1) == e { print $2; exit }' "$TMP/sums")
  [ -n "$name" ] || die "в релизе нет файла для этой системы ($end)" "the release has no file for this system ($end)"
  new=${name#easy-tui-}; new=${new%"-$end"}
  exe=easy-tui
  [ "$os" != Darwin ] || exe=/Applications/easy-tui.app/Contents/MacOS/easy-tui
  if [ "$($exe --version 2>/dev/null </dev/null || true)" = "easy-tui $new" ]; then
    say "easy-tui $new уже стоит" "easy-tui $new is already installed"; return 0
  fi
  say "Скачиваю $name" "Downloading $name"
  get "$url/$name" "$TMP/$name" || die "не скачивается $name" "cannot download $name"
  [ "$(sha "$TMP/$name")" = "$(awk -v n="$name" '$2 == n { print $1 }' "$TMP/sums")" ] ||
    die "контрольная сумма не сошлась, ничего не установлено" "checksum mismatch, nothing was installed"
  f=$TMP/$name
  say "Устанавливаю easy-tui $new" "Installing easy-tui $new"
  case $end in
    *.dmg) mac "$f" ;;
    *.pkg)
      $SU env ASSUME_ALWAYS_YES=yes pkg add -f "$f" </dev/null
      tools env ASSUME_ALWAYS_YES=yes pkg install -y -- fzf 7-zip poppler-utils ffmpeg rclone ;;
    *.apk)
      if has apk; then
        $SU apk add --quiet --allow-untrusted "$f" </dev/null
        tools apk add --quiet -- fzf 7zip poppler-utils ffmpeg ffplay rclone fuse3
      else # незнакомый дистрибутив: программа ни от чего не зависит, хватит одного файла
        tar -xzf "$f" -C "$TMP" usr/bin/easy-tui 2>/dev/null || [ -f "$TMP/usr/bin/easy-tui" ]
        $SU mkdir -p /usr/local/bin
        $SU install -m 755 "$TMP/usr/bin/easy-tui" /usr/local/bin/easy-tui
        exe=/usr/local/bin/easy-tui
      fi ;;
    *.pkg.tar.zst)
      $SU pacman -U --noconfirm "$f" </dev/null
      tools pacman -S --needed --noconfirm -- fzf 7zip poppler ffmpeg rclone fuse3 ;;
    *.deb)
      $SU apt-get update -qq </dev/null || true
      rec=; [ $TOOLS = 1 ] || rec=--no-install-recommends
      # shellcheck disable=SC2086
      $SU env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $rec "$f" </dev/null ;;
    *.rpm)
      if has zypper; then
        rec=; [ $TOOLS = 1 ] || rec=--no-recommends
        # shellcheck disable=SC2086
        $SU zypper --non-interactive install --allow-unsigned-rpm $rec "$f" </dev/null || {
          # это не ошибки: нужна перезагрузка, обновлён сам zypper, недоступно одно из зеркал
          case $? in 102 | 103 | 106) ;; *) exit 1 ;; esac
        }
      else
        dnf=dnf; has dnf || dnf=yum
        rec=; [ $TOOLS = 1 ] || rec=--setopt=install_weak_deps=False
        # shellcheck disable=SC2086
        $SU $dnf install -y $rec "$f" </dev/null
      fi ;;
  esac
  v=$($exe --version </dev/null) || die "программа не запускается" "easy-tui does not start"
  [ "$v" = "easy-tui $new" ] || say "Внимание: запускается $v ($(command -v easy-tui))" "Note: $v is started instead ($(command -v easy-tui))"
  say "Готово: easy-tui $new" "Done: easy-tui $new"
}

mac() {
  app=/Applications/easy-tui.app
  [ ! -w /Applications ] || SU=''
  hdiutil attach -quiet -nobrowse -readonly -mountpoint "$TMP/dmg" "$1" </dev/null
  MNT=$TMP/dmg
  $SU rm -rf "$app.new"
  $SU ditto "$MNT/easy-tui.app" "$app.new"
  $SU xattr -dr com.apple.quarantine "$app.new" 2>/dev/null || true
  $SU rm -rf "$app"
  $SU mv "$app.new" "$app"
  # чтобы в терминале работала команда easy-tui
  has easy-tui || { $SU mkdir -p /usr/local/bin && $SU ln -sf "$exe" /usr/local/bin/easy-tui; } 2>/dev/null || true
}

# ---- много компьютеров ----
remote() { # хост журнал
  r() { ssh -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=30 "$1" "$2"; }
  sys=$(r "$1" 'uname -s' 2>"$2" </dev/null) || [ $? != 255 ] || return 255
  case $sys in
    Linux | Darwin | FreeBSD) r "$1" "env EASY_TUI_LANG=$LNG sh -s -- $ARGS" <"$SELF" >"$2" 2>&1 ;;
    *) # uname нет, значит Windows
      r "$1" "powershell -NoProfile -ExecutionPolicy Bypass -Command \"[Environment]::SetEnvironmentVariable('EASY_TUI_VERSION', '$VERSION'); irm $RAW/install.ps1 | iex\"" </dev/null >"$2" 2>&1 ;;
  esac
}
fleet() {
  has ssh || die "нужен ssh (в Alpine: apk add openssh-client)" "ssh is needed (Alpine: apk add openssh-client)"
  [ -f "$HOSTS" ] || die "нет файла $HOSTS" "no such file: $HOSTS"
  SELF=$0
  grep -q '^REPO=https://github.com/logonasa/easy-tui$' "$SELF" 2>/dev/null ||
    die "сначала сохраните скрипт в файл" "save the script to a file first"
  LNG=en; [ $RU = 0 ] || LNG=ru
  ARGS=; [ $TOOLS = 1 ] || ARGS='--no-tools'
  [ -z "$VERSION" ] || ARGS="$ARGS --version $VERSION"
  logs=$(mktemp -d "${TMPDIR:-/tmp}/easy-tui-hosts.XXXXXX")
  sed 's/#.*//; s/[[:space:]]//g; /^$/d' "$HOSTS" | sort -u >"$logs/list"
  total=$(wc -l <"$logs/list" | tr -d ' ')
  [ "$total" != 0 ] || die "в $HOSTS нет ни одного хоста" "$HOSTS has no hosts"
  ! grep -n '^-' "$logs/list" || die "имя хоста не может начинаться с «-»" "a host name cannot start with \"-\""
  say "Хостов: $total, сразу по $JOBS" "Hosts: $total, $JOBS at a time"
  # журнал хоста это его имя, где «/» и подобное заменены
  one() {
    log=$logs/$(printf %s "$1" | tr -c 'A-Za-z0-9.@_-' _).log
    if remote "$1" "$log"; then mark=ok; else mark=FAIL; echo "$1" >>"$logs/failed"; fi
    last=$(tr -d '\r' <"$log" | grep -v '^[[:space:]]*$' | tail -n 1 | sed 's/^==> //' || true)
    printf '%-5s %-28s %s\n' "$mark" "$1" "$last"
  }
  # очередь: каждый из JOBS работников берёт свои строки списка
  w=0
  while [ "$w" -lt "$JOBS" ]; do
    (awk -v j="$JOBS" -v w="$w" 'NR % j == w' "$logs/list" | while read -r h; do one "$h"; done) &
    w=$((w + 1))
  done
  wait
  bad=0; [ ! -f "$logs/failed" ] || bad=$(wc -l <"$logs/failed" | tr -d ' ')
  say "Готово: $((total - bad)) из $total. Журналы: $logs" "Done: $((total - bad)) of $total. Logs: $logs"
  [ "$bad" = 0 ]
}

main() {
  while [ $# -gt 0 ]; do
    case $1 in
      --no-tools) TOOLS=0 ;;
      --version) [ $# -gt 1 ] || die "после --version нужен номер" "--version needs a number"; VERSION=${2#v}; shift ;;
      --hosts) [ $# -gt 1 ] || die "после --hosts нужен файл" "--hosts needs a file"; HOSTS=$2; shift ;;
      --jobs) [ $# -gt 1 ] || die "после --jobs нужно число" "--jobs needs a number"; JOBS=$2; shift ;;
      *) die "непонятный параметр: $1. Есть --hosts, --no-tools, --version, --jobs" "unknown option: $1. Use --hosts, --no-tools, --version, --jobs" ;;
    esac
    shift
  done
  case $VERSION in *[!0-9.]*) die "номер версии вроде 0.11.0" "the version looks like 0.11.0" ;; esac
  case $JOBS in '' | *[!0-9]* | 0) die "--jobs: число от 1" "--jobs: a number from 1" ;; esac
  trap cleanup EXIT
  trap 'exit 130' INT TERM
  if [ -n "$HOSTS" ]; then fleet; else local_install; fi
}
main "$@"
