//! Adds one "WiFi Audio" output device to the mixer and sends whatever is played
//! to it to the receivers ticked in the tray menu, as RTP (L16, 48 kHz stereo).
//! Unencrypted: trusted networks only.

mod pipewire_output;
mod pulse_output;
mod receivers;
mod tray;

use receivers::*;
use std::error::Error;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};

/// Turns Ctrl-C and `systemctl stop` into an event, so devices are removed properly.
/// Must run before any other thread starts, because threads inherit the blocked signals.
fn quit_on_signal(events: Sender<Event>) {
    // SAFETY: plain libc calls on a signal set that lives long enough.
    let signals = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::spawn(move || {
        let mut signal = 0;
        unsafe { libc::sigwait(&signals, &mut signal) };
        let _ = events.send(Event::Quit);
    });
}

/// Two drivers would add the device twice.
fn only_one(name: &str) -> Result<(), Box<dyn Error>> {
    let dir = std::env::var("XDG_RUNTIME_DIR")?;
    let lock = std::fs::File::create(format!("{dir}/{name}.lock"))?;
    if lock.try_lock().is_err() {
        return Err("already running. Use its tray icon to choose receivers.".into());
    }
    std::mem::forget(lock); // held until we exit
    Ok(())
}

fn state_dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(match std::env::var_os("XDG_STATE_HOME") {
        Some(dir) => dir.into(),
        None => PathBuf::from(std::env::var("HOME")?).join(".local/state"),
    })
}

fn run<O>(backend: fn(State<O>, std::sync::mpsc::Receiver<Event>) -> Result<(), Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
    let (sender, events) = channel();
    quit_on_signal(sender.clone());

    if let Some(arg) = std::env::args().nth(1) {
        let Ok(dest) = arg.parse::<SocketAddr>() else {
            eprintln!("usage: wifi-audio                choose receivers in the tray menu");
            eprintln!("       wifi-audio <ip>:<port>    one receiver, for networks that block discovery");
            std::process::exit(2);
        };
        let node = format!("wifi-audio.{}.{}", dest.ip(), dest.port());
        let mut state = State::new(&node, &format!("WiFi Audio ({})", dest.ip()));
        state.online.insert(arg.clone(), Receiver { name: arg.clone(), dest });
        sender.send(Event::Toggle(arg))?;
        return backend(state, events);
    }

    // The variable lets tests run beside the real driver without the two meeting.
    let (name, label) = match std::env::var("WIFI_AUDIO_NAME") {
        Ok(name) => (name.clone(), name),
        Err(_) => ("wifi-audio".into(), "WiFi Audio".into()),
    };
    only_one(&name)?;
    let found = sender.clone();
    browse(&name, move |event| {
        let _ = found.send(event);
    })?;
    let mut state = State::new(&name, &label).remember_in(state_dir()?.join(&name).join("receivers"));
    match tray::show(sender) {
        Ok(tray) => state.show = Box::new(move |rows| _ = tray.update(|t| t.rows = rows)),
        Err(e) => eprintln!("wifi-audio: no tray icon: {e}"),
    }
    backend(state, events)
}

fn main() {
    let result = if pulse_output::in_charge() { run(pulse_output::run) } else { run(pipewire_output::run) };
    if let Err(e) = result {
        eprintln!("wifi-audio: {e}");
        std::process::exit(1);
    }
}
