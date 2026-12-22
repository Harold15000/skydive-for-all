//! Pilot, the voice and progress indicator. The helmet is sampled from the project artwork; the eyes are drawn on its
//! visor and say what the app is doing. All backends use the same poses. Resting faces cost no timer and `Still` never
//! animates.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::run::hud::Tone;

/// The expressions of the pilot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GateState {
    /// Ready: eyes open, still on purpose.
    #[default]
    Idle,
    Thinking,
    Working,
    /// Listening: the eyes follow the real microphone level.
    Voice,
    /// A task ended well.
    Happy,
    /// A task failed.
    Worried,
    /// Paused or stopped by the user.
    Resting,
}

impl GateState {
    /// It moves: the capsule redraws it for as long as it lasts.
    pub fn moves(self) -> bool {
        matches!(self, GateState::Thinking | GateState::Working | GateState::Voice)
    }
}

/// How the companion is shown: `companion` in the configuration and in the capsule menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Companion {
    #[default]
    Moving,
    /// No motion, as with `prefers-reduced-motion`: each state is a still face.
    Still,
    Hidden,
}

impl Companion {
    pub fn parse(value: &str) -> Option<Companion> {
        match value.to_lowercase().as_str() {
            "yes" | "on" | "true" => Some(Companion::Moving),
            "still" => Some(Companion::Still),
            "no" | "off" | "false" => Some(Companion::Hidden),
            _ => None,
        }
    }

    /// How it is written in the configuration.
    pub fn word(self) -> &'static str {
        match self {
            Companion::Moving => "yes",
            Companion::Still => "still",
            Companion::Hidden => "no",
        }
    }

    pub fn shown(self) -> bool {
        self != Companion::Hidden
    }
}

// Gesture timings for the optional pointer. Never used to defer an input event.
pub(crate) const STANDARD_MS: f64 = 165.0;
pub(crate) const EXPRESSIVE_MS: f64 = 265.0;
pub(crate) const AMBIENT_MS: f64 = 910.0;
pub(crate) const EASE_ENTRANCE: [f64; 4] = [0.19, 0.72, 0.28, 1.0];
pub(crate) const EASE_STATE: [f64; 4] = [0.36, 0.0, 0.22, 1.0];
pub(crate) const BG_PRIMARY: [u8; 3] = [7, 25, 61];
pub(crate) const FOCUS_RING: [u8; 3] = [19, 213, 181];
pub const SIZE: f64 = 32.0;
pub const FRAME_MS: f64 = 42.0;
const SIDE: usize = 128;
const PILOT: &[u8; SIDE * SIDE * 4] = include_bytes!("../assets/pilot.rgba");

pub fn color(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Neutral => [88, 255, 201],
        Tone::Accent => [235, 248, 255],
        Tone::Warning => [255, 173, 79],
        Tone::Success => [161, 255, 137],
        Tone::Danger => [255, 114, 106],
    }
}

static LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn set_level(rms: f64) {
    LEVEL.store((rms as f32).to_bits(), Ordering::Relaxed);
}

/// Wave amplitude for the current level, 0…1: in decibels, from -50 dB (a silent room) to -15 dB (loud voice).
pub fn amplitude() -> f64 {
    let rms = f64::from(f32::from_bits(LEVEL.load(Ordering::Relaxed)));
    let db = 20.0 * rms.max(1e-6).log10();
    ((db + 50.0) / 35.0).clamp(0.0, 1.0)
}

/// Levels rise with the voice immediately and fall over the duration of a state change.
#[derive(Clone, Copy, Debug, Default)]
pub struct Follower {
    value: f64,
    at: f64,
}

impl Follower {
    pub fn next(&mut self, target: f64, now_ms: f64) -> f64 {
        let dt = (now_ms - self.at).max(0.0);
        self.at = now_ms;
        let fallen = self.value * (-dt / STANDARD_MS).exp();
        self.value = target.max(fallen);
        if self.value < 1e-3 {
            self.value = 0.0;
        }
        self.value
    }
}

