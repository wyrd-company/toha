# ---
# relationships:
#   demonstrates: first-template
# ---
Output docs/user/assets/first-template.gif

Require bash
Require git

Set Shell "bash"
Set FontSize 18
Set Width 1280
Set Height 820
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 18ms

Hide
Type 'export PATH="${TOHA_BIN_DIR:-$PWD/target/debug}:$PATH"; export PS1="demo> "' Enter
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
Sleep 900ms
Type 'Weekly notes' Enter
Sleep 400ms
Type 'Planning' Enter
Sleep 400ms
Type 'n' Enter
Sleep 1200ms

Type 'toha apply "file://$PWD/first-template" ./notes' Enter
Sleep 900ms
Type 'Weekly notes' Enter
Sleep 400ms
Type 'Planning' Enter
Sleep 400ms
Type 'n' Enter
Sleep 1200ms

Type 'git -C notes add . && git -C notes -c user.name="Example" -c user.email="example@example.invalid" commit -qm "Apply template"' Enter
Sleep 800ms
Type 'printf "\nAction items:\n- Share roadmap\n" >> notes/note.txt' Enter
Sleep 500ms
Type 'git -C notes add note.txt && git -C notes -c user.name="Example" -c user.email="example@example.invalid" commit -qm "Add action items"' Enter
Sleep 800ms

Hide
Type 'sed -i "s/version: 1.0.0/version: 1.1.0/" first-template/template.yml' Enter
Type 'sed -i "s/Topic:/Status: Active\nTopic:/" first-template/template/note.txt' Enter
Type 'git -C first-template add . && git -C first-template -c user.name="Example" -c user.email="example@example.invalid" commit -qm "Add status line"' Enter
Show

Type 'toha apply "file://$PWD/first-template" ./notes --update' Enter
Sleep 1500ms
Type 'cat notes/note.txt' Enter
Sleep 3000ms
