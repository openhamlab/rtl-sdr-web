//! Streaming channel selection, demodulation, resampling, FFT, and test signals.
// SPDX-License-Identifier: GPL-2.0-or-later
use rtl_sdr_protocol::{Mode, Settings, AUDIO_RATE};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Default, Debug)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}
impl Complex {
    pub fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
    pub fn phase(angle: f32) -> Self {
        let (im, re) = angle.sin_cos();
        Self { re, im }
    }
    pub fn multiply(self, b: Self) -> Self {
        Self::new(
            self.re * b.re - self.im * b.im,
            self.re * b.im + self.im * b.re,
        )
    }
    pub fn power(self) -> f32 {
        self.re * self.re + self.im * self.im
    }
}
pub fn iq_from_u8(bytes: &[u8]) -> Vec<Complex> {
    bytes
        .chunks_exact(2)
        .map(|p| {
            Complex::new(
                (f32::from(p[0]) - 127.5) / 128.,
                (f32::from(p[1]) - 127.5) / 128.,
            )
        })
        .collect()
}

pub fn fft(values: &mut [Complex]) {
    let n = values.len();
    assert!(n.is_power_of_two());
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            values.swap(i, j);
        }
    }
    let mut width = 2;
    while width <= n {
        let step = Complex::phase(-TAU / width as f32);
        for group in values.chunks_exact_mut(width) {
            let mut w = Complex::new(1., 0.);
            for k in 0..width / 2 {
                let a = group[k];
                let b = group[k + width / 2].multiply(w);
                group[k] = Complex::new(a.re + b.re, a.im + b.im);
                group[k + width / 2] = Complex::new(a.re - b.re, a.im - b.im);
                w = w.multiply(step);
            }
        }
        width *= 2;
    }
}

/// Hann-windowed complex FFT, shifted to ascending RF frequency; units dBFS.
pub fn spectrum(iq: &[Complex], bins: usize) -> Vec<f32> {
    assert!(bins.is_power_of_two() && bins >= 2);
    let mut buffer = vec![Complex::default(); bins];
    let mut coherent = 0.;
    for (i, (target, sample)) in buffer.iter_mut().zip(iq).enumerate() {
        let window = 0.5 - 0.5 * (TAU * i as f32 / (bins - 1) as f32).cos();
        *target = Complex::new(sample.re * window, sample.im * window);
        coherent += window;
    }
    fft(&mut buffer);
    let normal = coherent.max(1.).powi(2);
    (0..bins)
        .map(|i| {
            (10. * (buffer[(i + bins / 2) % bins].power() / normal)
                .max(1e-12)
                .log10())
            .clamp(-120., 6.)
        })
        .collect()
}

fn lowpass(taps: usize, cutoff: f32) -> Vec<f32> {
    let cutoff = cutoff.clamp(0.001, 0.49);
    let middle = (taps - 1) as f32 / 2.;
    let mut coefficients: Vec<f32> = (0..taps)
        .map(|i| {
            let t = i as f32 - middle;
            let sinc = if t.abs() < 1e-6 {
                2. * cutoff
            } else {
                (TAU * cutoff * t).sin() / (PI * t)
            };
            let window = 0.42 - 0.5 * (TAU * i as f32 / (taps - 1) as f32).cos()
                + 0.08 * (2. * TAU * i as f32 / (taps - 1) as f32).cos();
            sinc * window
        })
        .collect();
    let sum: f32 = coefficients.iter().sum();
    for c in &mut coefficients {
        *c /= sum;
    }
    coefficients
}
struct Fir {
    coefficients: Vec<f32>,
    history: Vec<Complex>,
    index: usize,
    factor: usize,
    phase: usize,
}
impl Fir {
    fn new(taps: usize, cutoff: f32, factor: usize) -> Self {
        Self {
            coefficients: lowpass(taps, cutoff),
            history: vec![Complex::default(); taps],
            index: 0,
            factor,
            phase: 0,
        }
    }
    fn push(&mut self, x: Complex) -> Option<Complex> {
        self.history[self.index] = x;
        self.index = (self.index + 1) % self.history.len();
        self.phase += 1;
        if self.phase < self.factor {
            return None;
        }
        self.phase = 0;
        let mut result = Complex::default();
        for (i, c) in self.coefficients.iter().enumerate() {
            let v = self.history[(self.index + self.history.len() - 1 - i) % self.history.len()];
            result.re += v.re * c;
            result.im += v.im * c;
        }
        Some(result)
    }
}

