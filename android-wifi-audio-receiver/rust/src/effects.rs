//! What the listener can change about the sound: channel, equalizer, mute.
//! Runs in the audio callback after the jitter buffer: no locks, no allocation.

use crate::jitter::{Frame, RATE};
use std::array::from_fn;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

pub const BANDS_HZ: [i32; 5] = [60, 230, 910, 3_600, 14_000];
const MAX_DB: i32 = 12;
const Q: f64 = 0.7; // each band is about two octaves wide, so neighbours just overlap
const DB_PER_FRAME: f64 = 0.005; // a slider jump of 12 dB fades in over 50 ms, without clicks
const MUTE_FRAMES: f32 = 240.0; // 5 ms fade

/// Written by the UI at any time, also while nothing plays.
pub struct Settings {
    channel: AtomicI32,
    muted: AtomicBool,
    eq_db: [AtomicI32; 5],
}

impl Settings {
    pub const fn new() -> Self {
        Settings { channel: AtomicI32::new(0), muted: AtomicBool::new(false), eq_db: [const { AtomicI32::new(0) }; 5] }
    }

    /// 0 stereo, 1 left on both sides, 2 right on both sides.
    pub fn set_channel(&self, channel: i32) {
        self.channel.store(channel, Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Relaxed);
    }

    pub fn set_eq(&self, band: usize, db: i32) {
        if let Some(gain) = self.eq_db.get(band) {
            gain.store(db.clamp(-MAX_DB, MAX_DB), Relaxed);
        }
    }
}

/// Peaking filter from the Audio EQ Cookbook (R. Bristow-Johnson).
#[derive(Clone, Copy, Default)]
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    memory: [[f64; 2]; 2], // per channel
}

impl Filter {
    fn tune(&mut self, hz: f64, db: f64) {
        let gain = 10f64.powf(db / 40.0);
        let (sin, cos) = (2.0 * PI * hz / RATE as f64).sin_cos();
        let alpha = sin / (2.0 * Q);
        let a0 = 1.0 + alpha / gain;
        self.b = [(1.0 + alpha * gain) / a0, -2.0 * cos / a0, (1.0 - alpha * gain) / a0];
        self.a = [-2.0 * cos / a0, (1.0 - alpha / gain) / a0];
    }

