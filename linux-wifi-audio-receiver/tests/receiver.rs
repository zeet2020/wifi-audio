//! Runs the real program, with a stand-in for `aplay` that keeps what would be heard.
//! RECEIVER="qemu-arm target/arm-.../wifi-audio-receiver" tests another build.

use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::LazyLock;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Different in each run, so that several builds can be tested at once.
static PORT: LazyLock<u16> = LazyLock::new(|| 20_000 + (std::process::id() % 10_000) as u16);
const LEFT: i16 = 8000;
const RIGHT: i16 = 4000;

struct Receiver {
    process: Child,
    dir: PathBuf,
}

impl Receiver {
    fn start(dir: &PathBuf) -> Self {
        let command = std::env::var("RECEIVER").unwrap_or(env!("CARGO_BIN_EXE_wifi-audio-receiver").into());
        let mut words = command.split_whitespace();
        let process = Command::new(words.next().unwrap())
            .args(words)
            .env("PATH", format!("{}:{}", dir.display(), std::env::var("PATH").unwrap()))
            .env("STATE_DIRECTORY", dir)
            .env("WIFI_AUDIO_PORT", PORT.to_string())
            .env("WIFI_AUDIO_NAME", format!("wa-{}", *PORT))
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect(("127.0.0.1", *PORT)).is_err() {
            assert!(Instant::now() < end, "did not start");
            sleep(Duration::from_millis(50));
        }
        Receiver { process, dir: dir.clone() }
    }

    fn quit(mut self) {
        // SAFETY: our own child, not yet waited for.
        unsafe { libc::kill(self.process.id() as i32, libc::SIGTERM) };
        assert!(self.process.wait().unwrap().success());
    }

    /// The loudest left and right samples of the last 0.2 s heard.
    fn heard(&self) -> (i16, i16) {
        let sound = std::fs::read(self.dir.join("heard")).unwrap_or_default();
        let start = (sound.len().saturating_sub(38_400)) / 4 * 4;
        let peak = |offset| sound[start..].chunks_exact(4).map(|f| i16::from_le_bytes([f[offset], f[offset + 1]]).abs()).max();
        (peak(0).unwrap_or(0), peak(2).unwrap_or(0))
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn http(request: &str, headers: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", *PORT)).unwrap();
    write!(stream, "{request} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

fn set(change: &str) {
    let answer = http("POST /set", "X-WiFi-Audio: 1\r\n", change);
    assert!(answer.starts_with("HTTP/1.1 200"), "{change}: {answer}");
}

fn state(part: &str) -> bool {
    http("GET /state", "", "").contains(part)
}

/// Sends a square wave at the speed of real sound, like the driver does.
struct Sender {
    socket: UdpSocket,
    sequence: u16,
}

impl Sender {
    fn play(&mut self, ms: u32) {
        let start = Instant::now();
        for packet in 0..ms / 5 {
            let mut data = vec![0x80, 96];
            data.extend(self.sequence.to_be_bytes());
            data.extend((self.sequence as u32 * 240).to_be_bytes());
            data.extend(7u32.to_be_bytes());
            for i in 0..240 {
                let sign = if i / 24 % 2 == 0 { 1 } else { -1 }; // 1000 Hz
                data.extend((LEFT * sign).to_be_bytes());
                data.extend((RIGHT * sign).to_be_bytes());
            }
            self.socket.send_to(&data, ("127.0.0.1", *PORT)).unwrap();
            self.sequence = self.sequence.wrapping_add(1);
            sleep((start + Duration::from_millis(5 * (packet as u64 + 1))).saturating_duration_since(Instant::now()));
        }
    }
}

#[test]
fn plays_and_obeys_the_page() {
    let dir = std::env::temp_dir().join(format!("wifi-audio-receiver-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let aplay = dir.join("aplay");
    // Takes 10 ms of sound every 10 ms, like a sound card.
    std::fs::write(&aplay, format!(
        "#!/usr/bin/python3 -I\nimport sys, time\nif '-l' in sys.argv: print('card 1: Box [USB \"Box\"], device 0: Audio [Audio]'); sys.exit()\n\
         out = open('{}/heard', 'ab', 0); next = time.monotonic()\nwhile data := sys.stdin.buffer.read(1920):\n    out.write(data); next += .01; time.sleep(max(0, next - time.monotonic()))\n",
        dir.display()
    )).unwrap();
    std::fs::set_permissions(&aplay, std::fs::Permissions::from_mode(0o755)).unwrap();

    let receiver = Receiver::start(&dir);
    let mdns = mdns_sd::ServiceDaemon::new().unwrap();
    let found = mdns.browse(&format!("_wa-{}._udp.local.", *PORT)).unwrap();
    let next = |what: &str| {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            match found.recv_deadline(end).unwrap_or_else(|_| panic!("no {what} on the network")) {
                mdns_sd::ServiceEvent::ServiceResolved(s) if what == "receiver" => return (s.get_fullname().to_string(), s.get_port()),
                mdns_sd::ServiceEvent::ServiceRemoved(_, name) if what == "goodbye" => return (name, 0),
                _ => {}
            }
        }
    };
    assert_eq!(next("receiver").1, *PORT);

    let mut sender = Sender { socket: UdpSocket::bind("127.0.0.1:0").unwrap(), sequence: 65_500 };
    sender.play(800);
    assert_eq!(receiver.heard(), (LEFT, RIGHT));
    assert!(state("\"playing\":true") && state("\"lost\":0,\"late\":0"), "{}", http("GET /state", "", ""));
    set("channel=2");
    sender.play(500);
    assert_eq!(receiver.heard(), (RIGHT, RIGHT));
    set("channel=0");
    set("volume=50");
    sender.play(500);
    assert_eq!(receiver.heard(), (LEFT / 8, RIGHT / 8));
    set("muted=1");
    sender.play(500);
    assert_eq!(receiver.heard(), (0, 0));
    set("muted=0");

    // Other web sites cannot send the header. Nonsense changes nothing.
    assert!(http("POST /set", "", "volume=1").starts_with("HTTP/1.1 403"));
    for bad in ["volume=101", "speaker=file:/tmp/x", "x", "", &"name=".repeat(500)] {
        assert!(http("POST /set", "X-WiFi-Audio: 1\r\n", bad).starts_with("HTTP/1.1 400"), "{bad}");
    }
    assert!(http("GET /../settings", "", "").starts_with("HTTP/1.1 404"));
    assert!(state("\"volume\":50"));

    set("running=0");
    next("goodbye");
    sender.play(300);
    assert!(state("\"running\":false,\"playing\":false"));
    set("name=Küche \"2\"");
    set("running=1");
    assert!(next("receiver").0.starts_with("Küche"));
    set("volume=100");
    sender.play(800);
    assert_eq!(receiver.heard(), (LEFT, RIGHT));

    set("eq=6,4,0,0,0");
    receiver.quit();
    next("goodbye");
    let receiver = Receiver::start(&dir);
    assert!(state("\"name\":\"Küche \\\"2\\\"\"") && state("\"eq\":[6, 4, 0, 0, 0]"), "{}", http("GET /state", "", ""));
    receiver.quit();
    std::fs::remove_dir_all(dir).unwrap();
}
