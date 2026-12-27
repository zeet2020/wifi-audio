//! Output devices on systems where PulseAudio handles sound.
//!
//! Each one is PulseAudio's own module-pipe-sink, which writes what is played,
//! volume applied, into a pipe that we read. Recording a sink's monitor would
//! work too, but PulseAudio may move a recording to the microphone.

use crate::{CHANNELS, Event, FRAME_BYTES, RATE, State, Targets};
use std::error::Error;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Receiver;

const OWNER: &str = "wifi-audio.pid="; // marks our modules, see remove_stale()

fn pactl(args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = Command::new("pactl").env("LC_ALL", "C").args(args).output()?;
    if !out.status.success() {
        return Err(format!("pactl {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// PipeWire answers here too, but says so in the name. PipeWire merely running
/// proves nothing: Ubuntu 22.04 has it for screen sharing, with sound on PulseAudio.
pub fn in_charge() -> bool {
    pactl(&["info"]).is_ok_and(|info| {
        info.lines().any(|line| line.starts_with("Server Name:") && !line.contains("PipeWire"))
    })
}

/// PulseAudio keeps modules when their creator is killed. Remove such leftovers.
fn remove_stale() -> Result<(), Box<dyn Error>> {
    for line in pactl(&["list", "short", "modules"])?.lines() {
        let Some((_, rest)) = line.split_once(OWNER) else { continue };
        let pid: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !Path::new(&format!("/proc/{pid}")).exists() {
            pactl(&["unload-module", line.split_whitespace().next().unwrap_or_default()])?;
        }
    }
    Ok(())
}

pub struct Output {
    module: String,
    closing: Arc<AtomicBool>,
}

impl Drop for Output {
    fn drop(&mut self) {
        self.closing.store(true, SeqCst);
        let _ = pactl(&["unload-module", &self.module]); // also ends the reading thread
    }
}

impl Output {
    fn new(node: &str, label: &str, targets: Targets) -> Result<Self, Box<dyn Error>> {
        // In the runtime dir, so other users cannot listen in.
        let pipe = format!("{}/{node}.pipe", std::env::var("XDG_RUNTIME_DIR")?);
        let _ = std::fs::remove_file(&pipe);
        let module = pactl(&[
            "load-module",
            "module-pipe-sink",
            &format!("file={pipe}"),
            &format!("sink_name={node}"),
            "format=s16be", // RTP L16 is big endian
            &format!("rate={RATE}"),
            &format!("channels={CHANNELS}"),
            "use_system_clock_for_timing=yes", // else it plays as fast as we read
            &format!("sink_properties='device.description=\"{label}\" {OWNER}{}'", std::process::id()),
        ])?;
        let closing = Arc::new(AtomicBool::new(false));
        let output = Output { module: module.trim().into(), closing: closing.clone() };

        let mut pipe = File::open(pipe)?;
        std::thread::spawn(move || {
            let mut buf = [0; 256 * FRAME_BYTES];
            while pipe.read_exact(&mut buf).is_ok() {
                crate::send_to_all(&targets, &buf);
            }
            if !closing.load(SeqCst) {
                eprintln!("wifi-audio: lost audio server");
                std::process::exit(1); // systemd restarts us
            }
        });
        Ok(output)
    }
}

pub fn run(mut state: State<Output>, events: Receiver<Event>) -> Result<(), Box<dyn Error>> {
    remove_stale()?;
    for event in events {
        if !state.handle(event, Output::new) {
            break;
        }
    }
    Ok(())
}
