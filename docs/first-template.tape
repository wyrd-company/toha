# ---
# relationships:
#   demonstrates: first-template
# ---
Output docs/user/assets/first-template.gif

Require bash
Require git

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
Set TypingSpeed 22ms

Hide
Type 'export PATH="$PWD/target/debug:$PATH"; export PS1="demo> "' Enter
Type 'DEMO=$(mktemp -d)' Enter
Type 'cp -R docs/user/examples/first-template "$DEMO/first-template"' Enter
Type 'cd "$DEMO"' Enter
Type 'export HOME="$DEMO/home" XDG_CONFIG_HOME="$DEMO/config" XDG_DATA_HOME="$DEMO/data" XDG_CACHE_HOME="$DEMO/cache" XDG_STATE_HOME="$DEMO/state"' Enter
Type 'mkdir -p "$HOME" notes' Enter
Type 'git -C first-template init -q -b main && git -C first-template add . && git -C first-template -c user.name="Example" -c user.email="example@example.invalid" commit -qm "Initial"' Enter
Type 'git -C notes init -q -b main' Enter
Type 'clear' Enter
Show

Type 'toha apply "file://$PWD/first-template" ./notes --dry-run' Enter
Sleep 800ms
Type 'Weekly notes' Enter
Sleep 400ms
Type 'Planning' Enter
Sleep 400ms
Type 'n' Enter
Sleep 1500ms

Type 'toha apply "file://$PWD/first-template" ./notes' Enter
Sleep 800ms
Type 'Weekly notes' Enter
Sleep 400ms
Type 'Planning' Enter
Sleep 400ms
Type 'n' Enter
Sleep 1500ms

Type 'cat notes/note.txt' Enter
Sleep 2500ms
