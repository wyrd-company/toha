# ---
# relationships:
#   demonstrates: template-hooks
# ---
Output docs/user/assets/template-hooks.gif

Require bash

Set Shell "bash"
Set FontSize 20
Set Width 1280
Set Height 740
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 20ms

Hide
Type 'export PATH="${TOHA_BIN_DIR:-$PWD/target/debug}:$PATH"; export PS1="demo> "' Enter
Type 'DEMO=$(mktemp -d); cd "$DEMO"' Enter
Type 'export HOME="$DEMO/home" XDG_CONFIG_HOME="$DEMO/config" XDG_DATA_HOME="$DEMO/data" XDG_CACHE_HOME="$DEMO/cache" XDG_STATE_HOME="$DEMO/state"' Enter
Type 'mkdir -p "$HOME" hook-demo/template' Enter
Type 'printf "name: hook-demo\nhooks:\n  - run: [echo, \"Hook ran for note.txt\"]\nmessages:\n  after-apply: \"Done.\"\n" > hook-demo/template.yml' Enter
Type 'printf "hello\n" > hook-demo/template/note.txt' Enter
Type 'clear' Enter
Show

Type 'toha apply ./hook-demo ./out --dry-run' Enter
Sleep 1500ms
Type 'toha apply ./hook-demo ./out' Enter
Sleep 2000ms
Type 'toha apply ./hook-demo ./out --trust' Enter
Sleep 2500ms
