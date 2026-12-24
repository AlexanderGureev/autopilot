# The recording in the README. Commands to repeat it are in art/README.md.
Set Shell bash
Set FontSize 26
Set Width 1600
Set Height 800
Set Padding 36
Set Framerate 20
Set PlaybackSpeed 1.5

Hide
Type "d=$(mktemp -d) && ln -s $PWD/target/release/autopilot $d/ap && export HOME=$d PATH=$d:/usr/bin:/bin PS1='$ ' && cd $d && clear"
Enter
Sleep 500ms
Show

Sleep 500ms
Type "ap demo"
Sleep 300ms
Enter
Sleep 32s
