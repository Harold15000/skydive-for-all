//! The sign of the app: a drop with light inside, whose corner points. It is a formula and not a picture, the hull of two circles,
//! and everything that is painted of it depends on how far each point is from its edge. Its light says what the app is doing: all
//! the capsules use the same poses. When it comes to rest it breathes twice and then stays still, without a timer; `Still` never
//! moves.

use std::f64::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::core::pen::is_light;
use crate::run::hud::Tone;

/// What the light of the drop says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GateState {
    /// Ready: a calm light at its foot.
    #[default]
    Idle,
    /// The light goes round it.
    Thinking,
    /// It presses, and a ring opens where its corner touches.
    Working,
    /// Listening: it fills with the real microphone level.
    Voice,
    /// A task ended well: full of light.
    Happy,
    /// A task failed: the light is out.
    Worried,
    /// Paused or stopped by the user: grey.
    Resting,
}

impl GateState {
    pub const ALL: [GateState; 7] = [
        GateState::Idle,
        GateState::Voice,
        GateState::Thinking,
        GateState::Working,
        GateState::Happy,
        GateState::Worried,
        GateState::Resting,
    ];

    /// Its name for whoever draws it by itself: the page of the settings and the app of the phone.
    pub fn word(self) -> &'static str {
        match self {
            GateState::Idle => "idle",
            GateState::Voice => "listening",
            GateState::Thinking => "thinking",
            GateState::Working => "working",
            GateState::Happy => "happy",
            GateState::Worried => "worried",
            GateState::Resting => "resting",
        }
    }

    pub fn of(word: &str) -> Option<GateState> {
        GateState::ALL.into_iter().find(|state| state.word() == word)
    }

    /// Whether it is different from one moment to the next, `ms` after it began.
    fn moves(self, ms: f64) -> bool {
        match self {
            GateState::Thinking | GateState::Working | GateState::Voice => true,
            GateState::Idle => ms < BREATHS * BREATH_MS,
            GateState::Happy | GateState::Worried | GateState::Resting => ms < TURN_MS,
        }
    }
}

/// How the drop is shown: `companion` in the configuration and in the capsule menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Companion {
    #[default]
    Moving,
    /// No motion, as with `prefers-reduced-motion`: each state is a still light.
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

/// The only colour of the app: what is on, what goes on and what is pointed at.
pub(crate) const BLUE: [u8; 3] = [15, 111, 255];

/// The square of the drop in the capsule, in points. The drop takes up three quarters of it: the rest is for its shadow.
pub const SIZE: f64 = 44.0;
pub const FRAME_MS: f64 = 42.0;
/// Breathing is so slow that it needs half the frames.
const SLOW_FRAME_MS: f64 = 84.0;

/// From one state to the next.
const TURN_MS: f64 = 500.0;
const BREATH_MS: f64 = 5_000.0;
/// How many times it breathes when it comes to rest.
const BREATHS: f64 = 2.0;
/// The light goes round once in this long.
const ROUND_MS: f64 = 2_200.0;
/// And it presses once in this one.
const BEAT_MS: f64 = 1_150.0;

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

/// Slow at both ends.
pub(crate) fn smooth(k: f64) -> f64 {
    let k = k.clamp(0.0, 1.0);
    if k < 0.5 { 4.0 * k * k * k } else { 1.0 - (2.0 - 2.0 * k).powi(3) / 2.0 }
}

pub(crate) fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// What the drop looks like at a moment.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    /// How wide and soft the light at its edge is.
    light: f64,
    /// How much of it is also on the side where the light does not come from.
    even: f64,
    /// Where the light is, in degrees clockwise from the right.
    from: f64,
    /// How seen the light is: 0 is out.
    glow: f64,
    /// How much light there is all over.
    fill: f64,
    /// Its size.
    scale: f64,
    /// How open the ring at its corner is, from 0 to 1. There is none at either end.
    ring: f64,
    /// Its colour: 0 is grey.
    colour: f64,
    /// The voice that goes out of it, and how far its waves are on their way.
    echo: f64,
    wave: f64,
}

