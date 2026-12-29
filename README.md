# WiFi Audio

Play your PC's sound on phones, a Raspberry Pi or another Linux machine over WiFi.

| Folder | What it is | Build |
|---|---|---|
| [`wifi-audio-driver`](wifi-audio-driver) | Sender for Linux | `cargo deb` |
| [`android-wifi-audio-receiver`](android-wifi-audio-receiver) | Receiver for Android 8+ | `./gradlew assembleRelease` |
| [`linux-wifi-audio-receiver`](linux-wifi-audio-receiver/README.md) | Receiver for Linux and Raspberry Pi | `./build.sh` |

## Use

1. Download the packages from [Releases](../../releases).
2. Install a receiver and open it.
3. Install the sender. On Linux:
   ```sh
   sudo apt install ./wifi-audio_*_amd64.deb
   systemctl --user enable --now wifi-audio
   ```
4. Tick the receiver in the tray menu, then choose **WiFi Audio** as the sound output.

The sound is not encrypted: use it only on a network you trust.

What each build needs is in [`build.yml`](.github/workflows/build.yml).

Licence: [MIT](LICENSE). Libraries inside: [THIRD-PARTY.txt](THIRD-PARTY.txt), made by `./licenses.sh`.
