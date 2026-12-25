# ---
# relationships:
#   demonstrates: template-flow
# ---
Output docs/user/assets/template-flow.gif

Require bash

Set Shell "bash"
Set FontSize 15
Set Width 1280
Set Height 880
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 18ms

Hide
Type 'export PATH="${TOHA_BIN_DIR:-$PWD/target/debug}:$PATH"; export PS1="demo> "' Enter
Type 'DEMO=$(mktemp -d); cd "$DEMO"' Enter
Type 'export HOME="$DEMO/home" XDG_CONFIG_HOME="$DEMO/config" XDG_DATA_HOME="$DEMO/data" XDG_CACHE_HOME="$DEMO/cache" XDG_STATE_HOME="$DEMO/state"' Enter
Type 'mkdir -p "$HOME" flow-demo/template' Enter
Type 'cat <<EOF > flow-demo/template.yml' Enter
Type 'name: flow-demo' Enter
Type 'interview:' Enter
Type '  - id: proceed' Enter
Type '    type: confirm' Enter
Type '    prompt: Ready to scaffold?' Enter
Type '  - flow: stop' Enter
Type '    when: "not proceed"' Enter
Type '    label: declined at gate' Enter
Type '  - id: mode' Enter
Type '    type: select' Enter
Type '    options: [apply, preview]' Enter
Type '    prompt: Mode?' Enter
Type '  - flow: dry-run' Enter
Type `    when: "mode == 'preview'"` Enter
Type 'EOF' Enter
Type 'printf "generated\n" > flow-demo/template/result.txt' Enter
Type 'FORMAL=$(cd flow-demo && pwd)' Enter
Type 'printf "{\"template\":\"%s\",\"answers\":{\"proceed\":false}}\n" "$FORMAL" > stop.json' Enter
Type 'printf "{\"template\":\"%s\",\"answers\":{\"proceed\":true,\"mode\":\"preview\"}}\n" "$FORMAL" > preview.json' Enter
Type 'clear' Enter
Show

Type 'toha apply ./flow-demo ./out --answers stop.json' Enter
Sleep 2500ms
Type 'toha apply ./flow-demo ./out --answers preview.json' Enter
Sleep 2500ms
Type 'test ! -e ./out/result.txt && echo "No files written."' Enter
Sleep 2500ms
