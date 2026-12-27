//! AAudio output, UDP thread, and the functions called from Native.java.

use crate::effects::{BANDS_HZ, Effects, Settings};
use crate::jitter::{Frame, Jitter, Player, RATE, Receiver};
use ndk::audio::{
    AudioCallbackResult, AudioDirection, AudioFormat, AudioPerformanceMode,
    AudioSharingMode, AudioStream, AudioStreamBuilder,
};
use std::ffi::c_void;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct Engine {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    jitter: Arc<Jitter>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static SETTINGS: Settings = Settings::new();

fn open_output(jitter: &Arc<Jitter>, dead: &Arc<AtomicBool>) -> ndk::audio::Result<AudioStream> {
    let mut player = Player::new(jitter.clone());
    let mut effects = Effects::new();
    let dead = dead.clone();
    let stream = AudioStreamBuilder::new()?
        .direction(AudioDirection::Output)
        .sharing_mode(AudioSharingMode::Shared)
        .performance_mode(AudioPerformanceMode::LowLatency)
        .sample_rate(RATE)
        .channel_count(2)
        .format(AudioFormat::PCM_I16)
        .data_callback(Box::new(move |_, data: *mut c_void, frames| {
            // SAFETY: AAudio hands us `frames` writable stereo i16 frames.
            let out = unsafe { std::slice::from_raw_parts_mut(data as *mut Frame, frames as usize) };
            player.pull(out); // also while muted, so unmuting is instant
            effects.process(&SETTINGS, out);
            AudioCallbackResult::Continue
        }))
        // Headphones plugged in or out: the stream is dead and must be reopened,
        // which is not allowed from inside this callback.
        .error_callback(Box::new(move |_, _| dead.store(true, Relaxed)))
        .open_stream()?;
    stream.request_start()?;
    Ok(stream)
}

fn run(socket: UdpSocket, jitter: Arc<Jitter>, stop: Arc<AtomicBool>, ready: mpsc::Sender<bool>) {
    let dead = Arc::new(AtomicBool::new(false));
    let mut output = open_output(&jitter, &dead).ok();
    let _ = ready.send(output.is_some());
    if output.is_none() {
        return;
    }
    let mut receiver = Receiver::new(jitter.clone());
    let mut buf = [0u8; 2048];
    while !stop.load(Relaxed) {
        match socket.recv(&mut buf) {
            Ok(n) => receiver.push(&buf[..n], Instant::now()),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => thread::sleep(Duration::from_millis(100)), // wifi switching
        }
        if dead.swap(false, Relaxed) {
            drop(output.take()); // close before opening the new one
            output = open_output(&jitter, &dead).ok();
            dead.store(output.is_none(), Relaxed); // failed: try again next round
        }
    }
}

/// Returns 0 on success, 1 if the port is taken, 2 if audio output failed.
#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_start(_: *mut c_void, _: *mut c_void, port: i32, buffer_ms: i32) -> i32 {
    let mut engine = ENGINE.lock().unwrap();
    if engine.is_some() {
        return 0;
    }
    let Ok(socket) = UdpSocket::bind(("0.0.0.0", port as u16)) else { return 1 };
    if socket.set_read_timeout(Some(Duration::from_millis(200))).is_err() {
        return 1;
    }
    let jitter = Jitter::new(buffer_ms);
    let stop = Arc::new(AtomicBool::new(false));
    let (ready, is_ready) = mpsc::channel();
    let thread = thread::spawn({
        let (jitter, stop) = (jitter.clone(), stop.clone());
        move || run(socket, jitter, stop, ready)
    });
    if is_ready.recv() != Ok(true) {
        return 2;
    }
    *engine = Some(Engine { stop, thread, jitter });
    0
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_stop(_: *mut c_void, _: *mut c_void) {
    if let Some(e) = ENGINE.lock().unwrap().take() {
        e.stop.store(true, Relaxed);
        let _ = e.thread.join();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_setBufferMs(_: *mut c_void, _: *mut c_void, ms: i32) {
    if let Some(e) = &*ENGINE.lock().unwrap() {
        e.jitter.set_buffer_ms(ms);
    }
}

/// 0 stereo, 1 left on both sides, 2 right on both sides.
#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_setChannel(_: *mut c_void, _: *mut c_void, channel: i32) {
    SETTINGS.set_channel(channel);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_setMuted(_: *mut c_void, _: *mut c_void, muted: u8) {
    SETTINGS.set_muted(muted != 0);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_setEq(_: *mut c_void, _: *mut c_void, band: i32, db: i32) {
    SETTINGS.set_eq(band as usize, db);
}

/// Centre of an equalizer band, 0 past the last one.
#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_eqHz(_: *mut c_void, _: *mut c_void, band: i32) -> i32 {
    BANDS_HZ.get(band as usize).copied().unwrap_or(0)
}

/// 0 packets, 1 lost, 2 late, 3 underruns, 4 buffered ms, 5 playing (0 or 1). -1 when stopped.
#[unsafe(no_mangle)]
extern "system" fn Java_com_wifiaudio_receiver_Native_stat(_: *mut c_void, _: *mut c_void, which: i32) -> i32 {
    let engine = ENGINE.lock().unwrap();
    let Some(Engine { jitter: j, .. }) = &*engine else { return -1 };
    match which {
        0 => j.packets.load(Relaxed) as i32,
        1 => j.lost.load(Relaxed) as i32,
        2 => j.late.load(Relaxed) as i32,
        3 => j.underruns.load(Relaxed) as i32,
        5 => j.playing.load(Relaxed) as i32,
        _ => j.buffered_ms(),
    }
}
