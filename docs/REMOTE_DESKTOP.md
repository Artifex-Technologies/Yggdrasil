# The desktop on a tablet

Sunshine on the computer and Moonlight on a tablet or a phone show the desktop there and take its keyboard, trackpad and touch.
The compositor can give the stream a screen of its own: it has the tablet's size, the windows, the bar and the dock are on it,
and the monitor is dark while it is there ([COMPOSITOR.md](COMPOSITOR.md), "virtual screen"). Sunshine is not part of Yggdrasil;
it is installed from the distribution's packages.

1. Save this as `~/.local/bin/stream-screen` and make it executable (`chmod +x ~/.local/bin/stream-screen`):

   ```sh
   #!/bin/sh
   # Sunshine runs it with "start" before a stream and with "stop" when the session is ended in Moonlight.
   case "$1" in
   start)
       size="${SUNSHINE_CLIENT_WIDTH:-1920}x${SUNSHINE_CLIENT_HEIGHT:-1080}"
       yggdrasil-compositor ctl virtual-output add TABLET "$size@2@${SUNSHINE_CLIENT_FPS:-60}" alone
       ;;
   stop) yggdrasil-compositor ctl virtual-output remove TABLET ;;
   esac
   exit 0
   ```

   The `2` is the scale: 2 suits a tablet with a sharp screen, 1 a stream of 1080 lines or fewer.

2. In `~/.config/sunshine/sunshine.conf`, with your own home folder in the paths:

   ```
   output_name = TABLET
   global_prep_cmd = [{"do":"/home/you/.local/bin/stream-screen start","undo":"/home/you/.local/bin/stream-screen stop"}]
   ```

3. Restart Sunshine, and choose the tablet's own resolution in Moonlight.

**Quit** in Moonlight brings the monitor back. After a mere disconnect it stays dark, so the stream can be taken up again; a key
pressed on the computer's own keyboard brings it back too. A new resolution or frame rate counts from the next session on, after
Quit.

**From outside the home**, a private network such as Tailscale on both devices lets Moonlight reach the computer without opening
a port on the router. Leave Sunshine's `upnp` off.

**When something is not right**

- The trackpad does nothing although the picture is there: Moonlight lost the pointer to the tablet's own. Close it in the app
  switcher, open it again and keep it full screen.
- Small text is unclear: raise the bitrate in Moonlight.
- No sound: Sunshine takes the sound of the default output. Choose the right one in Settings > Sound.
