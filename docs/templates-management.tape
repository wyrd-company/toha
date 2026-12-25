# ---
# relationships:
#   demonstrates: templates-management
# ---
Output docs/user/assets/templates-management.gif

Require bash

Set Shell "bash"
Set FontSize 20
Set Width 1280
Set Height 700
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 22ms

Hide
Type 'export PATH="${TOHA_BIN_DIR:-$PWD/target/debug}:$PATH"; export PS1="demo> "' Enter
Type 'DEMO=$(mktemp -d)' Enter
Type 'cp -R docs/user/examples/first-template "$DEMO/note-template"' Enter
Type 'cd "$DEMO"' Enter
Type 'export HOME="$DEMO/home" XDG_CONFIG_HOME="$DEMO/config" XDG_DATA_HOME="$DEMO/data" XDG_CACHE_HOME="$DEMO/cache" XDG_STATE_HOME="$DEMO/state"' Enter
Type 'mkdir -p "$HOME"' Enter
Type 'clear' Enter
Show

Type 'toha templates add ./note-template --alias daily-note' Enter
Sleep 1200ms
Type 'toha templates list --user' Enter
Sleep 2200ms
Type 'toha templates alias --remove daily-note' Enter
Sleep 1200ms
Type 'toha templates remove note' Enter
Sleep 2000ms
