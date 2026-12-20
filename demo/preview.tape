Output preview.gif
Set Shell bash
Set FontFamily "Noto Sans Mono"
Set FontSize 15
Set Width 1720
Set Height 1200
Set Padding 8
Set Framerate 10
Set Theme { "background": "#080b0c", "foreground": "#f8f5ed", "cursor": "#080b0c" }

# Start off camera. Keep the shell, machine paths and server logs out of the GIF.
Hide
Type "bash launch.sh"
Enter
Wait+Screen@15s /DECODE/
Tab
Wait+Screen@180s /TOKENS PER REQUEST/
Wait+Screen@120s /Total [4-9]/
Wait+Screen@30s /Active [1-9]/
Sleep 1s
Show
Sleep 5s
Tab
Sleep 5s
Tab
Sleep 3s
Shift+Tab
Sleep 2s
Shift+Tab
Sleep 3s
Hide
Ctrl+C
Wait+Screen@30s /Exit/
Enter
Sleep 1s
