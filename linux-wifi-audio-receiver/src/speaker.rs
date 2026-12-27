//! Plays through ALSA's own `aplay`, which knows every sound card and saves us its library.

use crate::App;
use crate::effects::Effects;
use crate::jitter::{Player, RATE};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::thread::sleep;
use std::time::Duration;

const CHUNK: usize = RATE as usize / 100; // 10 ms

pub fn play(app: &App) {
    loop {
        if !app.running.load(Relaxed) {
            sleep(Duration::from_millis(100));
        } else if let Err(e) = play_until_changed(app) {
            // Unplugged or in use. It may come back. Logged once, not at every try.
            if app.speaker_works.swap(false, Relaxed) {
                eprintln!("wifi-audio-receiver: speaker: {e}");
            }
            sleep(Duration::from_secs(1));
        }
    }
}

/// Returns when the listener stops the receiver or picks another speaker.
fn play_until_changed(app: &App) -> std::io::Result<()> {
    let device = app.settings.lock().unwrap().speaker.clone();
    let rate = RATE.to_string();
    let mut aplay = Command::new("aplay")
        .args(["-q", "-D", &device, "-t", "raw", "-f", "S16_LE", "-c", "2", "-r", &rate])
        .args(["--period-time=10000", "--buffer-time=40000"]) // microseconds
        .stdin(Stdio::piped())
        .stderr(if app.speaker_works.load(Relaxed) { Stdio::inherit() } else { Stdio::null() })
        .spawn()?;
    let mut pipe = aplay.stdin.take().expect("piped");
    // SAFETY: plain call on an open pipe. Normally it holds 340 ms, which would all be delay.
    unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };

    let mut player = Player::new(app.jitter.clone());
    let mut effects = Effects::new();
    let mut gain = 0.0;
    let mut written = 0;
    let result = loop {
        let (speaker, volume) = {
            let settings = app.settings.lock().unwrap();
            (settings.speaker.clone(), settings.volume)
        };
        if speaker != device || !app.running.load(Relaxed) {
            break Ok(());
        }
        let mut frames = [[0i16; 2]; CHUNK];
        player.pull(&mut frames);
        effects.process(&app.effects, &mut frames);
        // Cubed, like the volume slider on the PC, because that is how ears work.
        let wanted = (volume as f32 / 100.0).powi(3);
        let step = (wanted - gain) / CHUNK as f32; // glides, so it does not click
        let mut bytes = Vec::with_capacity(CHUNK * 4);
        for (i, frame) in frames.iter().enumerate() {
            let gain = gain + step * (i + 1) as f32;
            bytes.extend(frame.iter().flat_map(|s| ((*s as f32 * gain).round() as i16).to_le_bytes()));
        }
        gain = wanted;
        // Waits until aplay has room, which is what sets our pace.
        if let Err(e) = pipe.write_all(&bytes) {
            break Err(e);
        }
        written += 1;
        if written == 20 {
            app.speaker_works.store(true, Relaxed); // more than fits in the pipe, so it is being played
        }
    };
    let _ = aplay.kill();
    let _ = aplay.wait();
    result
}

/// Device and description of every sound card output.
pub fn list() -> Vec<(String, String)> {
    // On a desktop the sound server has the cards, and the system's mixer chooses between them.
    let session = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    if ["pipewire-0", "pulse/native"].iter().any(|socket| Path::new(&session).join(socket).exists()) {
        return parse("");
    }
    let output = Command::new("aplay").arg("-l").env("LC_ALL", "C").output();
    parse(&output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
}

/// Lines look like: card 1: Headphones [bcm2835 Headphones], device 0: bcm2835 Headphones [bcm2835 Headphones]
fn parse(text: &str) -> Vec<(String, String)> {
    let mut all = vec![("default".into(), "Default".into())];
    all.extend(text.lines().filter_map(|line| {
        let (card, device) = line.strip_prefix("card ")?.split_once(", device ")?;
        let id = card.split_once(": ")?.1.split_once(" [")?.0;
        let (number, name) = device.split_once(": ")?;
        let card_name = card.split_once('[')?.1.trim_end_matches(']');
        let name = name.split_once(" [").map_or(name, |(_, name)| name.trim_end_matches(']'));
        let label = if name == card_name { name.into() } else { format!("{card_name}, {name}") };
        Some((format!("plughw:CARD={id},DEV={number}"), label))
    }));
    all
}

#[cfg(test)]
#[test]
fn finds_sound_cards() {
    let text = "**** List of PLAYBACK Hardware Devices ****\n\
        card 0: vc4hdmi [vc4-hdmi], device 0: MAI PCM i2s-hifi-0 [MAI PCM i2s-hifi-0]\n  Subdevices: 1/1\n  Subdevice #0: subdevice #0\n\
        card 1: Headphones [bcm2835 Headphones], device 0: bcm2835 Headphones [bcm2835 Headphones]\n";
    let expected = [("default", "Default"), ("plughw:CARD=vc4hdmi,DEV=0", "vc4-hdmi, MAI PCM i2s-hifi-0"), ("plughw:CARD=Headphones,DEV=0", "bcm2835 Headphones")];
    assert_eq!(parse(text), expected.map(|(a, b)| (a.to_string(), b.to_string())));
}
