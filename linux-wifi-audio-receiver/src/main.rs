//! Plays the sound that ../wifi-audio-driver sends on this machine's speaker. Meant for a
//! small computer without a screen: the interface is a web page on the same port number.
//! Unencrypted: trusted networks only.

#[path = "../../android-wifi-audio-receiver/rust/src/effects.rs"]
mod effects;
#[path = "../../android-wifi-audio-receiver/rust/src/jitter.rs"]
mod jitter;
mod settings;
mod speaker;
mod web;

use jitter::{Jitter, Receiver};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use settings::Settings;
use std::error::Error;
use std::net::{IpAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

struct App {
    port: u16,
    file: PathBuf,
    settings: Mutex<Settings>,
    unsaved: AtomicBool,
    /// Not kept: after a restart it always runs and makes sound.
    running: AtomicBool,
    muted: AtomicBool,
    speaker_works: AtomicBool,
    jitter: Arc<Jitter>,
    effects: effects::Settings,
    mdns: ServiceDaemon,
    service: String,
    announced: Mutex<Option<String>>,
}

impl App {
    /// Called by the web page. None: no such setting, or not a valid value for it.
    fn change(&self, key: &str, value: &str) -> Option<()> {
        match (key, value) {
            ("muted", "0" | "1") => {
                self.muted.store(value == "1", Relaxed);
                self.effects.set_muted(value == "1");
            }
            ("running", "0" | "1") => {
                self.running.store(value == "1", Relaxed);
                self.announce();
            }
            _ => {
                self.settings.lock().unwrap().set(key, value)?;
                self.unsaved.store(true, Relaxed);
                self.apply();
                if key == "name" {
                    self.announce();
                }
            }
        }
        Some(())
    }

    fn apply(&self) {
        let settings = self.settings.lock().unwrap();
        self.effects.set_channel(settings.channel);
        settings.eq.iter().enumerate().for_each(|(band, db)| self.effects.set_eq(band, *db));
        self.jitter.set_buffer_ms(settings.buffer_ms);
    }

    /// Shows this receiver, under its current name, in the PC's tray menu while it runs.
    fn announce(&self) {
        let mut announced = self.announced.lock().unwrap();
        if let Some(old) = announced.take()
            && let Ok(done) = self.mdns.unregister(&old)
        {
            let _ = done.recv_timeout(Duration::from_secs(1));
        }
        if self.running.load(Relaxed) {
            let name = self.settings.lock().unwrap().name.clone();
            // Not the machine's own name, which avahi announces.
            let host = format!("wifi-audio-{}.local.", hostname().replace(|c: char| !c.is_ascii_alphanumeric(), "-"));
            let service = ServiceInfo::new(&self.service, &name, &host, (), self.port, None).map(ServiceInfo::enable_addr_auto);
            match service.and_then(|service| {
                *announced = Some(service.get_fullname().into());
                self.mdns.register(service)
            }) {
                Ok(()) => println!("broadcasting as {name}"),
                Err(e) => eprintln!("wifi-audio-receiver: cannot broadcast: {e}"),
            }
        }
    }

    /// Ours on the network that leads to the outside.
    fn address(&self) -> Option<IpAddr> {
        let probe = UdpSocket::bind("0.0.0.0:0").ok()?;
        probe.connect("192.0.2.1:9").ok()?; // sends nothing
        Some(probe.local_addr().ok()?.ip())
    }

    fn save(&self) {
        if self.unsaved.swap(false, Relaxed) {
            let settings = self.settings.lock().unwrap().clone();
            if let Err(e) = settings.save(&self.file) {
                eprintln!("wifi-audio-receiver: cannot save {}: {e}", self.file.display());
            }
        }
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").map_or("Linux".into(), |name| name.trim().into())
}

/// systemd tells the service where. Otherwise in the user's own folder.
fn state_dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(match std::env::var_os("STATE_DIRECTORY") {
        Some(dir) => dir.into(),
        None => PathBuf::from(std::env::var("HOME")?).join(".local/state/wifi-audio-receiver"),
    })
}

/// Must run before any other thread starts, because threads inherit the blocked signals.
fn block_signals() -> libc::sigset_t {
    // SAFETY: plain libc calls on a signal set that lives long enough.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

fn receive(app: &App, socket: &UdpSocket) {
    let mut receiver = Receiver::new(app.jitter.clone());
    let mut packet = [0; 2048];
    loop {
        match socket.recv(&mut packet) {
            Ok(size) if app.running.load(Relaxed) => receiver.push(&packet[..size], Instant::now()),
            Ok(_) => {}
            Err(_) => thread::sleep(Duration::from_millis(100)), // network changing
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let signals = block_signals();
    // The variables let tests run beside a real receiver and driver without them meeting.
    let port = std::env::var("WIFI_AUDIO_PORT").ok().map_or(Ok(46000), |port| port.parse())?;
    let service = std::env::var("WIFI_AUDIO_NAME").unwrap_or("wifi-audio".into());

    let in_use = |e: &dyn std::fmt::Display| format!("port {port}: {e}");
    let socket = UdpSocket::bind(("0.0.0.0", port)).map_err(|e| in_use(&e))?;
    let server = tiny_http::Server::http(("0.0.0.0", port)).map_err(|e| in_use(&e))?;
    let file = state_dir()?.join("settings");
    let settings = Settings::load(&file, hostname());
    let app = App {
        port,
        file,
        jitter: Jitter::new(settings.buffer_ms),
        settings: Mutex::new(settings),
        unsaved: AtomicBool::new(false),
        running: AtomicBool::new(true),
        muted: AtomicBool::new(false),
        speaker_works: AtomicBool::new(true),
        effects: effects::Settings::new(),
        mdns: ServiceDaemon::new()?,
        service: format!("_{service}._udp.local."),
        announced: Mutex::new(None),
    };
    // Lives until the process ends, like the threads using it.
    let (app, server): (&'static App, &'static _) = (Box::leak(Box::new(app)), Box::leak(Box::new(server)));
    app.apply();
    app.announce();
    println!("open http://{}:{port} or http://{}.local:{port}", app.address().map_or("localhost".into(), |ip| ip.to_string()), hostname());

    thread::spawn(move || receive(app, &socket));
    thread::spawn(|| speaker::play(app));
    for _ in 0..4 {
        thread::spawn(|| web::serve(app, server));
    }
    // Not at every change: moving a slider makes many, and memory cards wear out.
    thread::spawn(|| {
        loop {
            thread::sleep(Duration::from_secs(2));
            app.save();
        }
    });

    let mut signal = 0;
    // SAFETY: waits for one of the signals blocked above.
    unsafe { libc::sigwait(&signals, &mut signal) };
    app.running.store(false, Relaxed);
    app.announce(); // takes it out of the PC's tray menu
    app.save();
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("wifi-audio-receiver: {e}");
        std::process::exit(1);
    }
}
