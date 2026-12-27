//! Which receivers play, and the RTP stream to each of them.
//! Nothing here depends on the platform.

use mdns_sd::{ServiceDaemon, ServiceEvent, instance_name_unescaped};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::hash::{BuildHasher, RandomState};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
pub const FRAME_BYTES: usize = 4; // 2 channels * 16 bit
const MAX_PAYLOAD: usize = 360 * FRAME_BYTES; // 7.5 ms, fits a 1500 byte MTU
const PAYLOAD_TYPE: u8 = 96; // dynamic, must match wifi-audio.sdp

/// One stream of audio to one receiver.
pub struct Rtp {
    socket: UdpSocket,
    dest: SocketAddr,
    seq: u16,
    timestamp: u32,
    ssrc: u32,
}

impl Rtp {
    fn new(dest: SocketAddr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(if dest.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
        socket.set_nonblocking(true)?; // send() may run on a realtime thread
        // RFC 3550: these three start at random values.
        let r = RandomState::new().hash_one(0);
        let ssrc = RandomState::new().hash_one(1) as u32;
        Ok(Rtp { socket, dest, seq: r as u16, timestamp: (r >> 32) as u32, ssrc })
    }

    /// `pcm` is big endian 16 bit stereo, whole frames.
    fn send(&mut self, pcm: &[u8]) {
        // ponytail: allocates per packet on the RT thread; reuse a buffer if xruns show up
        for chunk in pcm.chunks(MAX_PAYLOAD) {
            let mut p = Vec::with_capacity(12 + chunk.len());
            p.extend([0x80, PAYLOAD_TYPE]);
            p.extend(self.seq.to_be_bytes());
            p.extend(self.timestamp.to_be_bytes());
            p.extend(self.ssrc.to_be_bytes());
            p.extend(chunk);
            self.seq = self.seq.wrapping_add(1);
            self.timestamp = self.timestamp.wrapping_add((chunk.len() / FRAME_BYTES) as u32);
            // Late audio is useless, so failed sends are dropped, not retried.
            // seq still advances, which lets the receiver see the gap.
            let _ = self.socket.send_to(&p, self.dest);
        }
    }
}

/// The receivers playing right now. Shared with the audio thread, which can only
/// wait here for the moment it takes to add or remove one.
pub type Targets = Arc<Mutex<Vec<Rtp>>>;

pub fn send_to_all(targets: &Targets, pcm: &[u8]) {
    targets.lock().unwrap().iter_mut().for_each(|receiver| receiver.send(pcm));
}

pub enum Event {
    Discovery(ServiceEvent),
    /// Tick or untick the receiver with this name.
    Toggle(String),
    Quit,
}

pub struct Receiver {
    pub name: String,
    pub dest: SocketAddr,
}

/// `O` is the device in the mixer; dropping it removes the device. It exists only
/// while a ticked receiver is around, so that sound falls back to the speakers.
pub struct State<O> {
    node: String,
    label: String,
    pub online: BTreeMap<String, Receiver>, // by mDNS name
    /// Names. New receivers start unticked: anyone on the network can announce one.
    ticked: BTreeSet<String>,
    /// Where `ticked` is remembered.
    file: Option<PathBuf>,
    targets: Targets,
    output: Option<O>,
    /// Shows the name of every receiver, and whether it is ticked, in the tray menu.
    pub show: Box<dyn Fn(Vec<(String, bool)>)>,
}

impl<O> State<O> {
    pub fn new(node: &str, label: &str) -> Self {
        State {
            node: node.into(),
            label: label.into(),
            online: BTreeMap::new(),
            ticked: BTreeSet::new(),
            file: None,
            targets: Targets::default(),
            output: None,
            show: Box::new(|_| ()),
        }
    }

    pub fn remember_in(mut self, file: PathBuf) -> Self {
        let saved = std::fs::read_to_string(&file).unwrap_or_default();
        self.ticked = saved.lines().map(Into::into).collect();
        self.file = Some(file);
        self
    }

