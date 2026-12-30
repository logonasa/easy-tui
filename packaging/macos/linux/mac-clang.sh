#!/bin/sh
# Имя важно: по «clang» в нём Rust понимает, какие параметры передавать.
# Компоновщик программ для macOS на Linux. В sdk лежат не библиотеки Apple, а списки функций, которые вызывает easy-tui.
# «undefined symbol: _имя» — программа стала вызывать новую функцию macOS: впишите имя в .tbd той библиотеки, где она есть.
case " $* " in *" x86_64 "*) t=x86_64 ;; *) t=arm64 ;; esac
sdk=$(cd "$(dirname "$0")" && pwd)/sdk
exec clang --target=$t-apple-macos"${MACOSX_DEPLOYMENT_TARGET:-13.0}" -isysroot "$sdk" -fuse-ld=lld -Wno-unused-command-line-argument "$@"
