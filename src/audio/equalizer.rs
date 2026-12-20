use std::{
    f64::consts::TAU,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

pub const EQUALIZER_BANDS_HZ: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
pub const EQUALIZER_MAX_GAIN_DB: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqualizerSettings {
    pub enabled: bool,
    pub gains: [f32; 10],
    pub prevent_clipping: bool,
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gains: [0.0; 10],
            prevent_clipping: true,
        }
    }
}

impl EqualizerSettings {
    pub fn sanitized(mut self) -> Self {
        for gain in &mut self.gains {
            *gain = if gain.is_finite() {
                gain.clamp(-EQUALIZER_MAX_GAIN_DB, EQUALIZER_MAX_GAIN_DB)
            } else {
                0.0
            };
        }
        self
    }
}

#[derive(Debug)]
pub(super) struct EqualizerParams {
    enabled: AtomicBool,
    gains: [AtomicU32; 10],
    prevent_clipping: AtomicBool,
    version: AtomicU32,
}

impl Default for EqualizerParams {
    fn default() -> Self {
        let settings = EqualizerSettings::default();
        Self {
            enabled: AtomicBool::new(settings.enabled),
            gains: std::array::from_fn(|i| AtomicU32::new(settings.gains[i].to_bits())),
            prevent_clipping: AtomicBool::new(settings.prevent_clipping),
            version: AtomicU32::new(1),
        }
    }
}

impl EqualizerParams {
    pub(super) fn set(&self, settings: &EqualizerSettings) {
        let settings = settings.sanitized();
        self.enabled.store(settings.enabled, Ordering::Relaxed);
        for (band, gain) in self.gains.iter().zip(settings.gains) {
            band.store(gain.to_bits(), Ordering::Relaxed);
        }
        self.prevent_clipping
            .store(settings.prevent_clipping, Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::Release);
    }

    fn version(&self) -> u32 {
        self.version.load(Ordering::Acquire)
    }

    fn read(&self) -> EqualizerSettings {
        let enabled = self.enabled.load(Ordering::Relaxed);
        let gains = std::array::from_fn(|i| f32::from_bits(self.gains[i].load(Ordering::Relaxed)));
        let prevent_clipping = self.prevent_clipping.load(Ordering::Relaxed);
        EqualizerSettings {
            enabled,
            gains,
            prevent_clipping,
        }
        .sanitized()
    }

    pub(super) fn snapshot(&self) -> EqualizerSettings {
        self.read()
    }
}

const Q: f64 = 1.3;
const BLOCK_FRAMES: u32 = 32;
const GAIN_STEP_DB: f32 = 0.2;
const PREAMP_SMOOTH_SECONDS: f64 = 0.015;
const LIMIT_KNEE: f32 = 0.96;
const HEADROOM_POINTS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

const IDENTITY: Biquad = Biquad {
    b0: 1.0,
    b1: 0.0,
    b2: 0.0,
    a1: 0.0,
    a2: 0.0,
};

impl Biquad {
    fn peaking(gain_db: f32, frequency: f64, sample_rate: f64) -> Self {
        if gain_db.abs() < 0.0001 || frequency >= sample_rate * 0.45 {
            return IDENTITY;
        }
        let a = 10_f64.powf(f64::from(gain_db) / 40.0);
        let w0 = TAU * frequency / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * Q);
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha / a) / a0,
        }
    }

    fn magnitude_squared(self, frequency: f64, sample_rate: f64) -> f64 {
        let w = TAU * frequency / sample_rate;
        let (sin, cos) = w.sin_cos();
        let (sin2, cos2) = (2.0 * w).sin_cos();
        let num_real = self.b0 + self.b1 * cos + self.b2 * cos2;
        let num_imag = -self.b1 * sin - self.b2 * sin2;
        let den_real = 1.0 + self.a1 * cos + self.a2 * cos2;
        let den_imag = -self.a1 * sin - self.a2 * sin2;
        let num = num_real * num_real + num_imag * num_imag;
        let den = den_real * den_real + den_imag * den_imag;
        if den <= f64::EPSILON { 0.0 } else { num / den }
    }
}

