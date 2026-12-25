# ---
# relationships:
#   demonstrates: generating-into-subpaths
# ---
Output docs/user/assets/generating-into-subpaths.gif

Require bash
Require git
Require jq

Set Shell "bash"
Set FontSize 20
Set Width 1280
Set Height 760
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 20ms

Hide
Type 'export PATH="${TOHA_BIN_DIR:-$PWD/target/debug}:$PATH"; export PS1="demo> "' Enter
Type 'DEMO=$(mktemp -d)' Enter
Type 'cp -R docs/user/examples/first-template "$DEMO/note-template"' Enter
Type 'cd "$DEMO"' Enter
Type 'export HOME="$DEMO/home" XDG_CONFIG_HOME="$DEMO/config" XDG_DATA_HOME="$DEMO/data" XDG_CACHE_HOME="$DEMO/cache" XDG_STATE_HOME="$DEMO/state"' Enter
Type 'mkdir -p "$HOME" project && git -C project init -q -b main' Enter
Type 'FORMAL=$(cd note-template && pwd)' Enter
Type 'printf "{\"template\":\"%s\",\"answers\":{\"title\":\"Alpha note\",\"topic\":\"Platform\",\"include_summary\":false}}\n" "$FORMAL" > alpha.json' Enter
Type 'printf "{\"template\":\"%s\",\"answers\":{\"title\":\"Beta note\"}}\n" "$FORMAL" > beta.json' Enter
Type 'clear' Enter
Show

Type 'toha apply ./note-template ./project/notes/alpha --answers alpha.json | jq "{status, files}"' Enter
Sleep 1500ms
Type 'git -C project add . && git -C project -c user.name="Example" -c user.email="example@example.invalid" commit -qm "Add alpha"' Enter
Sleep 1000ms
Type 'toha apply ./note-template ./project/notes/beta --like notes/alpha --answers beta.json | jq "{status, seed}"' Enter
Sleep 2000ms
Type 'cat project/notes/beta/note.txt' Enter
Sleep 3000ms
