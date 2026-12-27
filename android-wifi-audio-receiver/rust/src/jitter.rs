//! Jitter buffer. A ring indexed by RTP timestamp: reordered packets land in
//! the right place by themselves and lost ones read back as silence.
//! Lock-free, because the audio callback must never wait on the network thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::*};
use std::time::{Duration, Instant};

pub const RATE: i32 = 48_000;
const RING: usize = 1 << 16; // frames, 1.4 s. Power of two so timestamps can wrap.
const SOURCE_TIMEOUT: Duration = Duration::from_millis(500);
const DRIFT_MARGIN: f32 = 480.0; // frames, 10 ms

pub type Frame = [i16; 2];

pub struct Jitter {
    ring: Box<[AtomicU32]>, // one stereo frame per slot
    write: AtomicU32,       // timestamp just past the newest frame
    read: AtomicU32,        // timestamp of the next frame to play
    resync: AtomicBool,     // new stream: `read` is meaningless until the player jumps
    target: AtomicI32,      // frames to keep buffered
    pub packets: AtomicU32,
    pub lost: AtomicU32,
    pub late: AtomicU32,
    pub underruns: AtomicU32, // includes the sender simply pausing
    pub playing: AtomicBool,  // audio is coming out right now
}

impl Jitter {
    pub fn new(buffer_ms: i32) -> Arc<Self> {
        let j = Jitter {
            ring: (0..RING).map(|_| AtomicU32::new(0)).collect(),
            write: AtomicU32::new(0),
            read: AtomicU32::new(0),
            resync: AtomicBool::new(false),
            target: AtomicI32::new(0),
            packets: AtomicU32::new(0),
            lost: AtomicU32::new(0),
            late: AtomicU32::new(0),
            underruns: AtomicU32::new(0),
            playing: AtomicBool::new(false),
        };
        j.set_buffer_ms(buffer_ms);
        Arc::new(j)
    }

    /// Calibration knob: higher survives worse wifi, lower means less delay.
    pub fn set_buffer_ms(&self, ms: i32) {
        self.target.store(ms.clamp(10, 300) * RATE / 1000, Relaxed);
    }

    pub fn buffered_ms(&self) -> i32 {
        let fill = self.write.load(Relaxed).wrapping_sub(self.read.load(Relaxed)) as i32;
        fill.max(0) * 1000 / RATE
    }

    fn slot(&self, ts: u32) -> &AtomicU32 {
        &self.ring[ts as usize % RING]
    }
}

/// Network thread side.
pub struct Receiver {
    jitter: Arc<Jitter>,
    ssrc: Option<u32>,
    seen: Instant,
    next_seq: u16,
}

impl Receiver {
    pub fn new(jitter: Arc<Jitter>) -> Self {
        Receiver { jitter, ssrc: None, seen: Instant::now(), next_seq: 0 }
    }

    /// Anything on the network can reach this, so malformed input is dropped here.
    pub fn push(&mut self, packet: &[u8], now: Instant) {
        let Some((header, pcm)) = packet.split_first_chunk::<12>() else { return };
        // RTP v2 without padding, extension or CSRCs; payload type 96; whole frames.
        if header[0] != 0x80 || header[1] & 0x7f != 96 || pcm.is_empty() || pcm.len() % 4 != 0 {
            return;
        }
        let seq = u16::from_be_bytes([header[2], header[3]]);
        let ts = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let ssrc = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
        let end = ts.wrapping_add(pcm.len() as u32 / 4);

        let new_source = self.ssrc != Some(ssrc);
        if new_source && self.ssrc.is_some() && now.duration_since(self.seen) < SOURCE_TIMEOUT {
            return; // another sender is already playing
        }
        self.seen = now;

        let j = &*self.jitter;
        j.packets.fetch_add(1, Relaxed);
        let mut skip = 0; // frames at the start whose play time has passed
        if !j.resync.load(Acquire) {
            skip = (j.read.load(Relaxed).wrapping_sub(ts) as i32).max(0);
        }
        if new_source || skip > RATE {
            self.ssrc = Some(ssrc);
            self.next_seq = seq;
            skip = 0;
            j.ring.iter().for_each(|s| s.store(0, Relaxed));
            j.write.store(end, Release);
            j.resync.store(true, Release);
        }

        let ahead = seq.wrapping_sub(self.next_seq) as i16;
        if ahead >= 0 {
            j.lost.fetch_add(ahead as u32, Relaxed);
            self.next_seq = seq.wrapping_add(1);
        }
        if skip as usize >= pcm.len() / 4 {
            j.late.fetch_add(1, Relaxed);
            return;
        }
        if ahead < 0 {
            // Out of order but in time: it was counted lost, take that back.
            j.lost.store(j.lost.load(Relaxed).saturating_sub(1), Relaxed);
        }

        for (i, b) in pcm.chunks_exact(4).enumerate().skip(skip as usize) {
            let [l0, l1] = i16::from_be_bytes([b[0], b[1]]).to_ne_bytes();
            let [r0, r1] = i16::from_be_bytes([b[2], b[3]]).to_ne_bytes();
            j.slot(ts.wrapping_add(i as u32)).store(u32::from_ne_bytes([l0, l1, r0, r1]), Relaxed);
        }
        if end.wrapping_sub(j.write.load(Relaxed)) as i32 > 0 {
            j.write.store(end, Release);
        }
    }
}