pub(crate) fn ease([x1, y1, x2, y2]: [f64; 4], x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let curve = |a: f64, b: f64, t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    // X(t) grows with t: find t by bisection.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

pub(crate) fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Eyes {
    /// Two upright capsules, `height` tall.
    Open,
    /// Two arches, like a smile.
    Smile,
    /// Slanted, inner ends up.
    Worry,
    /// Two short lines, half asleep.
    Rest,
    /// Two round eyes, wide open: looking at the screen.
    Look,
}

/// Logical coordinates use 0..96. Only the eyes respond to voice or change focus.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    eyes: Eyes,
    glance: f64,
    rise: f64,
    height: f64,
}

impl Pose {
    pub fn idle() -> Self {
        Self { eyes: Eyes::Open, glance: 0.0, rise: 0.0, height: 8.0 }
    }

    /// If a point is lit, in visor units from the centre of its eye. `x` grows outwards on both sides.
    fn lit(&self, x: f64, y: f64) -> bool {
        match self.eyes {
            Eyes::Open => near(x, y, (0.0, 3.95 - self.height), (0.0, self.height - 3.95), 3.95),
            Eyes::Smile => {
                let (arch, foot) = (6.1, 3.4);
                (y <= foot && (x.hypot(y - foot) - arch).abs() <= 2.35) || (x.abs() - arch).hypot(y - foot) <= 2.35
            }
            Eyes::Worry => near(x, y, (-4.8, -2.7), (4.8, 2.7), 2.7),
            Eyes::Rest => near(x, y, (-5.2, 0.0), (5.2, 0.0), 2.6),
            Eyes::Look => x.hypot(y) <= 4.9,
        }
    }
}

