# On a laptop

What `packages/laptop` (in Settings' package, `yggdrasil-settings`) and Settings' `battery` helper add on a laptop or a 2-in-1.
On a computer without the hardware each part says so and stops, and Settings shows nothing of it.

## Battery

The battery sits beside the clock in the top bar; its drop-down has the power mode and the charge limit, and Settings > Power
the same (Settings' `battery` helper, `/usr/lib/yggdrasil/battery`, a bar add-on fed by `battery watch` at login, with
low-battery warnings). Brightness is in the volume and brightness pop-up.

Settings > Power sets a power mode for each power source (When plugged in, On battery; `~/.config/yggdrasil/power.conf`), and the
helper switches as the charger is connected or pulled out. A charger counts by any plug: the laptop's own, USB-C or wireless
(`yggdrasil_conf::power_supply`, the rule the installer's note to plug in uses too). A mouse's battery and a phone on a USB port
do not count. Where the kernel lists no charger the battery's own word (charging, discharging) decides, and while it says neither
the mode stays as it is. Tests: `yggdrasil-conf`'s `power_supply.rs` (made-up laptops and desktops),
`a_usb_c_charger_plugged_in_or_pulled_out_changes_the_mode` (the helper), `tests/battery.rs` there (`battery watch` itself, on
made-up power supplies) and `a_mode_is_set_at_once_only_for_the_power_source_in_use` (Settings).

## Tablet mode and rotation

`/usr/lib/yggdrasil/tablet watch` is autostarted; it says "off" and stops on a computer without an accelerometer or a
tablet-mode switch. Folding the screen back flips the switch; the compositor gets the switch's event and runs `tablet mode on`
or `tablet mode off`, which tell the watcher. Folded, the built-in screen (eDP) follows the accelerometer through
iio-sensor-proxy: the watcher gives the turn to the compositor through yggdrasil-wm (the control socket's `transform`), and the
compositor turns the touchscreen and the built-in pen with the screen so a touch lands under the finger; opened, it goes
upright. The sensor is claimed only while it is followed. The compositor keeps the turn when it reads Settings' monitors.lua
again.

The on-screen keyboard (wvkbd, Agora's "On-screen keyboard") shows while folded and no keyboard is plugged in by USB or
Bluetooth (read from /sys, no input device is opened). It types through the compositor's zwp_virtual_keyboard_v1 (the
compositor's README, "Sandboxed programs" and "On-screen keyboards"), which sandboxed programs are not offered. Super+Ctrl+O
and the top bar's keyboard button show or hide it on demand, folded or not, through `yggdrasil-osk` (the watcher is told
`osk toggle`; the choice holds until the laptop is folded or opened again; on a computer without tablet mode `yggdrasil-osk`
keeps the keyboard itself until the next press; [ACCESSIBILITY.md](ACCESSIBILITY.md)). The lock screen asks the watcher
(`keyboard?`) and shows its own keyboard while wvkbd is wanted. Settings > Displays has Lock rotation and the keyboard switch
(`~/.config/yggdrasil/tablet.conf`).

Known limitations: the turn's direction and the touch turn have been checked with a pretend iio-sensor-proxy (`packages/laptop`'s
tests), not on a laptop.

## Fingerprint reader

fprintd and libfprint are an online component (Agora's "Fingerprint reader"; an OS's installer can offer it, ticked when a
reader libfprint supports is plugged in, and with `needs` in the OS's list only where the reader can be used). Until Secure Boot is on and the system disk is encrypted, a finger cannot be added
and sudo cannot take one; Settings says which is missing. It says to wait for Secure Boot only on a system that starts with
it on: the install signed its boot files, and the firmware holds the certificate they are signed with
(`yggdrasil_conf::secure_boot::keys_enrolled`, no root needed; docs/INSTALLER.md, "Secure Boot"). On every other system
whose Secure Boot is off (it was not set up, a signature or the enrollment failed, the firmware's keys were cleared, changed
or put back to the factory's, the disk was moved to another computer) it says only that the reader cannot be used on this
system yet: with Secure Boot switched on in the firmware, that system might not start. When the firmware's keys cannot be read
(no efivarfs, a firmware without the variables), it says that this is not known. With Secure Boot on and the disk
encrypted, Settings > Users > Fingerprint enrols a finger (fprintd asks for your password through the polkit agent) and
removes them. **Fingerprint for sudo** is a switch there, off until you turn it on: `pkexec /usr/lib/yggdrasil/fingerprint
sudo on` (`org.yggdrasil.fingerprint.sudo`, an administrator's password every time) puts a marker line and `auth sufficient
pam_fprintd.so` at the top of /etc/pam.d/sudo; "sufficient", so no finger (Ctrl+C, the time running out, no reader) falls
through to the password as before. `sudo off` takes exactly those two lines out.

Known limitations: the lock screen, the password boxes (polkit) and the login screen do not take a fingerprint.