impl Pose {
    pub fn idle() -> Self {
        Self { light: 0.72, even: 0.12, from: 45.0, glow: 1.0, fill: 0.0, scale: 1.0, ring: 0.0, colour: 1.0, echo: 0.0, wave: 0.0 }
    }

    /// The one that points at something: small, so with less light.
    pub fn pointing() -> Self {
        Self { light: 0.3, even: 0.06, ..Self::idle() }
    }

    /// Between this one and `to`: what is seen when a state gives way to another. The light goes the shortest way.
    fn towards(&self, to: &Pose, k: f64) -> Pose {
        let k = smooth(k);
        let between = |a: f64, b: f64| lerp(a, b, k);
        let turn = (to.from - self.from + 180.0).rem_euclid(360.0) - 180.0;
        Pose {
            light: between(self.light, to.light),
            even: between(self.even, to.even),
            from: self.from + turn * k,
            glow: between(self.glow, to.glow),
            fill: between(self.fill, to.fill),
            scale: between(self.scale, to.scale),
            // A ring that is opening does not close again.
            ring: to.ring,
            colour: between(self.colour, to.colour),
            echo: between(self.echo, to.echo),
            wave: to.wave,
        }
    }
}

/// The drop `t` ms after its state began.
pub fn pose(state: GateState, t: f64, amplitude: f64, still: bool) -> Pose {
    let t = t.max(0.0);
    let rest = Pose::idle();
    // Whoever talks while it works sees that it hears them: the waves go out of it too.
    let over = |work: Pose| {
        let voice = pose(GateState::Voice, t, amplitude, false);
        Pose { even: work.even.max(0.65 * voice.echo), echo: voice.echo, wave: voice.wave, ..work }
    };
    match state {
        GateState::Idle if still || t >= BREATHS * BREATH_MS => rest,
        GateState::Idle => Pose { light: rest.light + 0.07 * (TAU * t / BREATH_MS).sin(), ..rest },
        GateState::Voice => {
            let level = if still { 0.75 } else { amplitude.clamp(0.0, 1.0) };
            let wave = if still { 0.5 } else { (t * 0.0009).fract() };
            Pose {
                light: 0.75 + 0.75 * level,
                even: 0.35 + 0.65 * level,
                scale: 1.0 + 0.025 * level,
                echo: level,
                // In silence there are none, and nothing new to paint.
                wave: if level > ECHO_SEEN { wave } else { 0.0 },
                ..rest
            }
        }
        GateState::Thinking if still => Pose { light: 1.05, even: 0.0, from: 225.0, ..rest },
        GateState::Thinking => over(Pose { light: 1.05, even: 0.0, from: 45.0 + 360.0 * (t / ROUND_MS).fract(), ..rest }),
        // Half way: pressed, and with its ring open.
        GateState::Working if still => Pose { light: 1.05, scale: 0.95, ring: 0.5, ..rest },
        GateState::Working => {
            let k = (t / BEAT_MS).fract();
            let press = if k > 0.42 && k < 0.66 { ((k - 0.42) / 0.24 * TAU / 2.0).sin() } else { 0.0 };
            over(Pose { light: 0.85 + 0.3 * press, scale: 1.0 - 0.1 * press, ring: ((k - 0.5) / 0.5).max(0.0), ..rest })
        }
        GateState::Happy => Pose { light: 1.3, even: 0.95, fill: 0.2, ..rest },
        GateState::Worried => Pose { light: 0.2, even: 0.0, glow: 0.3, colour: 0.55, ..rest },
        GateState::Resting => Pose { light: 0.35, even: 0.2, colour: 0.0, ..rest },
    }
}

const ECHO_SEEN: f64 = 0.01;
const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// A drop: a large circle, a small one at its corner, up and to the left, and what is between them.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    body: f32,
    tip: f32,
    reach: f32,
    off: f32,
}

