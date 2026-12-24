easy-tui, a file manager for the terminal
Requires macOS 13 or newer, @CPU@.

INSTALLATION

1. Drag easy-tui onto the Applications folder in this window.

2. Open Terminal (Cmd+Space, type Terminal), paste this line and press Enter:

   xattr -dr com.apple.quarantine /Applications/easy-tui.app

   Why: the app is not verified by Apple (a paid service for developers), and
   macOS will not open it without this line. It lifts the block from easy-tui only.
   Do this only if you trust the person who gave you this file.

3. Start easy-tui from Applications like any other app. A terminal window opens.

Search, archives, storage, PDF and video previews are included.

OPTIONAL

- Icons: open the font in the "Icon font" folder, click Install and choose
  JetBrainsMono Nerd Font Mono in your terminal settings.
- Images and colors look best in iTerm2 (https://iterm2.com, free).
  If it is installed, easy-tui opens in it by itself. iTerm2 asks whether to run
  easy-tui.command: this is expected, click OK.
- Word and Excel documents open in LibreOffice if it is installed
  (https://libreoffice.org), otherwise in the default app.
- The easy-tui command in any terminal:

   sudo mkdir -p /usr/local/bin
   sudo ln -sf /Applications/easy-tui.app/Contents/MacOS/easy-tui /usr/local/bin/easy-tui

FIRST STEPS

F1 shows all keys, q quits, arrows and the mouse move around.

REMOVAL

Drag easy-tui from Applications to the Trash. Settings are in ~/.config/easy-tui.