    /// `add` makes the mixer device from a node name and a label.
    /// Returns false when it is time to quit.
    pub fn handle(&mut self, event: Event, add: impl Fn(&str, &str, Targets) -> Result<O, Box<dyn Error>>) -> bool {
        match event {
            Event::Discovery(ServiceEvent::ServiceResolved(service)) => {
                let Some(ip) = service.get_addresses_v4().into_iter().min() else { return true };
                // The name comes from the network: keep it to one printable line.
                let name = instance_name_unescaped(&service.fullname).chars().filter(|c| !c.is_control()).collect();
                let dest = SocketAddr::from((ip, service.get_port()));
                self.online.insert(service.fullname.clone(), Receiver { name, dest });
            }
            Event::Discovery(ServiceEvent::ServiceRemoved(_, fullname)) => {
                self.online.remove(&fullname);
            }
            Event::Discovery(_) => return true,
            Event::Toggle(name) => {
                if !self.ticked.remove(&name) {
                    self.ticked.insert(name);
                }
                self.save();
            }
            Event::Quit => {
                self.output = None;
                return false;
            }
        }
        if let Err(e) = self.apply(add) {
            eprintln!("wifi-audio: {e}");
        }
        true
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let names: String = self.ticked.iter().map(|name| format!("{name}\n")).collect();
        let dir = file.parent().map_or(Ok(()), std::fs::create_dir_all);
        if let Err(e) = dir.and_then(|()| std::fs::write(file, names)) {
            eprintln!("wifi-audio: cannot save {}: {e}", file.display());
        }
    }

    fn apply(&mut self, add: impl Fn(&str, &str, Targets) -> Result<O, Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
        (self.show)(self.online.values().map(|r| (r.name.clone(), self.ticked.contains(&r.name))).collect());

        let ticked = self.online.values().filter(|r| self.ticked.contains(&r.name));
        let wanted: BTreeMap<SocketAddr, &str> = ticked.map(|r| (r.dest, r.name.as_str())).collect();
        self.targets.lock().unwrap().retain(|r| {
            let keep = wanted.contains_key(&r.dest);
            if !keep {
                println!("stopped {}", r.dest);
            }
            keep
        });
        for (dest, name) in &wanted {
            if !self.targets.lock().unwrap().iter().any(|r| r.dest == *dest) {
                let receiver = Rtp::new(*dest)?;
                self.targets.lock().unwrap().push(receiver);
                println!("streaming to {name} at {dest}");
            }
        }
        if wanted.is_empty() {
            self.output = None;
        } else if self.output.is_none() {
            self.output = Some(add(&self.node, &self.label, self.targets.clone())?);
        }
        Ok(())
    }
}

/// Reports receivers as they come and go. The Android app announces _wifi-audio._udp.
pub fn browse(name: &str, report: impl Fn(Event) + Send + 'static) -> Result<(), Box<dyn Error>> {
    let found = ServiceDaemon::new()?.browse(&format!("_{name}._udp.local."))?;
    println!("looking for receivers. Choose them in the tray menu.");
    std::thread::spawn(move || {
        found.iter().for_each(|event| report(Event::Discovery(event)));
        eprintln!("wifi-audio: discovery stopped");
        std::process::exit(1);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decisions, without sound: which receivers play, and when the device exists.
    #[test]
    fn ticking_controls_receivers_and_device() {
        let file = std::env::temp_dir().join(format!("wifi-audio-test-{}/receivers", std::process::id()));
        let new = || State::<()>::new("n", "l").remember_in(file.clone());
        let playing = |s: &State<()>| s.targets.lock().unwrap().iter().map(|r| r.dest.port()).collect::<Vec<_>>();
        let appear = |s: &mut State<()>, name: &str, port| {
            s.online.insert(name.into(), Receiver { name: name.into(), dest: ([127, 0, 0, 1], port).into() });
        };
        let toggle = |s: &mut State<()>, name: &str| s.handle(Event::Toggle(name.into()), |_, _, _| Ok(()));

        let mut s = new();
        appear(&mut s, "A", 1);
        appear(&mut s, "B", 2);
        s.apply(|_, _, _| Ok(())).unwrap();
        assert!(playing(&s).is_empty() && s.output.is_none(), "a new receiver must not get sound by itself");

        toggle(&mut s, "A");
        assert!(playing(&s) == [1] && s.output.is_some());
        toggle(&mut s, "B");
        assert_eq!(playing(&s), [1, 2]);

        // After a restart the choice is still there, and a changed address is followed.
        let mut s = new();
        appear(&mut s, "A", 1);
        s.apply(|_, _, _| Ok(())).unwrap();
        appear(&mut s, "A", 9);
        s.apply(|_, _, _| Ok(())).unwrap();
        assert_eq!(playing(&s), [9]);
        toggle(&mut s, "A");
        assert!(playing(&s).is_empty() && s.output.is_none(), "nobody left: back to the speakers");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