impl Shape {
    /// The one that is `across` wide, around the origin.
    pub(crate) fn new(across: f32) -> Shape {
        let k = across / 65.0;
        Shape { body: 30.5 * k, tip: 8.4 * k, reach: 36.6 * k, off: 2.5 * k }
    }

    /// Where its corner is, on both axes.
    pub(crate) fn corner(&self) -> f32 {
        self.off - (self.reach + self.tip) * DIAGONAL
    }

    /// How far a point is from its edge: negative inside.
    pub(crate) fn distance(&self, x: f32, y: f32) -> f32 {
        // The slope of the straight sides, from how much smaller the corner is.
        const SIN: f32 = (30.5 - 8.4) / 36.6;
        const COS: f32 = 0.797_113;
        let (x, y) = (x - self.off, y - self.off);
        let (along, aside) = (-(x + y) * DIAGONAL, ((x - y) * DIAGONAL).abs());
        let side = COS * along - SIN * aside;
        if side < 0.0 {
            aside.hypot(along) - self.body
        } else if side > COS * self.reach {
            aside.hypot(along - self.reach) - self.tip
        } else {
            aside * COS + along * SIN - self.body
        }
    }
}

/// How much is seen of a blurred edge, at `x` times its blur from it.
pub(crate) fn soft(x: f32) -> f32 {
    if x <= -4.0 {
        0.0
    } else if x >= 4.0 {
        1.0
    } else {
        1.0 / (1.0 + (-(0.070_56 * x * x + 1.597_6) * x).exp())
    }
}

/// What a line of `width` covers of a pixel, `off` from its middle. All in pixels.
pub(crate) fn line(off: f32, width: f32) -> f32 {
    (width / 2.0 + 0.5 - off.abs()).clamp(0.0, width.min(1.0))
}

type Rgb = [f32; 3];

const fn rgb(hex: u32) -> Rgb {
    [(hex >> 16 & 255) as f32 / 255.0, (hex >> 8 & 255) as f32 / 255.0, (hex & 255) as f32 / 255.0]
}

fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}

/// Paints `color` over a premultiplied pixel.
pub(crate) fn over(px: &mut [f32; 4], color: Rgb, alpha: f32) {
    for (v, c) in px.iter_mut().zip([color[0], color[1], color[2], 1.0]) {
        *v = c * alpha + *v * (1.0 - alpha);
    }
}

/// A painted square: red, green, blue and how opaque, the colours times that.
pub struct Picture {
    pub left: i32,
    pub top: i32,
    pub size: usize,
    pub px: Vec<[f32; 4]>,
}

impl Picture {
    /// As the systems want it: blue, green, red and how opaque.
    pub fn bgra(&self) -> Vec<u8> {
        self.px.iter().flat_map(|p| [p[2], p[1], p[0], p[3]].map(byte)).collect()
    }
}

/// What a picture has around the drop, as a part of what the drop takes: the furthest of its echoes.
const ROOM: f64 = 0.16;

/// The still light of a state, for whoever shows it as a picture: a square with red, green, blue and how opaque, with a drop of
/// `side` pixels in the middle.
pub fn picture(state: GateState, side: f64) -> Vec<u8> {
    let at = side * ROOM;
    let size = (side + 2.0 * at).round() as usize;
    let painted = draw(&pose(state, 0.0, 0.0, true), at, at, side);
    let mut out = vec![0; size * size * 4];
    for (i, p) in painted.px.iter().enumerate().filter(|(_, p)| p[3] > 0.0) {
        let (x, y) = (painted.left + (i % painted.size) as i32, painted.top + (i / painted.size) as i32);
        if (0..size as i32).contains(&x) && (0..size as i32).contains(&y) {
            let to = (y as usize * size + x as usize) * 4;
            out[to..to + 4].copy_from_slice(&[byte(p[0] / p[3]), byte(p[1] / p[3]), byte(p[2] / p[3]), byte(p[3])]);
        }
    }
    out
}

