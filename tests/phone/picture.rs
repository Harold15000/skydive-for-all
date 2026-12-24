//! What there is in a picture, for the tests: it reads the JPEGs that `jpeg-encoder` writes, which are those of the made-up phone and those
//! that the app gives. The app has a reader of its own, and what that one gets wrong is seen here.

use std::array::from_fn;
use std::f32::consts::PI;

pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Red, green and blue.
    pixels: Vec<[u8; 3]>,
}

/// JPEG changes the colours a little.
pub fn is_alike(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 24)
}

/// How many codes there are of each length, and what they stand for.
#[derive(Clone, Default)]
struct Codes {
    many: [usize; 16],
    values: Vec<u8>,
}

/// The brightness, or one of the two colours.
#[derive(Clone, Default)]
struct Plane {
    /// How many blocks it has, across and down, in each piece of the picture.
    blocks: (usize, usize),
    factors: usize,
    first_codes: usize,
    codes: usize,
    last: i32,
    wide: usize,
    values: Vec<f32>,
}

struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn take(&mut self, many: u8) -> i32 {
        (0..many).fold(0, |value, _| {
            let bit = self.bytes.get(self.at / 8).map_or(1, |byte| byte >> (7 - self.at % 8) & 1);
            self.at += 1;
            value << 1 | i32::from(bit)
        })
    }

    fn value(&mut self, codes: &Codes) -> u8 {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for many in codes.many {
            code = code << 1 | self.take(1) as usize;
            first <<= 1;
            if code < first + many {
                return codes.values[index + code - first];
            }
            (index, first) = (index + many, first + many);
        }
        panic!("the picture has a code that is in none of its tables");
    }

    /// A number of so many bits. The negative ones begin with a zero.
    fn number(&mut self, bits: u8) -> i32 {
        let value = self.take(bits);
        if bits > 0 && value < 1 << (bits - 1) { value - (1 << bits) + 1 } else { value }
    }
}

fn two(bytes: &[u8]) -> usize {
    usize::from(bytes[0]) << 8 | usize::from(bytes[1])
}

/// Where each of the 64 numbers of a block goes: they come in diagonals, up and down.
fn order() -> [usize; 64] {
    let mut all: [usize; 64] = from_fn(|n| n);
    all.sort_by_key(|n| {
        let (x, y) = (n % 8, n / 8);
        (x + y, if (x + y) % 2 == 0 { x } else { y })
    });
    all
}

impl Picture {
    pub fn read(jpeg: &[u8]) -> Picture {
        let (mut factors, mut codes) = (vec![[0_f32; 64]; 4], vec![Codes::default(); 32]);
        let (mut size, mut planes, mut at) = ((0, 0), Vec::new(), 2);
        loop {
            let (kind, length) = (jpeg[at + 1], two(&jpeg[at + 2..]));
            let mut part = &jpeg[at + 4..at + 2 + length];
            at += 2 + length;
            match kind {
                0xDB => {
                    while let Some((&which, rest)) = part.split_first() {
                        factors[usize::from(which)] = from_fn(|n| f32::from(rest[n]));
                        part = &rest[64..];
                    }
                }
                0xC4 => {
                    while let Some((&which, rest)) = part.split_first() {
                        let many: [usize; 16] = from_fn(|n| usize::from(rest[n]));
                        let (values, rest) = rest[16..].split_at(many.iter().sum());
                        codes[usize::from(which)] = Codes { many, values: values.to_vec() };
                        part = rest;
                    }
                }
                0xC0 => {
                    size = (two(&part[3..]), two(&part[1..]));
                    let plane = |p: &[u8]| {
                        Plane { blocks: (usize::from(p[1] >> 4), usize::from(p[1] & 15)), factors: usize::from(p[2]), ..Plane::default() }
                    };
                    planes = part[6..].chunks(3).map(plane).collect();
                }
                0xDA => {
                    for (plane, p) in planes.iter_mut().zip(part[1..].chunks(2)) {
                        (plane.first_codes, plane.codes) = (usize::from(p[1] >> 4), 16 + usize::from(p[1] & 15));
                    }
                    break;
                }
                0xE0..=0xEF | 0xFE => {}
                _ => panic!("the picture has something that nobody here writes: {kind:x}"),
            }
        }
        // After a byte of all ones there is an empty one, so that nobody takes it for a mark.
        let bytes = jpeg[at..].windows(2).filter(|w| *w != [0xFF, 0]).map(|w| w[1]);
        let bits = Bits { bytes: jpeg[at..=at].iter().copied().chain(bytes).collect(), at: 0 };
        Picture::draw(size, planes, bits, &factors, &codes)
    }