pub struct Demodulator {
    settings: Settings,
    oscillator: Complex,
    rotation: Complex,
    rotations: u32,
    decimators: Vec<Fir>,
    channel: Fir,
    channel_rate: f32,
    previous: Complex,
    ssb_oscillator: Complex,
    ssb_rotation: Complex,
    dc_input: f32,
    dc_output: f32,
    deemp: f32,
    audio_filter: Fir,
    resample_phase: f64,
    previous_audio: f32,
    level: f32,
    agc: f32,
    agc_decay: f32,
    primed: bool,
    fade: f32,
    in_span: bool,
}
impl Demodulator {
    pub fn new(settings: Settings) -> Self {
        let mut rate = settings.sample_rate as f32;
        let target = (settings.bandwidth as f32 * 1.5).max(96_000.);
        let mut decimators = Vec::new();
        while rate / 2. >= target {
            decimators.push(Fir::new(31, 0.22, 2));
            rate /= 2.;
        }
        // For SSB, select just one sideband by shifting its midpoint to DC.
        let side = match settings.mode {
            Mode::Usb => settings.bandwidth as f32 / 2.,
            Mode::Lsb => -(settings.bandwidth as f32 / 2.),
            _ => 0.,
        };
        let offset = settings.tune_hz as f64 - settings.center_hz as f64 + f64::from(side);
        let rotation = Complex::phase(
            (-std::f64::consts::TAU * offset / f64::from(settings.sample_rate)) as f32,
        );
        let cutoff = settings.bandwidth as f32 / 2. / rate;
        let audio_cut = match settings.mode {
            Mode::Wbfm => 15_000.,
            Mode::Fm => 5_000.,
            Mode::Usb | Mode::Lsb => settings.bandwidth as f32,
            _ => settings.bandwidth as f32 / 2.,
        }
        .min(20_000.);
        Self {
            in_span: settings.channel_in_span(),
            settings,
            oscillator: Complex::new(1., 0.),
            rotation,
            rotations: 0,
            decimators,
            channel: Fir::new(127, cutoff, 1),
            channel_rate: rate,
            previous: Complex::new(1., 0.),
            ssb_oscillator: Complex::new(1., 0.),
            ssb_rotation: Complex::phase(TAU * side / rate),
            dc_input: 0.,
            dc_output: 0.,
            deemp: 0.,
            audio_filter: Fir::new(95, audio_cut / rate, 1),
            resample_phase: 0.,
            previous_audio: 0.,
            level: 0.,
            agc: 0.,
            agc_decay: 1. - (-1. / (rate * 0.5)).exp(),
            primed: false,
            fade: 0.,
        }
    }
    fn track_level(&mut self, envelope: f32) {
        if envelope > self.agc {
            self.agc = envelope;
        } else {
            self.agc += self.agc_decay * (envelope - self.agc);
        }
    }
    pub fn process(&mut self, iq: &[Complex]) -> Vec<i16> {
        let mut output = Vec::with_capacity(
            iq.len() * AUDIO_RATE as usize / self.settings.sample_rate as usize + 2,
        );
        for &sample in iq {
            let mut value = sample.multiply(self.oscillator);
            self.oscillator = self.oscillator.multiply(self.rotation);
            self.rotations += 1;
            if self.rotations.is_multiple_of(4096) {
                let norm = self.oscillator.power().sqrt().max(1e-9);
                self.oscillator.re /= norm;
                self.oscillator.im /= norm;
            }
            let mut ready = true;
            for decimator in &mut self.decimators {
                if let Some(x) = decimator.push(value) {
                    value = x;
                } else {
                    ready = false;
                    break;
                }
            }
            if !ready {
                continue;
            }
            let value = self.channel.push(value).unwrap();
            if !self.primed {
                self.previous = value;
            }
            self.level = 0.999 * self.level + 0.001 * value.power();
            let mut audio = match self.settings.mode {
                Mode::Wbfm | Mode::Fm => {
                    let cross = value.im * self.previous.re - value.re * self.previous.im;
                    let dot = value.re * self.previous.re + value.im * self.previous.im;
                    self.previous = value;
                    let deviation = if self.settings.mode == Mode::Wbfm {
                        75_000.
                    } else {
                        5_000.
                    };
                    cross.atan2(dot) * self.channel_rate / (TAU * deviation)
                }
                Mode::Am => {
                    let envelope = value.power().sqrt();
                    self.track_level(envelope);
                    envelope / self.agc.max(1e-6) * 0.8
                }
                // Restore the selected SSB midpoint to its audio frequency.
                Mode::Usb | Mode::Lsb => {
                    let restored = value.multiply(self.ssb_oscillator);
                    self.ssb_oscillator = self.ssb_oscillator.multiply(self.ssb_rotation);
                    let norm = self.ssb_oscillator.power().sqrt().max(1e-9);
                    self.ssb_oscillator.re /= norm;
                    self.ssb_oscillator.im /= norm;
                    self.track_level(value.power().sqrt());
                    restored.re / self.agc.max(1e-6) * 0.5
                }
            };
            if !self.primed {
                self.dc_input = audio;
                self.primed = true;
            }
            // A 30 Hz DC blocker, independent of channel sample rate.
            let pole = (-TAU * 30. / self.channel_rate).exp();
            let high = audio - self.dc_input + pole * self.dc_output;
            self.dc_input = audio;
            self.dc_output = high;
            audio = high;
            if self.settings.mode == Mode::Wbfm {
                let alpha = 1. - (-1. / (self.channel_rate * 75e-6)).exp();
                self.deemp += alpha * (audio - self.deemp);
                audio = self.deemp;
            }
            let audio = self.audio_filter.push(Complex::new(audio, 0.)).unwrap().re;
            self.resample_phase += f64::from(AUDIO_RATE);
            while self.resample_phase >= f64::from(self.channel_rate) {
                self.resample_phase -= f64::from(self.channel_rate);
                let fraction = (1. - self.resample_phase / f64::from(AUDIO_RATE)) as f32;
                let interpolated = (self.previous_audio + (audio - self.previous_audio) * fraction)
                    * self.fade;
                self.fade = (self.fade + 1. / (AUDIO_RATE as f32 * 0.02)).min(1.);
                let audible =
                    self.in_span && 10. * self.level.max(1e-12).log10() >= self.settings.squelch_db;
                output.push(if audible {
                    (interpolated.clamp(-1., 1.) * 30_000.) as i16
                } else {
                    0
                });
            }
            self.previous_audio = audio;
        }
        output
    }
}

