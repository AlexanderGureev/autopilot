# The recording in the README. Commands to repeat it are in art/README.md.
Set Shell bash
Set FontSize 23
Set Width 1600
Set Height 900
Set Padding 36
Set Framerate 16
Set PlaybackSpeed 1.5

Hide
Type `d=$(mktemp -d) && ln -s "${CARGO_TARGET_DIR:-$PWD/target}/release/autopilot" "$d/ap" && ln -s "$(command -v python3)" "$d/python3" && unset XDG_DATA_HOME XDG_STATE_HOME && export HOME=$d PATH=$d:/usr/bin:/bin PS1='$ ' && cd "$d" && clear`
Enter
Sleep 500ms
Show

Sleep 500ms
Type "ap demo"
Sleep 300ms
Enter
Sleep 2.5s
Enter
Sleep 5s
Type "q"
Sleep 1s
Down
Sleep 1.5s
Type "p"
Sleep 2.5s
Escape
Sleep 1s
Down
Sleep 1.5s
Enter
Sleep 3s
Type "q"
Sleep 1s
Up
Up
Sleep 4s
Type "h"
Sleep 1s
Enter
Sleep 3s
Type "f"
Sleep 3s
Escape
Sleep 1s
Type "q"
Sleep 1s
Type "q"
Sleep 500ms