pub(crate) fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The drop in the square of `side` pixels at `x`, `y`. What it throws around (its shadow and the voice) can go past that square.
pub fn draw(p: &Pose, x: f64, y: f64, side: f64) -> Picture {
    let margin = side * if p.echo > ECHO_SEEN { ROOM } else { 0.04 };
    let (left, top) = ((x - margin).floor() as i32, (y - margin).floor() as i32);
    let size = (side + 2.0 * margin).ceil() as usize + 1;
    let mut picture = Picture { left, top, size, px: vec![[0.0; 4]; size * size] };
    // The square is 100 units across, with the drop in its middle.
    let q = (side / 100.0) as f32;
    let paint = Paint::new(p, q);
    for (row, line) in picture.px.chunks_exact_mut(size).enumerate() {
        let v = ((f64::from(top) + row as f64 + 0.5 - y) as f32) / q - 50.0;
        for (col, px) in line.iter_mut().enumerate() {
            let u = ((f64::from(left) + col as f64 + 0.5 - x) as f32) / q - 50.0;
            paint.at(u, v, px);
        }
    }
    picture
}

/// What is the same for all the pixels of a pose.
struct Paint {
    /// Pixels in a unit: the drop is 74 across.
    q: f32,
    drop: Shape,
    deep: Rgb,
    mid: Rgb,
    pale: Rgb,
    outline: Rgb,
    shadow: Rgb,
    shade: f32,
    fill: f32,
    glow: f32,
    even: f32,
    /// Half the width of the light, and its blur.
    wide: f32,
    blur: f32,
    towards: (f32, f32),
    /// How far out each wave of the voice is, its width and how opaque.
    echoes: [(f32, f32, f32); 3],
    has_echoes: bool,
    /// The ring: its radius, its width and how opaque.
    ring: Option<(f32, f32, f32)>,
}

const LIT: Rgb = rgb(0x2c8aff);

impl Paint {
    fn new(p: &Pose, q: f32) -> Paint {
        let tint = |grey: u32, full: u32| mix(rgb(grey), rgb(full), p.colour as f32);
        let turn = p.from.to_radians();
        let echoes = [0.0, 1.0, 2.0].map(|i| {
            let k = (i + p.wave) / 3.0;
            let out = 3.0 + 23.0 * k * (0.55 + 0.45 * p.echo);
            (out as f32, (1.5 - k) as f32, (0.5 * p.echo * (1.0 - k) * (6.0 * k).min(1.0)) as f32)
        });
        Paint {
            q,
            drop: Shape::new((74.0 * p.scale) as f32),
            deep: tint(0x8a93a1, 0x0b52ea),
            mid: tint(0xaeb6c1, 0x2c8aff),
            pale: tint(0xd5dae1, 0x9bd6ff),
            outline: tint(0x9aa3b0, 0x3f8dfa),
            shadow: tint(0x5b6472, 0x0b46c8),
            shade: (0.24 + 0.06 * p.light) as f32,
            fill: p.fill as f32,
            glow: p.glow as f32,
            even: p.even as f32,
            wide: (5.5 + 5.5 * p.light) as f32,
            blur: (3.0 + 1.9 * p.light) as f32,
            towards: (turn.cos() as f32, turn.sin() as f32),
            echoes,
            has_echoes: p.echo > ECHO_SEEN,
            ring: (p.ring > 0.0 && p.ring < 1.0)
                .then(|| ((2.0 + 13.0 * smooth(p.ring)) as f32, (2.6 * (1.0 - p.ring) + 0.3) as f32, (1.0 - p.ring) as f32)),
        }
    }