/// Deterministic RF simulator: three stations with an audible 1 kHz main station.
pub struct Simulator {
    phases: [f64; 3],
    tone_phase: f64,
    noise: u32,
}
impl Default for Simulator {
    fn default() -> Self {
        Self {
            phases: [0.; 3],
            tone_phase: 0.,
            noise: 0x12345678,
        }
    }
}
impl Simulator {
    pub fn generate(&mut self, settings: &Settings, count: usize) -> Vec<Complex> {
        let rate = f64::from(settings.sample_rate);
        let tau = std::f64::consts::TAU;
        let mut output = Vec::with_capacity(count);
        for _ in 0..count {
            let mut v = Complex::default();
            let modulation = self.tone_phase.sin();
            for (index, (frequency, amplitude)) in [
                (100_000_000., 0.45),
                (100_200_000., 0.20),
                (99_800_000., 0.14),
            ]
            .into_iter()
            .enumerate()
            {
                let carrier = frequency - f64::from(settings.center_hz);
                let (deviation, amplitude) = match settings.mode {
                    Mode::Wbfm => (40_000. * modulation, amplitude),
                    Mode::Fm => (2_500. * modulation, amplitude),
                    Mode::Am => (0., amplitude * (1. + 0.6 * modulation)),
                    Mode::Usb => (1_000., amplitude),
                    Mode::Lsb => (-1_000., amplitude),
                };
                self.phases[index] =
                    (self.phases[index] + tau * (carrier + deviation) / rate).rem_euclid(tau);
                let (im, re) = self.phases[index].sin_cos();
                v.re += (re * amplitude) as f32;
                v.im += (im * amplitude) as f32;
            }
            self.tone_phase = (self.tone_phase + tau * 1_000. / rate).rem_euclid(tau);
            self.noise ^= self.noise << 13;
            self.noise ^= self.noise >> 17;
            self.noise ^= self.noise << 5;
            let noise = self.noise as i32 as f32 / i32::MAX as f32 * 0.002;
            v.re += noise;
            v.im -= noise;
            output.push(v);
        }
        output
    }
    pub fn bytes(&mut self, settings: &Settings, count: usize) -> Vec<u8> {
        self.generate(settings, count)
            .into_iter()
            .flat_map(|v| {
                [
                    (v.re * 128. + 127.5).clamp(0., 255.) as u8,
                    (v.im * 128. + 127.5).clamp(0., 255.) as u8,
                ]
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fft_locates_positive_and_negative_frequency_in_dbfs() {
        for bin in [-107, 73] {
            let iq: Vec<_> = (0..2048)
                .map(|n| Complex::phase(TAU * bin as f32 * n as f32 / 2048.))
                .collect();
            let power = spectrum(&iq, 2048);
            let peak = power
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            assert_eq!(peak.0, (1024 + bin) as usize);
            assert!(peak.1.abs() < 0.05);
        }
    }
    #[test]
    fn fm_recovers_tone_with_continuous_state_and_correct_audio_rate() {
        let settings = Settings {
            mode: Mode::Fm,
            bandwidth: 15000,
            ..Settings::default()
        };
        let mut generator = Simulator::default();
        let mut demod = Demodulator::new(settings.clone());
        let mut audio = Vec::new();
        for _ in 0..32 {
            audio.extend(demod.process(&generator.generate(&settings, 8192)));
        }
        let expected = 262144. * 48000. / settings.sample_rate as f32;
        assert!((audio.len() as f32 - expected).abs() < 2.);
        let start = 2400;
        let samples = &audio[start..];
        let crossings = samples.windows(2).filter(|w| w[0] <= 0 && w[1] > 0).count();
        let frequency = crossings as f32 * AUDIO_RATE as f32 / samples.len() as f32;
        assert!((frequency - 1000.).abs() < 12., "{frequency}");
        assert!(samples.iter().any(|&x| x.abs() > 1000));
    }
    #[test]
    fn every_demodulator_recovers_a_one_khz_tone_and_digital_tuning_selects_an_offset_station() {
        for mode in [Mode::Wbfm, Mode::Fm, Mode::Am, Mode::Usb, Mode::Lsb] {
            let bandwidth = match mode {
                Mode::Wbfm => 180000,
                Mode::Fm => 15000,
                Mode::Am => 12000,
                _ => 3000,
            };
            let settings = Settings {
                mode,
                bandwidth,
                tune_hz: 100_200_000,
                ..Settings::default()
            };
            let mut generator = Simulator::default();
            let mut demod = Demodulator::new(settings.clone());
            let mut output = Vec::new();
            for _ in 0..24 {
                output.extend(demod.process(&generator.generate(&settings, 8192)));
            }
            let audio = &output[2400..];
            let crossings = audio.windows(2).filter(|w| w[0] <= 0 && w[1] > 0).count();
            let hz = crossings as f32 * AUDIO_RATE as f32 / audio.len() as f32;
            assert!((hz - 1000.).abs() < 15., "{mode:?}: recovered {hz} Hz");
            assert!(
                audio.iter().any(|v| v.abs() > 300),
                "{mode:?}: audio too quiet"
            );
        }
    }
    #[test]
    fn am_and_ssb_audio_is_loud_for_weak_signals() {
        for mode in [Mode::Fm, Mode::Am, Mode::Usb, Mode::Lsb] {
            let settings = Settings {
                mode,
                bandwidth: if mode == Mode::Am { 12000 } else { 3000 },
                ..Settings::default()
            };
            let mut generator = Simulator::default();
            let mut demod = Demodulator::new(settings.clone());
            let mut output = Vec::new();
            for _ in 0..48 {
                let weak: Vec<_> = generator
                    .generate(&settings, 8192)
                    .into_iter()
                    .map(|v| Complex::new(v.re * 0.01, v.im * 0.01))
                    .collect();
                output.extend(demod.process(&weak));
            }
            let audio = &output[output.len() / 2..];
            let rms = (audio.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / audio.len() as f64).sqrt();
            assert!(rms > 4000., "{mode:?}: rms {rms}");
            assert!(audio.iter().all(|&v| v.unsigned_abs() < 32000), "{mode:?}: clipping");
        }
    }
    #[test]
    fn retuning_starts_without_a_pop() {
        for mode in [Mode::Wbfm, Mode::Fm, Mode::Am, Mode::Usb, Mode::Lsb] {
            let settings = Settings {
                mode,
                bandwidth: match mode {
                    Mode::Wbfm => 180000,
                    Mode::Fm => 15000,
                    Mode::Am => 12000,
                    _ => 3000,
                },
                ..Settings::default()
            };
            let mut generator = Simulator::default();
            let mut demod = Demodulator::new(settings.clone());
            let mut output = Vec::new();
            for _ in 0..24 {
                let weak: Vec<_> = generator
                    .generate(&settings, 8192)
                    .into_iter()
                    .map(|v| Complex::new(v.re * 0.01, v.im * 0.01))
                    .collect();
                output.extend(demod.process(&weak));
            }
            let start = AUDIO_RATE as usize / 20;
            let peak = |audio: &[i16]| audio.iter().map(|v| v.unsigned_abs()).max().unwrap();
            let steady = peak(&output[output.len() / 2..]);
            let opening = peak(&output[..start]);
            assert!(opening <= steady + steady / 5, "{mode:?}: opening peak {opening}, steady {steady}");
            assert!(output[0].unsigned_abs() < 100, "{mode:?}: starts at {}", output[0]);
        }
    }
    #[test]
    fn demodulation_is_independent_of_input_chunk_boundaries() {
        let s = Settings {
            mode: Mode::Am,
            bandwidth: 12000,
            ..Settings::default()
        };
        let input = Simulator::default().generate(&s, 40000);
        let whole = Demodulator::new(s.clone()).process(&input);
        let mut demod = Demodulator::new(s);
        let split: Vec<_> = input.chunks(731).flat_map(|c| demod.process(c)).collect();
        assert_eq!(whole, split);
    }
    #[test]
    fn squelch_mutes_silence_and_every_mode_outputs_finite_audio() {
        for mode in [Mode::Fm, Mode::Wbfm, Mode::Am, Mode::Usb, Mode::Lsb] {
            let s = Settings {
                mode,
                ..Settings::default()
            };
            let mut demod = Demodulator::new(s);
            assert!(demod
                .process(&vec![Complex::default(); 10000])
                .iter()
                .all(|x| *x == 0));
        }
    }
}
