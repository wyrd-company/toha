# ---
# relationships:
#   demonstrates: install
# ---
Require bash

Set Shell "bash"
Set FontSize 18
Set Width 1120
Set Height 560
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 1ms

Hide
Type 'export PATH="${TOHA_BIN_DIR:-$PWD/target/debug}:$PATH"; export PS1="demo> "' Enter
Type 'clear' Enter
Sleep 300ms
Show

Type "toha --version" Enter
Sleep 400ms
Type "toha --help" Enter
Sleep 1s
Screenshot docs/user/assets/install.png
