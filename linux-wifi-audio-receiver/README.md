# WiFi Audio receiver for Linux

Plays your PC's sound on another Linux machine: a Raspberry Pi, a mini PC or an old laptop with a
speaker. It works like the phone app and shows up in the same tray menu on the PC.

## Which package

| Machine | Package | Interface |
|---|---|---|
| Without a screen (Raspberry Pi OS Lite, a server) | `wifi-audio-receiver` | Web page |
| With a desktop | `wifi-audio-receiver-desktop` | Window, and the same web page |

Take the file ending in `armhf` for 32-bit Raspberry Pi OS (from the first Pi on), `arm64` for 64-bit
Raspberry Pi OS, and `amd64` for a PC. `dpkg --print-architecture` tells which one a machine needs.

    sudo apt install ./wifi-audio-receiver_0.1.0-1_armhf.deb

## Use

1. Without a screen: open `http://<name of the machine>.local:46000` in a browser on any phone or PC.
   With a desktop: open **WiFi Audio Receiver** from the app menu.
2. On the PC, click the WiFi Audio tray icon and tick the receiver's name.
3. Choose **WiFi Audio** as the sound output on the PC.

It starts by itself, without a screen when the machine starts, on a desktop when you log in.

## If something is wrong

- **No sound, but the page says Playing:** pick another speaker under Settings. On a Raspberry Pi the
  default is often HDMI. If it is only quiet, raise the sound card's own volume with `alsamixer`.
- **Speaker not working:** another program uses it, or it is unplugged.
- **Sound breaks up:** raise the buffer under Settings.
- **Not in the PC's tray menu:** both must be on the same network. Otherwise run the command shown
  under Settings, Connection on the PC.
- **What it logs:** `journalctl -u wifi-audio-receiver`, on a desktop `journalctl --user -u wifi-audio-receiver`.

## Good to know

- The sound is not encrypted and the page has no password. Everyone on your network can open it.
- Do not tick a PC in its own tray menu. Its sound would go round in circles.
- Two receivers are not kept in step exactly, so in one room you may hear a slight echo.

## Build

`./build.sh` makes all packages in `target/debs`. `cargo test` runs the checks. The jitter buffer and
the equalizer are the phone app's own files, from `../android-wifi-audio-receiver/rust/src`.
