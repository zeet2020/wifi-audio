//! Plays a 440 Hz tone into the device and checks it comes out as clean RTP.
//! Needs a network and a running PipeWire session, or with TEST_PULSE=1 a PulseAudio
//! server that PULSE_SERVER points to. Silent: never touches the speakers.

use mdns_sd::{ServiceDaemon, ServiceInfo};
use std::io::Write;
use std::net::UdpSocket;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const RATE: usize = 48_000;

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `ticked`: receivers chosen in the tray menu earlier.
fn driver(args: &[&str], ticked: &str) -> Kill {
    let state = format!("{}/state", env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(format!("{state}/{}", name())).unwrap();
    std::fs::write(format!("{state}/{}/receivers", name()), ticked).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_wifi-audio"));
    command.args(args).env("WIFI_AUDIO_NAME", name()).env("XDG_STATE_HOME", state);
    command.env("DBUS_SESSION_BUS_ADDRESS", "disabled:"); // no tray icon while testing
    Kill(command.spawn().unwrap())
}

fn pulse() -> bool {
    std::env::var_os("TEST_PULSE").is_some()
}

/// Not the real name, so tests and the real driver never see each other.
fn name() -> &'static str {
    if pulse() { "wa-test-pulse" } else { "wa-test" }
}

/// Waits until the mixer does (or does not) list the device.
fn wait_listed(node: &str, want: bool) {
    for _ in 0..80 {
        let (tool, args) = if pulse() { ("pactl", ["list", "sinks"]) } else { ("pw-cli", ["ls", "Node"]) };
        let out = Command::new(tool).args(args).output().unwrap().stdout;
        // `Name: x` or `node.name = "x"`
        let names = |line: &str| line.split_whitespace().last().is_some_and(|w| w.trim_matches('"') == node);
        if String::from_utf8_lossy(&out).lines().any(names) == want {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{node}: expected listed={want}");
}

#[test]
fn fixed_address() {
    // Constant ports and names: the session manager stores a volume for each device it sees.
    let rx = UdpSocket::bind(("127.0.0.1", if pulse() { 47_999 } else { 47_998 })).unwrap();
    let dest = rx.local_addr().unwrap();
    let mut driver = driver(&[&dest.to_string()], "");
    let node = format!("wifi-audio.127.0.0.1.{}", dest.port());
    let _player = play_tone(&node);
    hear_tone(&rx);

    // What `systemctl stop` does. The device must not stay behind.
    Command::new("kill").arg(driver.0.id().to_string()).status().unwrap();
    assert!(driver.0.wait().unwrap().success(), "clean exit");
    wait_listed(&node, false);
}

#[test]
fn ticked_receivers_share_one_device() {
    let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
    probe.connect("192.0.2.1:9").unwrap(); // sends nothing, only picks our LAN address
    let ip = probe.local_addr().unwrap().ip();
    let mdns = ServiceDaemon::new().unwrap();
    let announce = |label: &str| {
        let rx = UdpSocket::bind((ip, 0)).unwrap();
        let port = rx.local_addr().unwrap().port();
        let host = format!("tone-test-{port}.local.");
        let service = ServiceInfo::new(&format!("_{}._udp.local.", name()), label, &host, ip, port, None).unwrap();
        let fullname = service.get_fullname().to_string();
        mdns.register(service).unwrap();
        (rx, fullname)
    };

    let mut driver = driver(&[], "Phone.One\nPhone Two\n");
    std::thread::sleep(Duration::from_millis(300));
    let second = Command::new(env!("CARGO_BIN_EXE_wifi-audio")).env("WIFI_AUDIO_NAME", name()).status().unwrap();
    assert_eq!(second.code(), Some(1), "a second driver must refuse to run");

    let (stranger, _) = announce("Stranger");
    std::thread::sleep(Duration::from_secs(1));
    wait_listed(name(), false); // nobody ticked is here yet
    let (one, one_name) = announce("Phone.One");
    let (two, two_name) = announce("Phone Two");

    let player = play_tone(name());
    std::thread::scope(|s| [&one, &two].map(|rx| s.spawn(move || hear_tone(rx))).map(|t| t.join().unwrap()));
    stranger.set_nonblocking(true).unwrap();
    assert!(stranger.recv(&mut [0; 2048]).is_err(), "sound sent to a receiver nobody ticked");
    drop(player);

    // One leaves: the other keeps playing. Both gone: the device goes too.
    let _ = mdns.unregister(&one_name).unwrap().recv();
    std::thread::sleep(Duration::from_millis(500));
    let _player = play_tone(name());
    hear_tone(&two);
    let _ = mdns.unregister(&two_name).unwrap().recv();
    wait_listed(name(), false);
    assert!(driver.0.try_wait().unwrap().is_none(), "driver must outlive its receivers");
}

fn play_tone(node: &str) -> Kill {
    wait_listed(node, true);
    std::thread::sleep(Duration::from_millis(500)); // let the session manager set up ports

    // Left 440 Hz, right silent, so swapped channels or byte order also fail.
    let tone: Vec<u8> = (0..RATE * 3)
        .flat_map(|i| {
            let s = (i as f64 * 440.0 * std::f64::consts::TAU / RATE as f64).sin() * 12000.0;
            [(s as i16).to_le_bytes(), [0, 0]].concat()
        })
        .collect();
    let mut command = if pulse() {
        let mut c = Command::new("pacat");
        c.args(["-p", "--raw", "--format=s16le", "--rate=48000", "--channels=2", &format!("--device={node}")]);
        c
    } else {
        let mut c = Command::new("pw-cat");
        c.args(["-p", "--raw", "--format", "s16", "--rate", "48000", "--channels", "2", "--target", node, "-"]);
        c
    };
    let mut player = Kill(command.stdin(Stdio::piped()).spawn().unwrap());
    let mut stdin = player.0.stdin.take().unwrap();
    std::thread::spawn(move || stdin.write_all(&tone));
    player
}

fn hear_tone(rx: &UdpSocket) {
    rx.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    // PulseAudio sends silence from the start; skip what piled up before we read.
    rx.set_nonblocking(true).unwrap();
    while rx.recv(&mut [0; 2048]).is_ok() {}
    rx.set_nonblocking(false).unwrap();

    let (mut left, mut last) = (Vec::new(), None::<(u16, u32)>);
    let mut buf = [0u8; 2048];
    while left.len() < RATE {
        let n = rx.recv(&mut buf).expect("no RTP received");
        assert_eq!(buf[..2], [0x80, 96], "RTP header");
        let seq = u16::from_be_bytes([buf[2], buf[3]]);
        let ts = u32::from_be_bytes(buf[4..8].try_into().unwrap());
        if let Some((want_seq, want_ts)) = last {
            assert_eq!((seq, ts), (want_seq, want_ts), "gap in stream");
        }
        let pcm = &buf[12..n];
        last = Some((seq.wrapping_add(1), ts.wrapping_add(pcm.len() as u32 / 4)));
        for f in pcm.chunks_exact(4) {
            assert_eq!(f[2..], [0, 0], "right channel should be silent");
            let s = i16::from_be_bytes([f[0], f[1]]);
            if s != 0 || !left.is_empty() {
                left.push(s);
            }
        }
    }
    let peak = *left.iter().max().unwrap();
    let hz = left.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() * RATE / left.len();
    println!("peak={peak} freq={hz}Hz");
    assert!((435..=445).contains(&hz), "freq {hz}");
    assert!((11000..=12100).contains(&peak), "peak {peak}");
}
