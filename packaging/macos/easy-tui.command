#!/bin/sh
# Открывается терминалом, когда easy-tui.app запускают двойным щелчком.
cd "$HOME" || exit 1
exec "$(dirname "$0")/../MacOS/easy-tui"
