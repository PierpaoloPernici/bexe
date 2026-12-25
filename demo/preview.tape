Output preview.gif
Set Shell bash
Set FontFamily "Noto Sans Mono"
Set FontSize 15
Set Width 1720
Set Height 1200
Set Padding 8
Set Framerate 10
Set Theme { "background": "#0e1114", "foreground": "#f8f5ed", "cursor": "#0e1114" }

# Start off camera. Keep the shell, machine paths and server logs out of the GIF.
Hide
Type "bash launch.sh"
Enter
Wait+Screen@15s /DECODE/
Wait+Screen@180s /MODEL TOPOLOGY/
Wait+Screen@120s /Total [4-9]/
Wait+Screen@30s /Active [1-9]/
Sleep 1s
Show
Sleep 6s
Type "3"
Sleep 4s
Type "4"
Sleep 4s
Type "5"
Sleep 3s
Down
Sleep 2s
Type "1"
Sleep 4s
Hide
Ctrl+C
Wait+Screen@30s /Exit/
Enter
Sleep 1s