/// Audio callback side. No locks, no allocation.
pub struct Player {
    jitter: Arc<Jitter>,
    target: i32,
    average: f32, // smoothed fill level, for clock drift
    tick: u32,
    starved: bool,
}

impl Player {
    pub fn new(jitter: Arc<Jitter>) -> Self {
        Player { jitter, target: 0, average: 0.0, tick: 0, starved: true }
    }

    // ponytail: a lost packet plays as silence and may click; add concealment if real wifi needs it
    pub fn pull(&mut self, out: &mut [Frame]) {
        let j = &*self.jitter;
        let resync = j.resync.load(Acquire); // before `write`, see push()
        let write = j.write.load(Acquire);
        let mut read = j.read.load(Relaxed);
        let target = j.target.load(Relaxed);
        let mut fill = write.wrapping_sub(read) as i32;

        let too_full = fill > 2 * target + RATE / 10;
        if resync || too_full || target != self.target || (self.starved && fill > 0) {
            let to = write.wrapping_sub(target as u32);
            if !resync {
                // Wipe what we jump over, or it would replay when the ring comes round.
                let skipped = (to.wrapping_sub(read) as i32).clamp(0, RING as i32);
                (0..skipped as u32).for_each(|i| j.slot(read.wrapping_add(i)).store(0, Relaxed));
            }
            read = to;
            fill = target;
            self.target = target;
            self.average = target as f32;
            self.starved = fill <= 0;
        }

        let n = out.len().min(fill.max(0) as usize);
        for (i, frame) in out[..n].iter_mut().enumerate() {
            let [l0, l1, r0, r1] = j.slot(read.wrapping_add(i as u32)).swap(0, Relaxed).to_ne_bytes();
            *frame = [i16::from_ne_bytes([l0, l1]), i16::from_ne_bytes([r0, r1])];
        }
        out[n..].fill([0, 0]);
        read = read.wrapping_add(n as u32);

        if n < out.len() {
            if !self.starved {
                j.underruns.fetch_add(1, Relaxed);
            }
            self.starved = true;
        } else {
            // The PC and phone clocks never agree exactly. Skip or stall one frame
            // now and then so the buffer neither fills up nor runs dry.
            self.average += (fill as f32 - self.average) / 256.0;
            self.tick = self.tick.wrapping_add(1);
            if self.tick % 8 == 0 {
                let error = self.average - target as f32;
                if error > DRIFT_MARGIN && fill as usize > n {
                    j.slot(read).store(0, Relaxed);
                    read = read.wrapping_add(1);
                } else if error < -DRIFT_MARGIN && n > 0 {
                    read = read.wrapping_sub(1);
                    let [[l0, l1], [r0, r1]] = out[n - 1].map(i16::to_ne_bytes);
                    j.slot(read).store(u32::from_ne_bytes([l0, l1, r0, r1]), Relaxed);
                }
            }
        }
        j.playing.store(!self.starved, Relaxed);
        j.read.store(read, Relaxed);
        if resync {
            j.resync.store(false, Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 240; // frames per packet and per callback

    /// Packet `k` of a stream whose samples count up, so order is checkable.
    fn packet(k: u32, ssrc: u32) -> Vec<u8> {
        let ts = (k * N as u32).wrapping_add(u32::MAX - 5000); // crosses the wrap
        let seq = (k as u16).wrapping_add(65_530);
        let mut p = vec![0x80, 96];
        p.extend(seq.to_be_bytes());
        p.extend(ts.to_be_bytes());
        p.extend(ssrc.to_be_bytes());
        for i in 0..N as u32 {
            p.extend((sample(k * N as u32 + i)).to_be_bytes());
            p.extend((-sample(k * N as u32 + i)).to_be_bytes());
        }
        p
    }

    fn sample(i: u32) -> i16 {
        (i % 30_000) as i16 + 1 // never 0, so silence is recognisable
    }

    fn setup(ms: i32) -> (Arc<Jitter>, Receiver, Player) {
        let j = Jitter::new(ms);
        (j.clone(), Receiver::new(j.clone()), Player::new(j))
    }

    fn pull(p: &mut Player) -> Vec<Frame> {
        let mut out = vec![[7, 7]; N];
        p.pull(&mut out);
        out
    }

    /// Sends the packets in `order`, one per callback, returns non-silent left samples.
    fn play(order: &[u32]) -> (Arc<Jitter>, Vec<i16>) {
        let (j, mut rx, mut player) = setup(50);
        let mut heard = Vec::new();
        for &k in order {
            rx.push(&packet(k, 1), Instant::now());
            heard.extend(pull(&mut player));
        }
        for _ in 0..12 {
            heard.extend(pull(&mut player));
        }
        assert!(heard.iter().all(|f| f[0] == -f[1]), "channels mixed up");
        (j, heard.iter().map(|f| f[0]).filter(|&s| s != 0).collect())
    }

    #[test]
    fn plays_everything_in_order_across_wraparound() {
        let (j, heard) = play(&(0..100).collect::<Vec<_>>());
        assert_eq!(heard, (0..100 * N as u32).map(sample).collect::<Vec<_>>());
        assert_eq!((j.lost.load(Relaxed), j.late.load(Relaxed)), (0, 0));
    }

    #[test]
    fn reordered_is_fixed_and_lost_is_silent() {
        let (j, heard) = play(&[0, 1, 3, 2, 4, 6, 7, 8]); // 5 never arrives
        let want: Vec<_> = (0..9 * N as u32).filter(|i| i / N as u32 != 5).map(sample).collect();
        assert_eq!(heard, want);
        assert_eq!((j.lost.load(Relaxed), j.late.load(Relaxed)), (1, 0));
    }

    #[test]
    fn late_packet_never_replays() {
        let (j, mut rx, mut player) = setup(10);
        for k in (0..20).filter(|&k| k != 3) {
            rx.push(&packet(k, 1), Instant::now());
            pull(&mut player);
        }
        rx.push(&packet(3, 1), Instant::now());
        assert_eq!(j.late.load(Relaxed), 1);
        assert!(j.ring[packet_slot(3)].load(Relaxed) == 0, "stale audio left in ring");
    }

    fn packet_slot(k: u32) -> usize {
        (k * N as u32).wrapping_add(u32::MAX - 5000) as usize % RING
    }

    #[test]
    fn recovers_after_pause_and_ignores_second_sender() {
        let (j, mut rx, mut player) = setup(20);
        let t = Instant::now();
        rx.push(&packet(0, 1), t);
        (0..50).for_each(|_| drop(pull(&mut player)));
        assert_eq!(j.underruns.load(Relaxed), 1);

        rx.push(&packet(900, 2), t + Duration::from_millis(100)); // intruder
        assert_eq!(j.packets.load(Relaxed), 1);
        rx.push(&packet(1, 1), t + Duration::from_millis(100));
        let heard: Vec<_> = (0..6).flat_map(|_| pull(&mut player)).filter(|f| f[0] != 0).collect();
        assert_eq!(heard.len(), N, "audio after a pause must play");

        rx.push(&packet(900, 2), t + Duration::from_secs(2)); // first sender gone
        let heard: Vec<_> = (0..6).flat_map(|_| pull(&mut player)).filter(|f| f[0] != 0).collect();
        assert_eq!(heard[0][0], sample(900 * N as u32));
    }

    #[test]
    fn clock_drift_is_absorbed() {
        for ppm in [-300i64, 300] {
            let (j, mut rx, mut player) = setup(60);
            let mut sent = 0;
            for call in 0..60_000i64 {
                // 5 minutes: sender runs `ppm` faster than the player
                while (sent as i64) * 1_000_000 <= call * (1_000_000 + ppm) {
                    rx.push(&packet(sent, 1), Instant::now());
                    sent += 1;
                }
                pull(&mut player);
            }
            let ms = j.buffered_ms();
            assert_eq!(j.underruns.load(Relaxed), 0, "{ppm} ppm ran dry");
            assert!((40..=80).contains(&ms), "{ppm} ppm: buffer at {ms} ms");
        }
    }

    #[test]
    fn garbage_is_ignored() {
        let (j, mut rx, _) = setup(60);
        let good = packet(0, 1);
        let mut wrong_type = good.clone();
        wrong_type[1] = 10;
        let mut extension = good.clone();
        extension[0] = 0x90;
        for bad in [&[][..], &good[..11], &good[..12], &good[..15], &wrong_type, &extension] {
            rx.push(bad, Instant::now());
        }
        assert_eq!(j.packets.load(Relaxed), 0);
    }
}