    /// The pixel whose middle is at `x`, `y`, in units from the middle of the drop.
    fn at(&self, x: f32, y: f32, px: &mut [f32; 4]) {
        let q = self.q;
        let far = self.drop.distance(x, y);
        if self.has_echoes {
            for (out, width, alpha) in self.echoes {
                let seen = line((far - out) * q, width * q);
                if seen > 0.0 {
                    over(px, LIT, seen * alpha);
                }
            }
        }
        if let Some((radius, width, alpha)) = self.ring {
            let corner = self.drop.corner();
            let seen = line(((x - corner).hypot(y - corner) - radius) * q, width * q);
            if seen > 0.0 {
                over(px, LIT, seen * alpha);
            }
        }
        let inside = (0.5 - far * q).clamp(0.0, 1.0);
        if inside < 1.0 && far < 20.0 {
            over(px, self.shadow, self.shade * soft(-self.drop.distance(x, y - 5.5) / 4.6));
        }
        if inside > 0.0 {
            over(px, self.inner(x, y, far), inside);
        }
        let edge = line(far * q, 0.6 * q);
        if edge > 0.0 {
            over(px, self.outline, 0.38 * edge);
        }
    }

    /// Its colour inside: from its corner, deep, to its foot, pale, with the white light at the edge.
    fn inner(&self, x: f32, y: f32, far: f32) -> Rgb {
        let down = ((x + y + 66.0) / 134.0).clamp(0.0, 1.0);
        let mut color = if down < 0.46 { mix(self.deep, self.mid, down / 0.46) } else { mix(self.mid, self.pale, (down - 0.46) / 0.54) };
        if self.fill > 0.0 {
            color = mix(color, rgb(0xbfe6ff), self.fill);
        }
        let band = |half: f32, blur: f32| soft((far + half) / blur) - soft((far - half) / blur);
        let light = 1.0 - (1.0 - band(self.wide, self.blur)) * (1.0 - band(1.3, 1.3));
        if light <= 0.0 {
            return color;
        }
        // From the side where the light does not come from to the other one.
        let along = ((x * self.towards.0 + y * self.towards.1 + 28.9) / 56.1).clamp(0.0, 1.0);
        let half_way = 0.55 + 0.45 * self.even;
        let seen = if along < 0.48 {
            self.even + (half_way - self.even) * along / 0.48
        } else {
            half_way + (1.0 - half_way) * (along - 0.48) / 0.52
        };
        mix(color, [1.0; 3], light * seen * self.glow)
    }
}

/// The drop when it points at something: its corner is on the spot, its body down and to the right, and there is white around it.
pub(crate) struct Pointer {
    paint: Paint,
    casing: f32,
    around: Rgb,
    is_shaded: bool,
}

impl Pointer {
    /// `across` and `casing`: how big it is and how wide the white around it, in pixels. In another colour than the one of the app, it
    /// is as deep at its corner and as pale at its foot.
    pub(crate) fn new(across: f64, casing: f64, color: [u8; 3], is_shaded: bool) -> Pointer {
        let mut paint = Paint::new(&Pose::pointing(), (across / 74.0) as f32);
        if color != BLUE {
            let ink = color.map(|c| f32::from(c) / 255.0);
            (paint.deep, paint.mid) = (mix(ink, [0.0; 3], 0.24), mix(ink, [1.0; 3], 0.08));
            (paint.pale, paint.outline) = (mix(ink, [1.0; 3], 0.6), ink);
        }
        let around = if is_light(color) { [0.04, 0.05, 0.07] } else { [1.0; 3] };
        Pointer { paint, casing: casing as f32, around, is_shaded }
    }

    /// What there is at so many pixels from its corner.
    pub(crate) fn at(&self, x: f64, y: f64) -> [f32; 4] {
        let (q, corner) = (self.paint.q, self.paint.drop.corner());
        let (u, v) = (x as f32 / q + corner, y as f32 / q + corner);
        let far = self.paint.drop.distance(u, v) * q;
        let mut px = [0.0; 4];
        if self.is_shaded || far < self.casing + 0.5 {
            self.paint.at(u, v, &mut px);
            over(&mut px, self.around, line(far - self.casing / 2.0, self.casing));
        }
        px
    }
}