    fn run(&mut self, channel: usize, x: f64) -> f64 {
        let m = &mut self.memory[channel];
        let y = self.b[0] * x + m[0];
        m[0] = self.b[1] * x - self.a[0] * y + m[1];
        m[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Gain at `hz` as a factor.
    fn response(&self, hz: f64) -> f64 {
        let (sin, cos) = (2.0 * PI * hz / RATE as f64).sin_cos();
        let (cos2, sin2) = (2.0 * cos * cos - 1.0, 2.0 * sin * cos);
        let size = |c0: f64, c1: f64, c2: f64| (c0 + c1 * cos + c2 * cos2).hypot(c1 * sin + c2 * sin2);
        size(self.b[0], self.b[1], self.b[2]) / size(1.0, self.a[0], self.a[1])
    }
}

/// Audio callback side.
pub struct Effects {
    db: [f64; 5], // where the fade towards the wanted gains is now
    filters: [Filter; 5],
    headroom: f64,
    volume: f32, // 0 muted, 1 not
}

impl Effects {
    pub fn new() -> Self {
        Effects { db: [0.0; 5], filters: Default::default(), headroom: 1.0, volume: 1.0 }
    }

    pub fn process(&mut self, settings: &Settings, out: &mut [Frame]) {
        match settings.channel.load(Relaxed) {
            1 => out.iter_mut().for_each(|f| f[1] = f[0]),
            2 => out.iter_mut().for_each(|f| f[0] = f[1]),
            _ => {}
        }
        self.equalize(from_fn(|i| settings.eq_db[i].load(Relaxed) as f64), out);
        self.mute(settings.muted.load(Relaxed), out);
    }

    fn equalize(&mut self, wanted: [f64; 5], out: &mut [Frame]) {
        if self.db != wanted {
            let step = out.len() as f64 * DB_PER_FRAME;
            for i in 0..5 {
                self.db[i] += (wanted[i] - self.db[i]).clamp(-step, step);
                self.filters[i].tune(BANDS_HZ[i] as f64, self.db[i]);
            }
            // Turn everything down by as much as the loudest boosted frequency goes up,
            // so boosting changes the balance instead of clipping. 20 Hz to 20 kHz.
            let peak = (0..=64)
                .map(|i| 20.0 * 1000f64.powf(i as f64 / 64.0))
                .map(|hz| self.filters.iter().map(|f| f.response(hz)).product())
                .fold(1.0, f64::max);
            self.headroom = 1.0 / peak;
        }
        if self.db == [0.0; 5] {
            self.filters.iter_mut().for_each(|f| f.memory = Default::default());
            return; // flat: samples stay untouched
        }
        for frame in out.iter_mut() {
            for (channel, sample) in frame.iter_mut().enumerate() {
                let x = *sample as f64 * self.headroom;
                // `as` saturates, so whatever still overshoots cannot wrap around.
                *sample = self.filters.iter_mut().fold(x, |x, f| f.run(channel, x)).round() as i16;
            }
        }
        // Decaying to ever smaller numbers during silence would slow some CPUs down.
        for value in self.filters.iter_mut().flat_map(|f| f.memory.iter_mut().flatten()) {
            if value.abs() < 1e-9 {
                *value = 0.0;
            }
        }
    }

    fn mute(&mut self, muted: bool, out: &mut [Frame]) {
        let target = if muted { 0.0 } else { 1.0 };
        if self.volume == 1.0 && !muted {
            return;
        }
        for frame in out {
            self.volume += (target - self.volume).clamp(-1.0 / MUTE_FRAMES, 1.0 / MUTE_FRAMES);
            *frame = frame.map(|s| (s as f32 * self.volume) as i16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 192; // frames per callback on a typical phone

    fn run(effects: &mut Effects, settings: &Settings, input: &[Frame]) -> Vec<Frame> {
        let mut out = input.to_vec();
        out.chunks_mut(N).for_each(|c| effects.process(settings, c));
        out
    }

    fn sine(hz: f64, amplitude: f64) -> Vec<Frame> {
        let sample = |i| ((2.0 * PI * hz * i as f64 / RATE as f64).sin() * amplitude) as i16;
        (0..RATE).map(|i| [sample(i); 2]).collect()
    }

    /// Loudness change in dB, after the filters have settled.
    fn change(input: &[Frame], output: &[Frame]) -> f64 {
        let power = |x: &[Frame]| x[RATE as usize / 2..].iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>();
        10.0 * (power(output) / power(input)).log10()
    }

    fn every_value() -> Vec<Frame> {
        (i16::MIN..=i16::MAX).map(|s| [s, !s]).collect()
    }

    #[test]
    fn default_and_flat_are_bit_exact() {
        let (settings, mut effects) = (Settings::new(), Effects::new());
        assert_eq!(run(&mut effects, &settings, &every_value()), every_value());

        // And again after the equalizer and mute were used and turned off.
        settings.set_eq(2, 12);
        settings.set_muted(true);
        run(&mut effects, &settings, &every_value());
        settings.set_eq(2, 0);
        settings.set_muted(false);
        run(&mut effects, &settings, &every_value());
        assert_eq!(run(&mut effects, &settings, &every_value()), every_value());
    }

    #[test]
    fn one_channel_plays_on_both_sides() {
        let (settings, mut effects) = (Settings::new(), Effects::new());
        for (choice, want) in [(1, [5, 5]), (2, [-7, -7]), (0, [5, -7])] {
            settings.set_channel(choice);
            assert_eq!(run(&mut effects, &settings, &[[5, -7]; N]), vec![want; N]);
        }
    }

    #[test]
    fn mute_fades_out_and_back_in() {
        let (settings, mut effects) = (Settings::new(), Effects::new());
        let input = [[10_000, -10_000]; 480];
        settings.set_muted(true);
        let out = run(&mut effects, &settings, &input);
        let biggest_step = out.windows(2).map(|w| (w[0][0] - w[1][0]).abs()).max().unwrap();
        assert!(out[0][0] > 9_900 && biggest_step < 100, "mute clicks");
        assert_eq!(out[240..], [[0, 0]; 240]);
        settings.set_muted(false);
        assert_eq!(run(&mut effects, &settings, &input)[241..], input[241..]);
    }

    #[test]
    fn equalizer_changes_only_its_band() {
        for (band, &hz) in BANDS_HZ.iter().enumerate() {
            let (settings, mut effects) = (Settings::new(), Effects::new());
            settings.set_eq(band, -12);
            let tone = sine(hz as f64, 20_000.0);
            let cut = change(&tone, &run(&mut effects, &settings, &tone));
            assert!((cut + 12.0).abs() < 0.3, "{hz} Hz: {cut} dB");

            let far = sine(if band < 2 { 14_000.0 } else { 60.0 }, 20_000.0);
            let other = change(&far, &run(&mut effects, &settings, &far));
            assert!(other.abs() < 0.6, "cutting {hz} Hz moved a far tone by {other} dB");
        }
    }

    #[test]
    fn boost_never_clips() {
        // One band, and the worst case of all of them, at full scale.
        for bands in [&[0][..], &[2], &[4], &[0, 1, 2, 3, 4]] {
            let (settings, mut effects) = (Settings::new(), Effects::new());
            bands.iter().for_each(|&b| settings.set_eq(b, 99)); // clamped to 12
            for hz in [30.0, 60.0, 120.0, 230.0, 460.0, 910.0, 1_800.0, 3_600.0, 7_000.0, 14_000.0] {
                let out = run(&mut effects, &settings, &sine(hz, 32_000.0));
                let peak = out[RATE as usize / 2..].iter().map(|f| f[0].unsigned_abs()).max().unwrap();
                assert!(peak < 32_600, "{bands:?} at {hz} Hz peaks at {peak}");
            }
            // The boosted tone keeps its level, the rest is what gets quieter.
            let tone = sine(BANDS_HZ[bands[0]] as f64, 20_000.0);
            let kept = change(&tone, &run(&mut effects, &settings, &tone));
            assert!(bands.len() > 1 || kept.abs() < 0.3, "{bands:?}: {kept} dB");
        }
    }
}