fn headroom_db(gains: &[f32; 10], sample_rate: f64) -> f32 {
    let coefficients: [Biquad; 10] = std::array::from_fn(|i| {
        Biquad::peaking(gains[i], f64::from(EQUALIZER_BANDS_HZ[i]), sample_rate)
    });
    let ceiling = (sample_rate * 0.48).min(20_000.0);
    if ceiling <= 20.0 {
        return 0.0;
    }
    let mut peak = 0.0_f64;
    for point in 0..HEADROOM_POINTS {
        let t = point as f64 / (HEADROOM_POINTS - 1) as f64;
        let frequency = 20.0 * (ceiling / 20.0).powf(t);
        let power = coefficients
            .iter()
            .map(|c| c.magnitude_squared(frequency, sample_rate))
            .product::<f64>();
        peak = peak.max(10.0 * power.max(1e-18).log10());
    }
    if peak > 0.0 {
        -(peak as f32 + 0.15)
    } else {
        0.0
    }
}

fn soft_limit(sample: f32) -> f32 {
    let magnitude = sample.abs();
    if magnitude <= LIMIT_KNEE {
        return sample;
    }
    let range = 1.0 - LIMIT_KNEE;
    let shaped = LIMIT_KNEE + range * ((magnitude - LIMIT_KNEE) / range).tanh();
    sample.signum() * shaped.min(1.0)
}

#[derive(Debug, Clone, Copy, Default)]
struct Delay {
    z1: f64,
    z2: f64,
}

pub(super) struct EqualizerProcessor {
    params: Arc<EqualizerParams>,
    sample_rate: f64,
    states: Vec<[Delay; 10]>,
    coefficients: [Biquad; 10],
    current_gains: [f32; 10],
    target_gains: [f32; 10],
    preamp_gain: f32,
    target_preamp_gain: f32,
    preamp_smoothing: f32,
    prevent_clipping: bool,
    active: bool,
    version: u32,
    block_left: u32,
}

impl EqualizerProcessor {
    pub(super) fn new(params: Arc<EqualizerParams>, sample_rate: u32, channels: usize) -> Self {
        let sample_rate = f64::from(sample_rate.max(1));
        let channels = channels.max(1);
        let mut processor = Self {
            params,
            sample_rate,
            states: vec![[Delay::default(); 10]; channels],
            coefficients: [IDENTITY; 10],
            current_gains: [0.0; 10],
            target_gains: [0.0; 10],
            preamp_gain: 1.0,
            target_preamp_gain: 1.0,
            preamp_smoothing: (1.0 - (-1.0 / (PREAMP_SMOOTH_SECONDS * sample_rate)).exp()) as f32,
            prevent_clipping: false,
            active: false,
            version: 0,
            block_left: 0,
        };
        processor.load_initial();
        processor
    }

    fn load_initial(&mut self) {
        let settings = self.params.read();
        self.version = self.params.version();
        self.target_gains = if settings.enabled {
            settings.gains
        } else {
            [0.0; 10]
        };
        self.current_gains = self.target_gains;
        self.coefficients = std::array::from_fn(|i| {
            Biquad::peaking(
                self.current_gains[i],
                f64::from(EQUALIZER_BANDS_HZ[i]),
                self.sample_rate,
            )
        });
        self.prevent_clipping = settings.enabled && settings.prevent_clipping;
        self.target_preamp_gain = self.preamp_target();
        self.preamp_gain = self.target_preamp_gain;
        self.active = self.current_gains.iter().any(|gain| *gain != 0.0)
            || (self.preamp_gain - 1.0).abs() > 1e-6;
    }

    fn preamp_target(&self) -> f32 {
        if self.prevent_clipping {
            10_f32.powf(headroom_db(&self.current_gains, self.sample_rate) / 20.0)
        } else {
            1.0
        }
    }

    fn read_target(&mut self) {
        let settings = self.params.read();
        self.version = self.params.version();
        self.target_gains = if settings.enabled {
            settings.gains
        } else {
            [0.0; 10]
        };
        self.prevent_clipping = settings.enabled && settings.prevent_clipping;
        self.active = true;
    }

    fn begin_block(&mut self) {
        if self.params.version() != self.version {
            self.read_target();
        }
        if !self.active {
            return;
        }
        for (i, frequency) in EQUALIZER_BANDS_HZ.iter().enumerate() {
            let difference = self.target_gains[i] - self.current_gains[i];
            if difference == 0.0 {
                continue;
            }
            let next = self.current_gains[i] + difference.clamp(-GAIN_STEP_DB, GAIN_STEP_DB);
            self.current_gains[i] = if (self.target_gains[i] - next).abs() < 1e-5 {
                self.target_gains[i]
            } else {
                next
            };
            self.coefficients[i] = Biquad::peaking(
                self.current_gains[i],
                f64::from(*frequency),
                self.sample_rate,
            );
        }
        self.target_preamp_gain = self.preamp_target();
        let settled = self.current_gains.iter().all(|gain| *gain == 0.0)
            && self.target_gains.iter().all(|gain| *gain == 0.0)
            && (self.target_preamp_gain - 1.0).abs() < 1e-6
            && (self.preamp_gain - 1.0).abs() < 1e-6
            && self
                .states
                .iter()
                .all(|bands| bands.iter().all(|delay| delay.z1 == 0.0 && delay.z2 == 0.0));
        if settled {
            self.active = false;
            self.coefficients = [IDENTITY; 10];
            for state in &mut self.states {
                state.fill(Delay::default());
            }
        }
    }

