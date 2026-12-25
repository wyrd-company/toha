# ---
# relationships:
#   demonstrates: template-injection
# ---
Output docs/user/assets/template-injection.gif

Require bash

Set Shell "bash"
Set FontSize 18
Set Width 1280
Set Height 780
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
Type 'cp -R docs/user/examples/injection "$DEMO/injection"' Enter
Type 'cd "$DEMO"' Enter
Type 'export HOME="$DEMO/home" XDG_CONFIG_HOME="$DEMO/config" XDG_DATA_HOME="$DEMO/data" XDG_CACHE_HOME="$DEMO/cache" XDG_STATE_HOME="$DEMO/state"' Enter
Type 'mkdir -p "$HOME" project/config' Enter
Type 'printf "[service]\nname = \"sample\"\n" > project/config/service.toml' Enter
Type 'printf "{\n  \"name\": \"sample\",\n  \"scripts\": {\n    \"start\": \"node index.js\"\n  }\n}\n" > project/package.json' Enter
Type 'clear' Enter
Show

Type 'toha apply ./injection ./project --dry-run' Enter
Sleep 1500ms
Type 'toha apply ./injection ./project' Enter
Sleep 1500ms
Type 'sed -i "s/telemetry_enabled = true/telemetry_enabled = false/" project/config/service.toml' Enter
Sleep 800ms
Type 'toha apply ./injection ./project' Enter
Sleep 1800ms
Type 'toha apply ./injection ./project --force' Enter
Sleep 2200ms