/// The states `companion …` can show.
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
                set_level(0.02 + 0.1 * (t * TAU / 1.3).sin().abs());
                crate::core::clock::sleep_ms(40.0);
            }
            set_level(0.0);
        });
}

/// What a capsule remembers about the drop between frames: when its state began, what it looked like and the voice amplitude.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    state: GateState,
    since: f64,
    /// What it looked like when the state changed, and the last time.
    before: Option<Pose>,
    last: Option<Pose>,
    voice: Follower,
}

impl Clock {
    fn enter(&mut self, state: GateState, now_ms: f64) {
        if state != self.state || self.since == 0.0 {
            self.state = state;
            self.since = now_ms;
            self.before = self.last;
        }
    }

    /// The pose for `state` at `now_ms`.
    pub fn pose(&mut self, state: GateState, now_ms: f64, still: bool) -> Pose {
        self.enter(state, now_ms);
        // With the microphone closed there is none.
        let level = self.voice.next(amplitude(), now_ms);
        let t = now_ms - self.since;
        let now = pose(state, t, level, still);
        let seen = match self.before.filter(|_| !still && t < TURN_MS) {
            Some(before) => before.towards(&now, t / TURN_MS),
            None => now,
        };
        self.last = Some(seen);
        seen
    }

    /// When `state` has to be painted again, if it moves: how long from now.
    pub fn next(&mut self, state: GateState, now_ms: f64, shown: Companion) -> Option<f64> {
        self.enter(state, now_ms);
        let t = now_ms - self.since;
        let moves = shown == Companion::Moving && state.moves(t);
        moves.then_some(if state == GateState::Idle && t >= TURN_MS { SLOW_FRAME_MS } else { FRAME_MS })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GateState::*;

    const ALL: [GateState; 7] = [Idle, Voice, Thinking, Working, Happy, Worried, Resting];

    /// The colour at a point of a drop of 100 pixels, over white.
    fn at(picture: &Picture, x: i32, y: i32) -> [f32; 3] {
        let p = picture.px[(y - picture.top) as usize * picture.size + (x - picture.left) as usize];
        std::array::from_fn(|i| p[i] + 1.0 - p[3])
    }

    fn drawn(state: GateState, ms: f64, level: f64) -> Picture {
        draw(&pose(state, ms, level, false), 0.0, 0.0, 100.0)
    }

    fn brightness(picture: &Picture) -> f32 {
        picture.px.iter().map(|p| p[0]).sum()
    }

    #[test]
    fn a_drop_is_two_circles_and_what_is_between_them() {
        let drop = Shape::new(65.0);
        let far = |x: f32, y: f32| drop.distance(x, y);
        // The middle of the large circle, its foot and the corner.
        assert!((far(2.5, 2.5) + 30.5).abs() < 1e-3);
        assert!(far(2.5, 2.5 + 30.5).abs() < 1e-3);
        assert!(far(drop.corner(), drop.corner()).abs() < 1e-3, "{}", far(drop.corner(), drop.corner()));
        assert!((far(drop.corner() - 3.0 * DIAGONAL, drop.corner() - 3.0 * DIAGONAL) - 3.0).abs() < 1e-3);
        // Between the two, the side is straight: it is outside of both circles and inside of the drop.
        let (x, y) = (2.5 - 18.0 * DIAGONAL - 19.0 * DIAGONAL, 2.5 - 18.0 * DIAGONAL + 19.0 * DIAGONAL);
        assert!(far(x, y) < 0.0, "{}", far(x, y));
        assert!((x - 2.5).hypot(y - 2.5) < 30.5 + 1.0);
        // The same on both sides, and without steps from one part to the next.
        for i in 0..200 {
            let turn = i as f32 / 200.0 * std::f32::consts::TAU;
            let (x, y) = (40.0 * turn.cos(), 40.0 * turn.sin());
            assert!((far(x, y) - far(y, x)).abs() < 1e-3);
            assert!((far(x, y) - far(x + 0.01, y)).abs() < 0.0101);
        }
    }

    #[test]
    fn it_is_deep_at_its_corner_and_pale_at_its_foot_and_nothing_is_cut() {
        let picture = drawn(Idle, 0.0, 0.0);
        let (corner, middle, foot) = (at(&picture, 24, 24), at(&picture, 48, 48), at(&picture, 76, 76));
        assert!(corner[0] < 0.3 && corner[2] > 0.85, "{corner:?}");
        assert!(middle[2] > 0.95 && middle[1] > corner[1], "{middle:?}");
        assert!(foot.iter().all(|c| *c > 0.85), "the light: {foot:?}");
        for (state, ms, level) in ALL.map(|s| (s, 700.0, 1.0)) {
            let picture = drawn(state, ms, level);
            let n = picture.size;
            let edge = (0..n).flat_map(|i| [i, (n - 1) * n + i, i * n, i * n + n - 1]);
            let most = edge.map(|i| picture.px[i][3]).fold(0.0, f32::max);
            assert!(most < 0.03, "{state:?}: {most}");
        }
    }

    #[test]
    fn each_state_has_a_light_of_its_own_also_without_motion() {
        let still: Vec<Vec<u8>> = ALL.map(|s| draw(&pose(s, 0.0, 0.0, true), 0.0, 0.0, 44.0).bgra()).to_vec();
        for (i, one) in still.iter().enumerate() {
            for (j, other) in still[..i].iter().enumerate() {
                let apart = |i: usize| one.get(i).zip(other.get(i)).map_or(0, |(a, b)| a.abs_diff(*b));
                // They can differ in size, for the waves of the voice.
                assert!(one.len() != other.len() || (0..one.len()).filter(|i| apart(*i) > 12).count() > 200, "{:?} and {:?}", ALL[i], ALL[j]);
            }
        }
        for state in ALL {
            assert_eq!(pose(state, 0.0, 0.0, true), pose(state, 330.0, 1.0, true));
        }
        // Paused is grey, and failed is not.
        let [r, _, b] = at(&drawn(Resting, 0.0, 0.0), 48, 48);
        assert!(b - r < 0.15, "{r} {b}");
        let [r, _, b] = at(&drawn(Worried, 0.0, 0.0), 48, 48);
        assert!(b - r > 0.3, "{r} {b}");
    }

    #[test]
    fn it_fills_with_the_voice_and_the_waves_go_out_of_it() {
        assert!(brightness(&drawn(Voice, 50.0, 1.0)) > brightness(&drawn(Voice, 50.0, 0.0)) * 1.05);
        // Outside of the drop there is something only while somebody talks, also over what it is doing.
        for state in [Voice, Thinking, Working] {
            let outside = |level: f64| {
                let p = drawn(state, 600.0, level);
                p.px[(50 - p.top) as usize * p.size..][..(8 - p.left) as usize].iter().map(|p| p[3]).fold(0.0, f32::max)
            };
            assert!(outside(1.0) > 0.1 && outside(0.0) < 0.01, "{state:?}: {} {}", outside(1.0), outside(0.0));
        }
        // In silence it is always the same, and there is nothing to paint.
        assert_eq!(pose(Voice, 50.0, 0.0, false), pose(Voice, 900.0, 0.0, false));
        assert_ne!(pose(Voice, 50.0, 0.5, false), pose(Voice, 900.0, 0.5, false));
    }

    #[test]
    fn at_rest_it_breathes_twice_and_then_costs_nothing() {
        let mut clock = Clock::default();
        let start = 1_000.0;
        clock.pose(Idle, start, false);
        assert!(clock.next(Idle, start + 2_000.0, Companion::Moving).is_some());
        assert_ne!(clock.pose(Idle, start + 1_250.0, false), Pose::idle());
        assert_eq!(clock.next(Idle, start + 10_000.0, Companion::Moving), None);
        assert_eq!(clock.pose(Idle, start + 10_000.0, false), Pose::idle());
        // It ends where it stays: nobody sees it stop.
        assert!((pose(Idle, 9_990.0, 0.0, false).light - Pose::idle().light).abs() < 0.002);
        for shown in [Companion::Still, Companion::Hidden] {
            assert_eq!(clock.next(Thinking, start + 10_500.0, shown), None);
        }
        // What ends stays still too, and what goes on does not.
        for (state, goes_on) in [(Happy, false), (Worried, false), (Resting, false), (Thinking, true), (Working, true), (Voice, true)] {
            let mut clock = Clock::default();
            assert!(clock.next(state, start, Companion::Moving).is_some(), "{state:?}");
            assert_eq!(clock.next(state, start + 60_000.0, Companion::Moving).is_some(), goes_on, "{state:?}");
        }
    }

    #[test]
    fn a_state_gives_way_to_the_next_without_a_jump() {
        let mut clock = Clock::default();
        let thinking = clock.pose(Thinking, 1_000.0, false);
        let mut last = clock.pose(Thinking, 2_000.0, false);
        assert_ne!(thinking, last);
        let mut most: f64 = 0.0;
        for i in 0..=60 {
            let now = clock.pose(Happy, 2_010.0 + 10.0 * f64::from(i), false);
            most = most.max((now.light - last.light).abs()).max((now.even - last.even).abs());
            last = now;
        }
        assert!(most < 0.08, "{most}");
        assert_eq!(last, pose(Happy, 0.0, 0.0, false));
        // The light does not go all the way round to get to its place.
        let near = Pose { from: 350.0, ..Pose::idle() }.towards(&Pose { from: 20.0, ..Pose::idle() }, 0.5);
        assert!((near.from - 365.0).abs() < 1e-6, "{}", near.from);
        // Without motion there is nothing in between.
        assert_eq!(clock.pose(Resting, 5_000.0, true), pose(Resting, 0.0, 0.0, true));
    }

    #[test]
    fn a_picture_has_the_drop_in_the_middle_with_its_own_colours() {
        for state in GateState::ALL {
            assert_eq!(GateState::of(state.word()), Some(state));
            let (side, all) = (132, picture(state, 100.0));
            assert_eq!(all.len(), side * side * 4, "{state:?}");
            let at = |x: usize, y: usize| <[u8; 4]>::try_from(&all[(y * side + x) * 4..][..4]).unwrap();
            assert!(at(66, 66)[3] == 255 && at(0, 0)[3] == 0 && at(131, 131)[3] == 0, "{state:?}");
            // At the edge of the drop the colour is not darker for being half there.
            let edge: Vec<&[u8]> = all.chunks_exact(4).filter(|px| (100..230).contains(&px[3])).collect();
            assert!(edge.len() > 20 && edge.iter().all(|px| px[2] > 110), "{state:?}: {edge:?}");
        }
        assert_eq!(GateState::of("asleep"), None);
    }

    /// The states for the README, for `tools/pictures.py`: `DROP_STATES` names a folder that gets one raw RGBA file for each one, a
    /// square of 264×264 pixels.
    #[test]
    #[ignore]
    fn state_pictures() {
        let Ok(dir) = std::env::var("DROP_STATES") else { return };
        for (i, state) in GateState::ALL.into_iter().enumerate() {
            std::fs::write(format!("{dir}/{i}-{}.rgba", state.word()), picture(state, 200.0)).unwrap();
        }
    }

    /// What a frame costs in the capsule, at 100 % and at 200 %.
    #[test]
    #[ignore]
    fn what_a_frame_costs() {
        for (state, level) in [(Idle, 0.0), (Thinking, 0.0), (Working, 0.0), (Voice, 0.8)] {
            for scale in [1.0, 2.0] {
                let started = std::time::Instant::now();
                for i in 0..200 {
                    std::hint::black_box(draw(&pose(state, 10.0 * f64::from(i), level, false), 6.0, 6.0, SIZE * scale));
                }
                eprintln!("{state:?} at {scale}: {:.0} µs", started.elapsed().as_micros() as f64 / 200.0);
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