    pub(super) fn process(&mut self, sample: f32, channel: usize) -> f32 {
        if channel == 0 {
            if self.block_left == 0 {
                self.begin_block();
                self.block_left = BLOCK_FRAMES;
            }
            self.block_left -= 1;
            if self.active {
                self.preamp_gain +=
                    (self.target_preamp_gain - self.preamp_gain) * self.preamp_smoothing;
            }
        }
        if !self.active {
            return sample;
        }
        let Some(state) = self.states.get_mut(channel) else {
            return sample;
        };
        let mut value = f64::from(sample) * f64::from(self.preamp_gain);
        for ((delay, coefficients), gain) in state
            .iter_mut()
            .zip(&self.coefficients)
            .zip(self.current_gains)
        {
            if gain == 0.0 && delay.z1 == 0.0 && delay.z2 == 0.0 {
                continue;
            }
            if delay.z1.abs() < 1e-20 {
                delay.z1 = 0.0;
            }
            if delay.z2.abs() < 1e-20 {
                delay.z2 = 0.0;
            }
            let output = coefficients.b0 * value + delay.z1;
            delay.z1 = coefficients.b1 * value - coefficients.a1 * output + delay.z2;
            delay.z2 = coefficients.b2 * value - coefficients.a2 * output;
            value = output;
        }
        let output = value as f32;
        if !output.is_finite() {
            *state = [Delay::default(); 10];
            return 0.0;
        }
        if self.prevent_clipping {
            soft_limit(output)
        } else {
            output
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn processor(
        enabled: bool,
        gains: [f32; 10],
        prevent_clipping: bool,
        sample_rate: u32,
        channels: usize,
    ) -> (EqualizerProcessor, Arc<EqualizerParams>) {
        let params = Arc::new(EqualizerParams::default());
        params.set(&EqualizerSettings {
            enabled,
            gains,
            prevent_clipping,
        });
        (
            EqualizerProcessor::new(params.clone(), sample_rate, channels),
            params,
        )
    }

    fn gain_at(equalizer: &mut EqualizerProcessor, frequency: f64, sample_rate: u32) -> f64 {
        let rate = f64::from(sample_rate);
        let count = sample_rate as usize;
        let amplitude = 0.1;
        let mut input_peak = 0.0_f64;
        let mut output_peak = 0.0_f64;
        for frame in 0..count {
            let sample = (TAU * frequency * frame as f64 / rate).sin() as f32 * amplitude;
            let output = equalizer.process(sample, 0) as f64;
            if frame > count / 2 {
                input_peak = input_peak.max(f64::from(sample).abs());
                output_peak = output_peak.max(output.abs());
            }
        }
        20.0 * (output_peak / input_peak).log10()
    }

    #[test]
    fn flat_and_bypassed_settings_leave_samples_unchanged() {
        for settings in [
            (true, [0.0; 10], true),
            (
                false,
                [12.0, -12.0, 6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                true,
            ),
        ] {
            let (mut equalizer, _) = processor(settings.0, settings.1, settings.2, 48_000, 2);
            let input = [0.1_f32, -0.2, 0.5, -0.75, 0.0, 0.33];
            for (index, sample) in input.into_iter().enumerate() {
                assert_eq!(
                    equalizer.process(sample, index % 2).to_bits(),
                    sample.to_bits()
                );
            }
        }
    }

    #[test]
    fn all_bands_boost_and_cut_their_center_frequencies() {
        let rate = 48_000;
        for band in 0..10 {
            let mut gains = [0.0; 10];
            gains[band] = 9.0;
            let (mut boost, _) = processor(true, gains, false, rate, 1);
            let boosted = gain_at(&mut boost, f64::from(EQUALIZER_BANDS_HZ[band]), rate);
            assert!(
                (6.5..=9.5).contains(&boosted),
                "band {band} boost was {boosted:.2} dB"
            );

            gains[band] = -9.0;
            let (mut cut, _) = processor(true, gains, false, rate, 1);
            let cut_db = gain_at(&mut cut, f64::from(EQUALIZER_BANDS_HZ[band]), rate);
            assert!(
                (-9.5..=-6.5).contains(&cut_db),
                "band {band} cut was {cut_db:.2} dB"
            );
        }
    }

    #[test]
    fn left_and_right_channels_keep_independent_state() {
        let mut gains = [0.0; 10];
        gains[5] = 9.0;
        let (mut equalizer, _) = processor(true, gains, false, 48_000, 2);
        let mut left_peak: f32 = 0.0;
        let mut right_peak: f32 = 0.0;
        for frame in 0..48_000 {
            let left = (TAU * 1_000.0 * f64::from(frame) / 48_000.0).sin() as f32 * 0.1;
            let left = equalizer.process(left, 0);
            let right = equalizer.process(0.0, 1);
            if frame > 24_000 {
                left_peak = left_peak.max(left.abs());
                right_peak = right_peak.max(right.abs());
            }
        }
        assert!(left_peak > 0.2);
        assert!(right_peak < 1e-6);
    }

    #[test]
    fn clipping_prevention_uses_curve_headroom_and_soft_limits() {
        let mut gains = [0.0; 10];
        gains[5] = 12.0;
        let rate = 48_000;
        let peak = |prevent_clipping: bool, gains: [f32; 10]| {
            let (mut equalizer, _) = processor(true, gains, prevent_clipping, rate, 1);
            let mut peak = 0.0_f32;
            for frame in 0..rate {
                let sample = (TAU * 1_000.0 * f64::from(frame) / f64::from(rate)).sin() as f32;
                let output = equalizer.process(sample, 0);
                if frame > rate / 2 {
                    peak = peak.max(output.abs());
                }
            }
            peak
        };
        let protected = peak(true, gains);
        assert!((0.75..=1.0).contains(&protected), "{protected}");
        let unprotected = peak(false, gains);
        assert!(unprotected > 2.5, "{unprotected}");
        let flat = peak(true, [0.0; 10]);
        assert!((0.97..=1.0).contains(&flat), "{flat}");
    }

    #[test]
    fn coefficients_stay_finite_across_sample_rates_and_settings() {
        for rate in [22_050, 32_000, 44_100, 48_000, 96_000] {
            let (mut equalizer, _) = processor(
                true,
                [12.0, 8.0, -12.0, 4.0, 0.0, -6.0, 10.0, -8.0, 6.0, 12.0],
                true,
                rate,
                2,
            );
            for frame in 0..4_000 {
                let sample = (TAU * 440.0 * f64::from(frame) / f64::from(rate)).sin() as f32;
                let left = equalizer.process(sample, 0);
                let right = equalizer.process(-sample, 1);
                assert!(left.is_finite() && right.is_finite());
            }
        }
    }

    #[test]
    fn settings_are_sanitized_and_updated_live() {
        let settings = EqualizerSettings {
            enabled: true,
            gains: [
                f32::NAN,
                f32::INFINITY,
                -99.0,
                99.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
            prevent_clipping: true,
        }
        .sanitized();
        assert_eq!(
            &settings.gains[..4],
            &[0.0, 0.0, -EQUALIZER_MAX_GAIN_DB, EQUALIZER_MAX_GAIN_DB]
        );
        let (mut equalizer, params) = processor(true, [0.0; 10], false, 48_000, 2);
        let mut gains = [0.0; 10];
        gains[0] = 9.0;
        params.set(&EqualizerSettings {
            enabled: true,
            gains,
            prevent_clipping: false,
        });
        let mut peak = 0.0_f32;
        for frame in 0..48_000 {
            let sample = (TAU * 31.0 * f64::from(frame) / 48_000.0).sin() as f32 * 0.1;
            let left = equalizer.process(sample, 0);
            let right = equalizer.process(sample, 1);
            assert!(left.is_finite() && right.is_finite());
            if frame > 24_000 {
                peak = peak.max(left.abs());
            }
        }
        assert!(peak > 0.15, "{peak}");
        params.set(&EqualizerSettings {
            enabled: false,
            gains,
            prevent_clipping: false,
        });
        let mut passed = 0.0_f32;
        for frame in 0..4_000 {
            let sample = (TAU * 31.0 * f64::from(frame) / 48_000.0).sin() as f32 * 0.1;
            let output = equalizer.process(sample, 0).abs();
            if frame > 3_000 {
                passed = passed.max(output);
            }
        }
        assert!((passed - 0.1).abs() < 0.01, "{passed}");
    }
}