    fn draw((width, height): (usize, usize), mut planes: Vec<Plane>, mut bits: Bits, factors: &[[f32; 64]], codes: &[Codes]) -> Picture {
        let order = order();
        let wave: [[f32; 8]; 8] = from_fn(|x| {
            from_fn(|n| if n == 0 { 0.125_f32.sqrt() } else { 0.5 * ((2 * x + 1) as f32 * n as f32 * PI / 16.0).cos() })
        });
        let most = planes.iter().fold((1, 1), |most, p| (p.blocks.0.max(most.0), p.blocks.1.max(most.1)));
        let (across, down) = (width.div_ceil(8 * most.0), height.div_ceil(8 * most.1));
        for plane in &mut planes {
            plane.wide = across * plane.blocks.0 * 8;
            plane.values = vec![0.0; plane.wide * down * plane.blocks.1 * 8];
        }
        for piece in 0..across * down {
            for plane in &mut planes {
                for n in 0..plane.blocks.0 * plane.blocks.1 {
                    let mut block = [0.0; 64];
                    let size = bits.value(&codes[plane.first_codes]);
                    plane.last += bits.number(size);
                    block[0] = plane.last as f32 * factors[plane.factors][0];
                    let mut k = 1;
                    while k < 64 {
                        let value = bits.value(&codes[plane.codes]);
                        let (skipped, size) = (usize::from(value >> 4), value & 15);
                        if size == 0 && skipped < 15 {
                            break;
                        }
                        k += skipped;
                        block[order[k]] = bits.number(size) as f32 * factors[plane.factors][k];
                        k += 1;
                    }
                    // First along each row of waves, then down.
                    let rows: [[f32; 8]; 8] = from_fn(|v| from_fn(|x| (0..8).map(|u| block[v * 8 + u] * wave[x][u]).sum()));
                    let left = (piece % across * plane.blocks.0 + n % plane.blocks.0) * 8;
                    let top = (piece / across * plane.blocks.1 + n / plane.blocks.0) * 8;
                    for (x, y) in (0..64).map(|n| (n % 8, n / 8)) {
                        plane.values[(top + y) * plane.wide + left + x] = (0..8).map(|v| rows[v][x] * wave[y][v]).sum();
                    }
                }
            }
        }
        let value = |plane: &Plane, x: usize, y: usize| plane.values[y * plane.blocks.1 / most.1 * plane.wide + x * plane.blocks.0 / most.0];
        let colour = |n: usize| {
            let [light, blue, red] = from_fn(|p| value(&planes[p], n % width, n / width));
            let light = light + 128.0;
            [light + 1.402 * red, light - 0.344 * blue - 0.714 * red, light + 1.772 * blue].map(|c| c.round() as u8)
        };
        Picture { width, height, pixels: (0..width * height).map(colour).collect() }
    }

    pub fn at(&self, x: f64, y: f64) -> [u8; 3] {
        self.pixels[y as usize * self.width + x as usize]
    }

    /// What there is in this part, `[x, y, w, h]`.
    pub fn part(&self, [x, y, w, h]: [f64; 4]) -> Vec<[u8; 3]> {
        let rows = (y.max(0.0) as usize)..((y + h) as usize).min(self.height);
        let columns = (x.max(0.0) as usize)..((x + w) as usize).min(self.width);
        rows.flat_map(|y| self.pixels[y * self.width..][columns.clone()].iter().copied()).collect()
    }

    pub fn all(&self) -> &[[u8; 3]] {
        &self.pixels
    }
}