/// If (x, y) is within `radius` of the segment from `a` to `b`.
fn near(x: f64, y: f64, a: (f64, f64), b: (f64, f64), radius: f64) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let along = if length > 0.0 { (((x - a.0) * dx + (y - a.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    (x - a.0 - along * dx).hypot(y - a.1 - along * dy) <= radius
}

pub fn pose(state: GateState, t: f64, amplitude: f64, still: bool) -> Pose {
    use std::f64::consts::TAU;
    let t = if still { 0.0 } else { t.max(0.0) };
    match state {
        GateState::Idle => Pose::idle(),
        GateState::Voice => {
            let gain = if still { 0.75 } else { amplitude.clamp(0.0, 1.0) };
            Pose { height: 4.0 + 7.0 * gain, rise: -1.0, ..Pose::idle() }
        }
        GateState::Thinking => {
            Pose { glance: 1.6 + 2.6 * (TAU * t / 1720.0).cos(), rise: -4.0, height: 6.2, ..Pose::idle() }
        }
        GateState::Working => Pose { eyes: Eyes::Look, glance: 4.2 * (TAU * t / 980.0).sin(), rise: 1.0, ..Pose::idle() },
        GateState::Happy => Pose { eyes: Eyes::Smile, ..Pose::idle() },
        GateState::Worried => Pose { eyes: Eyes::Worry, ..Pose::idle() },
        GateState::Resting => Pose { eyes: Eyes::Rest, rise: 2.0, ..Pose::idle() },
    }
}

pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub size: usize,
    pub alpha: Vec<f32>,
    ink: Vec<[u8; 3]>,
    eyes: Vec<f32>,
}
impl Mask {
    pub fn shade(&self, index: usize, light: [u8; 3]) -> [u8; 3] {
        let t = self.eyes[index];
        if t == 0.0 {
            return self.ink[index];
        }
        std::array::from_fn(|i| {
            (f32::from(self.ink[index][i]) * (1.0 - t) + f32::from(light[i]) * t).round() as u8
        })
    }
}

/// Supersample the sprite for fractional display scales. Eye highlights live entirely on the opaque visor.
pub fn draw(p: &Pose, x: f64, y: f64, side: f64) -> Mask {
    let (left, top) = (x.floor() as i32, y.floor() as i32);
    let size = side.ceil() as usize + 1;
    let mut m = Mask {
        left,
        top,
        size,
        alpha: Vec::with_capacity(size * size),
        ink: Vec::with_capacity(size * size),
        eyes: Vec::with_capacity(size * size),
    };
    let norm = 96.0 / side.max(1.0);
    const N: usize = 4;
    for row in 0..size {
        for col in 0..size {
            let mut premul = [0u32; 3];
            let (mut opacity, mut lit) = (0u32, 0u32);
            for k in 0..N * N {
                let u =
                    (f64::from(left) - x + col as f64 + ((k % N) as f64 + 0.5) / N as f64) * norm;
                let v =
                    (f64::from(top) - y + row as f64 + ((k / N) as f64 + 0.5) / N as f64) * norm;
                if !(0.0..96.0).contains(&u) || !(0.0..96.0).contains(&v) {
                    continue;
                }
                let offset = 4
                    * ((v * SIDE as f64 / 96.0) as usize * SIDE
                        + (u * SIDE as f64 / 96.0) as usize);
                let a = u32::from(PILOT[offset + 3]);
                opacity += a;
                for i in 0..3 {
                    premul[i] += u32::from(PILOT[offset + i]) * a;
                }
                let local = u - 48.0 - p.glance;
                if p.lit(local.abs() - 10.3, v - 49.3 - p.rise) {
                    lit += a;
                }
            }
            m.alpha.push(opacity as f32 / (255 * N * N) as f32);
            m.ink
                .push(premul.map(|value| (value / opacity.max(1)) as u8));
            m.eyes.push(lit as f32 / opacity.max(1) as f32);
        }
    }
    m
}

/// The faces `companion …` can show.
pub fn probe_state(name: &str) -> Option<(GateState, Tone, &'static str)> {
    let lang = crate::locale::ui();
    Some(match name {
        "ready" => (GateState::Idle, Tone::Neutral, lang.ready()),
        "listening" => (GateState::Voice, Tone::Accent, lang.text("Listening", "Escuchando")),
        "thinking" => (GateState::Thinking, Tone::Accent, lang.text("Thinking", "Pensando")),
        "working" => (GateState::Working, Tone::Accent, lang.text("Checking", "Comprobando")),
        "done" => (GateState::Happy, Tone::Success, lang.text("Done", "Hecho")),
        "failed" => (GateState::Worried, Tone::Danger, lang.text("Failed", "Falló")),
        "paused" => (GateState::Resting, Tone::Neutral, lang.text("Paused", "En pausa")),
        _ => return None,
    })
}

/// A fake voice for the measurement: the level rises and falls like speech, until `until_ms`.
pub fn fake_voice(until_ms: f64) {
    let _ = std::thread::Builder::new()
        .name("fake-voice".into())
        .spawn(move || {
            while crate::core::clock::now_ms() < until_ms {
                let t = crate::core::clock::now_ms() / 1000.0;
                set_level(0.02 + 0.1 * (t * std::f64::consts::TAU / 1.3).sin().abs());
                crate::core::clock::sleep_ms(40.0);
            }
            set_level(0.0);
        });
}

/// What a capsule remembers about the companion between frames: when it entered its state and the voice amplitude.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    state: GateState,
    since: f64,
    voice: Follower,
}

impl Clock {
    /// The pose for `state` at `now_ms`.
    pub fn pose(&mut self, state: GateState, now_ms: f64, still: bool) -> Pose {
        if state != self.state || self.since == 0.0 {
            self.state = state;
            self.since = now_ms;
        }
        let amplitude = self.voice.next(
            if state == GateState::Voice {
                amplitude()
            } else {
                0.0
            },
            now_ms,
        );
        pose(state, now_ms - self.since, amplitude, still)
    }
}

#[cfg(test)]
mod pilot_checks {
    use super::*;

    fn image(state: GateState, ms: f64, level: f64, still: bool) -> Vec<f32> {
        draw(&pose(state, ms, level, still), 0.0, 0.0, 96.0).alpha
    }

    #[test]
    fn pilot_has_a_solid_visor_and_discrete_eyes() {
        let m = draw(&Pose::idle(), 0.0, 0.0, 96.0);
        let at = |x: i32, y: i32| m.alpha[(y - m.top) as usize * m.size + (x - m.left) as usize];
        assert!(at(48, 48) > 0.9, "visor is continuous, not a split logo");
        assert_eq!(at(1, 1), 0.0);
        assert!(at(37, 48) > 0.96 && at(59, 48) > 0.96);
    }

    #[test]
    fn pilot_is_static_at_rest_or_on_request_and_tracks_sound() {
        use GateState::*;
        for state in [Idle, Voice, Thinking, Working, Happy, Worried, Resting] {
            assert_eq!(image(state, 0., 0., true), image(state, 330., 1., true));
            assert_eq!(state.moves(), pose(state, 100., 0.2, false) != pose(state, 330., 0.9, false), "{state:?}");
        }
        assert_eq!(image(Idle, 0., 0., false), image(Idle, 180., 0., false));
        assert_ne!(pose(Voice, 50., 0., false), pose(Voice, 50., 1., false));
        assert_ne!(
            pose(Thinking, 0., 0., false),
            pose(Thinking, 420., 0., false)
        );
        assert_ne!(pose(Working, 0., 0., false), pose(Working, 230., 0., false));
        // Seven faces, all different even without motion.
        let faces: Vec<Pose> = [Idle, Voice, Thinking, Working, Happy, Worried, Resting].map(|s| pose(s, 0., 0., true)).to_vec();
        for (i, face) in faces.iter().enumerate() {
            assert!(!faces[..i].contains(face), "{face:?}");
        }
    }

    /// The faces of the README, for `tools/pictures.py`: `PILOT_FACES` names a folder that gets one raw RGBA file of 128×128
    /// pixels per face.
    #[test]
    #[ignore]
    fn face_pictures() {
        let Ok(dir) = std::env::var("PILOT_FACES") else { return };
        let names = ["ready", "listening", "thinking", "checking", "done", "failed", "paused"];
        for (i, name) in names.into_iter().enumerate() {
            let (state, tone, _) = probe_state(if name == "checking" { "working" } else { name }).unwrap();
            let light = color(if name == "listening" { Tone::Warning } else { tone });
            let m = draw(&pose(state, 0., 0., true), 0., 0., 128.);
            let mut out = Vec::new();
            for y in 0..128 {
                for x in 0..128 {
                    let at = y * m.size + x;
                    out.extend(m.shade(at, light));
                    out.push((m.alpha[at] * 255.).round() as u8);
                }
            }
            std::fs::write(format!("{dir}/{i}-{name}.rgba"), out).unwrap();
        }
    }

    #[test]
    fn every_face_has_two_mirrored_eyes_inside_the_visor() {
        use GateState::*;
        for state in [Idle, Working, Happy, Worried, Resting] {
            let m = draw(&pose(state, 0., 0., false), 0., 0., 96.);
            let lit = |x: usize, y: usize| m.eyes[y * m.size + x] > 0.5;
            let count = |from: usize, to: usize| (0..96).flat_map(|y| (from..to).map(move |x| (x, y))).filter(|&(x, y)| lit(x, y)).count();
            let (left, right) = (count(0, 48), count(48, 96));
            assert!(left > 60 && left.abs_diff(right) <= 6, "{state:?}: {left} {right}");
            for y in 0..96 {
                for x in 0..96 {
                    assert!(!lit(x, y) || m.alpha[y * m.size + x] > 0.99, "{state:?}: an eye outside the helmet at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn companion_preferences_survive_roundtrip() {
        for c in [Companion::Moving, Companion::Still, Companion::Hidden] {
            assert_eq!(Companion::parse(c.word()), Some(c));
        }
        assert!(!Companion::Hidden.shown());
        assert_eq!(Companion::parse("Yes"), Some(Companion::Moving));
        assert_eq!(Companion::parse("off"), Some(Companion::Hidden));
        assert_eq!(Companion::parse("maybe"), None);
    }
}
#[cfg(test)]
mod raster_tests {
    use super::*;
    #[test]
    fn visor_eyes_and_microphone_in_the_actual_sprite() {
        let eyes = color(Tone::Neutral);
        let m = draw(&Pose::idle(), 0., 0., 96.);
        assert_eq!(m.shade(49 * m.size + 38, eyes), eyes);
        assert_eq!(m.shade(49 * m.size + 58, eyes), eyes);
        assert_eq!(m.shade(49 * m.size + 48, eyes), BG_PRIMARY);
        let bright = |level| {
            draw(&pose(GateState::Voice, 1., level, false), 0.25, 0.5, 32.)
                .eyes
                .iter()
                .sum::<f32>()
        };
        assert!(bright(1.) > bright(0.) * 1.6);
    }
}
