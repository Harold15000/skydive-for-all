//! The pictures of the phone: baseline JPEG, as iOS writes it.
//!
//! What comes in is not trusted. A picture that is odd, broken or cut short is an error, and never takes more memory than what its own
//! bytes can fill.

use std::f32::consts::{PI, SQRT_2};

use crate::core::screen::Bgra;

/// More than any phone or tablet has.
const MOST_PIXELS: usize = 16_000_000;
/// A block is a square of eight by eight.
const SIDE: usize = 8;
/// The codes of up to this many bits, which are almost all that come, are found at the first look.
const SHORT: usize = 9;

const CUT_SHORT: &str = "the picture is cut short";
const BROKEN: &str = "the picture is broken";
const ODD: &str = "the picture is of a kind that iOS does not write";

/// The numbers of a block, or its pixels.
type Block = [f32; SIDE * SIDE];

/// The picture. An odd or broken one is an error, never a panic.
pub fn decode(bytes: &[u8]) -> Result<Bgra, String> {
    let mut file = File { bytes, at: 0 };
    if file.take(2)? != [0xFF, 0xD8] {
        return Err("it is not a JPEG".into());
    }
    let (mut tables, mut picture, mut every) = (Tables::default(), None, 0);
    loop {
        match file.marker()? {
            0xC0 | 0xC1 if picture.is_none() => picture = Some(Picture::new(file.segment()?, bytes.len())?),
            0xC4 => tables.add_codes(file.segment()?)?,
            0xDB => tables.add_factors(file.segment()?)?,
            0xDD => every = file.segment()?.get(..2).map(number).ok_or(BROKEN)?,
            0xDA => {
                let header = file.segment()?;
                let picture = picture.as_mut().ok_or(BROKEN)?;
                file.at = picture.scan(header, &tables, every, Bits { bytes, at: file.at, held: 0, count: 0 })?;
            }
            0xD9 => return picture.ok_or(BROKEN)?.in_colour(),
            // Adobe's own, for the colours that are not kept as the rest do.
            0xEE if file.segment()?.get(11) == Some(&0) => return Err(ODD.into()),
            0xEE => {}
            // What an app says of the picture, and comments.
            0xE0..=0xEF | 0xFE => drop(file.segment()?),
            _ => return Err(ODD.into()),
        }
    }
}

fn number(two: &[u8]) -> usize {
    usize::from(two[0]) << 8 | usize::from(two[1])
}

/// The file, from what is still to be read.
struct File<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> File<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let taken = self.bytes.get(self.at..self.at + count).ok_or(CUT_SHORT)?;
        self.at += count;
        Ok(taken)
    }

    /// The next marker. There can be any number of 0xFF before it.
    fn marker(&mut self) -> Result<u8, String> {
        if self.take(1)? != [0xFF] {
            return Err(BROKEN.into());
        }
        loop {
            match self.take(1)?[0] {
                0xFF => {}
                0 => return Err(BROKEN.into()),
                marker => return Ok(marker),
            }
        }
    }

    /// What goes with a marker.
    fn segment(&mut self) -> Result<&'a [u8], String> {
        let length = number(self.take(2)?);
        self.take(length.checked_sub(2).ok_or(BROKEN)?)
    }
}

/// Where each number of a block goes, in the order that they come in: by its diagonals, back and forth. Rows and columns are changed
/// over: the transform needs that done once, and here it is free.
const PLACES: [usize; SIDE * SIDE] = {
    let (mut places, mut n, mut diagonal) = ([0; SIDE * SIDE], 0, 0);
    while diagonal < 2 * SIDE - 1 {
        let mut i = 0;
        while i <= diagonal {
            let (row, column) = if diagonal % 2 == 0 { (diagonal - i, i) } else { (i, diagonal - i) };
            if row < SIDE && column < SIDE {
                places[n] = column * SIDE + row;
                n += 1;
            }
            i += 1;
        }
        diagonal += 1;
    }
    places
};

#[derive(Default)]
struct Tables {
    /// What each number of a block has to be multiplied by, with what the transform leaves for here.
    factors: [Option<Block>; 4],
    /// The codes for the first number of each block, and the ones for the rest.
    codes: [[Option<Codes>; 4]; 2],
}

impl Tables {
    fn add_factors(&mut self, mut rest: &[u8]) -> Result<(), String> {
        let weight = |n: usize| if n == 0 { 1.0 } else { (n as f32 * PI / 16.0).cos() * SQRT_2 };
        while let Some((head, after)) = rest.split_first() {
            let (is_wide, table) = (head >> 4 == 1, self.factors.get_mut(usize::from(head & 15)).ok_or(BROKEN)?);
            let (values, after) = after.split_at_checked(if is_wide { 128 } else { 64 }).ok_or(BROKEN)?;
            *table = Some(std::array::from_fn(|n| {
                let value = if is_wide { number(&values[2 * n..]) } else { usize::from(values[n]) };
                value as f32 * weight(PLACES[n] / SIDE) * weight(PLACES[n] % SIDE) / SIDE as f32
            }));
            rest = after;
        }
        Ok(())
    }

    fn add_codes(&mut self, mut rest: &[u8]) -> Result<(), String> {
        while let Some((head, after)) = rest.split_first() {
            let (kind, index) = (usize::from(head >> 4), usize::from(head & 15));
            let table = self.codes.get_mut(kind).and_then(|tables| tables.get_mut(index)).ok_or(BROKEN)?;
            let (counts, after) = after.split_at_checked(16).ok_or(BROKEN)?;
            let (symbols, after) = after.split_at_checked(counts.iter().map(|n| usize::from(*n)).sum()).ok_or(BROKEN)?;
            // In a picture of eight bits, no number takes more than these.
            let most = if kind == 0 { 11 } else { 10 };
            if symbols.iter().any(|s| if kind == 0 { *s > most } else { s & 15 > most }) {
                return Err(BROKEN.into());
            }
            *table = Some(Codes::new(counts, symbols).ok_or(BROKEN)?);
            rest = after;
        }
        Ok(())
    }
}

/// A table of Huffman codes.
struct Codes {
    /// By the next bits: how long the code is, and its symbol. No length: it is one of the long ones.
    short: [(u8, u8); 1 << SHORT],
    /// By length: what the codes are below of, as the next sixteen bits, and what to add to a code for its place in `symbols`.
    long: [(u32, i32); 17],
    symbols: Vec<u8>,
}

impl Codes {
    /// `counts`: how many codes there are of each length, from 1 bit to 16.
    fn new(counts: &[u8], symbols: &[u8]) -> Option<Codes> {
        let mut codes = Codes { short: [(0, 0); 1 << SHORT], long: [(0, 0); 17], symbols: symbols.to_vec() };
        let (mut code, mut place) = (0usize, 0usize);
        for (length, count) in (1..).zip(counts) {
            codes.long[length].1 = place as i32 - code as i32;
            for symbol in &symbols[place..place + usize::from(*count)] {
                if length <= SHORT {
                    let same = 1 << (SHORT - length);
                    codes.short.get_mut(code * same..(code + 1) * same)?.fill((length as u8, *symbol));
                }
                code += 1;
            }
            place += usize::from(*count);
            // More codes than there can be of that length.
            if code > 1 << length {
                return None;
            }
            codes.long[length].0 = (code << (16 - length)) as u32;
            code <<= 1;
        }
        Some(codes)
    }
}

/// The bits of a scan. Here what is wrong is None: they are looked at a million times in a picture.
struct Bits<'a> {
    bytes: &'a [u8],
    /// The first byte that has not been taken.
    at: usize,
    /// The bits that have been taken and not used, from the highest down, and how many there are.
    held: u64,
    count: u32,
}

impl Bits<'_> {
    /// Takes as many as there is room for, up to the end of the scan.
    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(byte) = self.bytes.get(self.at) else { return };
            // An 0xFF of the picture has a zero behind it. The rest are markers.
            if *byte == 0xFF && self.bytes.get(self.at + 1) != Some(&0) {
                return;
            }
            self.at += if *byte == 0xFF { 2 } else { 1 };
            self.held |= u64::from(*byte) << (56 - self.count);
            self.count += 8;
        }
    }

    fn drop_bits(&mut self, count: u32) -> Option<()> {
        self.count = self.count.checked_sub(count)?;
        self.held <<= count;
        Some(())
    }

    /// What the next code stands for. After it, there is still room for the number that goes with it.
    #[inline]
    fn symbol(&mut self, codes: &Codes) -> Option<u8> {
        if self.count < 32 {
            self.fill();
        }
        let next = (self.held >> 48) as u32;
        let (length, symbol) = codes.short[(next >> (16 - SHORT)) as usize];
        if length > 0 {
            self.drop_bits(u32::from(length))?;
            return Some(symbol);
        }
        let length = (SHORT + 1..=16).find(|length| next < codes.long[*length].0)?;
        self.drop_bits(length as u32)?;
        codes.symbols.get(((next >> (16 - length)) as i32 + codes.long[length].1) as usize).copied()
    }

    /// A number of this many bits. Half of them, the ones that begin with a zero, are the negative ones.
    #[inline]
    fn number(&mut self, size: u32) -> Option<i32> {
        if size == 0 {
            return Some(0);
        }
        let bits = (self.held >> (64 - size)) as i32;
        self.drop_bits(size)?;
        Some(if bits < 1 << (size - 1) { bits - (1 << size) + 1 } else { bits })
    }

    /// The numbers of the next block. True: only the first one, so that the whole block is of one colour.
    fn block(&mut self, turn: &mut Turn, block: &mut Block) -> Option<bool> {
        block.fill(0.0);
        let size = self.symbol(turn.first)?;
        turn.last = turn.last.wrapping_add(self.number(u32::from(size))?);
        block[0] = turn.last as f32 * turn.factors[0];
        let (mut n, mut is_flat) = (1, true);
        while n < SIDE * SIDE {
            // How many zeros go before the next number, and how many bits it takes.
            let symbol = self.symbol(turn.rest)?;
            let (zeros, size) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if size == 0 && zeros < 15 {
                break;
            }
            n += zeros;
            if size > 0 {
                let place = *PLACES.get(n)?;
                block[place] = self.number(size)? as f32 * turn.factors[n];
                is_flat = false;
            }
            n += 1;
        }
        Some(is_flat)
    }

    /// Goes to the next marker.
    fn end(&mut self) {
        (self.held, self.count) = (0, 0);
        while self.bytes.get(self.at..self.at + 2).is_some_and(|two| two[0] != 0xFF || matches!(two[1], 0 | 0xFF)) {
            self.at += 1;
        }
    }

    /// Goes past one of the markers that divide a scan. They are numbered, so that a missing one shows.
    fn restart(&mut self, number: usize) -> Option<()> {
        self.end();
        let marker = self.bytes.get(self.at + 1)?;
        self.at += 2;
        (usize::from(*marker) == 0xD0 + number % 8).then_some(())
    }
}

/// One part of the picture, while a scan is read: its tables, and the first number of its last block, since each one says only how
/// much it changes.
struct Turn<'a> {
    part: usize,
    first: &'a Codes,
    rest: &'a Codes,
    factors: &'a Block,
    last: i32,
}

/// The light of the picture, or one of its two colours (a component).
struct Part {
    id: u8,
    /// How many blocks of it there are in each group (MCU), across and down.
    across: usize,
    down: usize,
    factors: usize,
    /// In blocks, with the ones that complete the last groups.
    columns: usize,
    rows: usize,
    samples: Vec<u8>,
    is_read: bool,
}

impl Part {
    fn put(&mut self, row: usize, column: usize, block: &mut Block, is_flat: bool) {
        let width = self.columns * SIDE;
        let lines = self.samples[(row * width + column) * SIDE..].chunks_mut(width);
        // The light is kept from -128 on.
        if is_flat {
            let sample = (block[0] + 128.5) as u8;
            return lines.take(SIDE).for_each(|line| line[..SIDE].fill(sample));
        }
        transform(block);
        for (line, values) in lines.zip(block.chunks_exact(SIDE)) {
            for (sample, value) in line.iter_mut().zip(values) {
                *sample = (*value + 128.5) as u8;
            }
        }
    }
}

/// From how much there is of each wave to the light of each pixel, but for the factors that are already in the tables: the transform of
/// Arai, Agui and Nakajima, as in `jidctflt.c` of libjpeg.
fn transform(block: &mut Block) {
    each_column(block);
    for row in 0..SIDE {
        for column in 0..row {
            block.swap(row * SIDE + column, column * SIDE + row);
        }
    }
    each_column(block);
}

fn each_column(b: &mut Block) {
    for i in 0..SIDE {
        let row = |n: usize| b[n * SIDE + i];
        let (sum, difference) = (row(0) + row(4), row(0) - row(4));
        let pair = row(2) + row(6);
        let cross = (row(2) - row(6)) * SQRT_2 - pair;
        let even = [sum + pair, difference + cross, difference - cross, sum - pair];

        let (down, up) = (row(5) - row(3), row(1) - row(7));
        let (inner, outer) = (row(5) + row(3), row(1) + row(7));
        let both = (down + up) * 1.847_759_1;
        let first = outer + inner;
        let second = both - down * 2.613_126 - first;
        let third = (outer - inner) * SQRT_2 - second;
        let odd = [first, second, third, both - up * 1.082_392_2 - third];

        for n in 0..SIDE / 2 {
            b[n * SIDE + i] = even[n] + odd[n];
            b[(SIDE - 1 - n) * SIDE + i] = even[n] - odd[n];
        }
    }
}

struct Picture {
    width: usize,
    height: usize,
    /// The size of a group (MCU), in blocks of the part that has the most.
    across: usize,
    down: usize,
    parts: Vec<Part>,
}

impl Picture {
    /// `length`: of the whole file.
    fn new(header: &[u8], length: usize) -> Result<Picture, String> {
        let [8, h1, h0, w1, w0, count, rest @ ..] = header else { return Err(ODD.into()) };
        let (width, height, count) = (number(&[*w1, *w0]), number(&[*h1, *h0]), usize::from(*count));
        if !matches!(count, 1 | 3) || rest.len() != 3 * count || width * height == 0 || width * height > MOST_PIXELS {
            return Err(ODD.into());
        }
        // With only the light, there is nothing to group.
        let factors = |three: &[u8]| if count == 1 { (1, 1) } else { (usize::from(three[1] >> 4), usize::from(three[1] & 15)) };
        let all: Vec<(usize, usize)> = rest.chunks_exact(3).map(factors).collect();
        if all.iter().any(|(across, down)| !(1..=2).contains(across) || !(1..=2).contains(down)) {
            return Err(ODD.into());
        }
        let across = all.iter().map(|f| f.0).max().unwrap_or(1);
        let down = all.iter().map(|f| f.1).max().unwrap_or(1);
        let groups = (width.div_ceil(SIDE * across), height.div_ceil(SIDE * down));
        // A block takes two bits at the very least.
        let blocks: usize = all.iter().map(|f| f.0 * f.1 * groups.0 * groups.1).sum();
        if blocks > 4 * length {
            return Err(CUT_SHORT.into());
        }
        let part = |(three, (across, down)): (&[u8], &(usize, usize))| {
            let (columns, rows) = (groups.0 * across, groups.1 * down);
            let samples = vec![0; columns * rows * SIDE * SIDE];
            Part { id: three[0], across: *across, down: *down, factors: three[2].into(), columns, rows, samples, is_read: false }
        };
        let parts = rest.chunks_exact(3).zip(&all).map(part).collect();
        Ok(Picture { width, height, across, down, parts })
    }

    /// Reads all or some of the parts, and says where the file goes on. `every`: after how many groups there is a marker.
    fn scan(&mut self, header: &[u8], tables: &Tables, every: usize, mut bits: Bits) -> Result<usize, String> {
        let [count, rest @ ..] = header else { return Err(BROKEN.into()) };
        let (which, waves) = rest.split_at_checked(2 * usize::from(*count)).ok_or(BROKEN)?;
        // All the waves at once, and with all their bits.
        if waves != [0, 63, 0] {
            return Err(ODD.into());
        }
        let mut turns = Vec::new();
        for two in which.chunks_exact(2) {
            let part = self.parts.iter().position(|p| p.id == two[0] && !p.is_read).ok_or(BROKEN)?;
            self.parts[part].is_read = true;
            let codes = |kind: usize, index: u8| tables.codes[kind].get(usize::from(index)).and_then(Option::as_ref);
            let factors = tables.factors.get(self.parts[part].factors).and_then(Option::as_ref).ok_or(BROKEN)?;
            let (first, rest) = (codes(0, two[1] >> 4).ok_or(BROKEN)?, codes(1, two[1] & 15).ok_or(BROKEN)?);
            turns.push(Turn { part, first, rest, factors, last: 0 });
        }
        // Alone, a part comes block by block, and without those that would complete the last groups.
        let groups = match &turns[..] {
            [] => return Err(BROKEN.into()),
            [turn] => {
                let part = &mut self.parts[turn.part];
                let (across, down) = (self.across / part.across, self.down / part.down);
                (part.across, part.down) = (1, 1);
                (self.width.div_ceil(SIDE * across), self.height.div_ceil(SIDE * down))
            }
            _ => (self.width.div_ceil(SIDE * self.across), self.height.div_ceil(SIDE * self.down)),
        };
        self.read(&mut turns, groups, every, &mut bits).ok_or(BROKEN)?;
        bits.end();
        Ok(bits.at)
    }

    fn read(&mut self, turns: &mut [Turn], groups: (usize, usize), every: usize, bits: &mut Bits) -> Option<()> {
        let mut block = [0.0; SIDE * SIDE];
        for n in 0..groups.0 * groups.1 {
            if every > 0 && n > 0 && n % every == 0 {
                bits.restart(n / every - 1)?;
                turns.iter_mut().for_each(|turn| turn.last = 0);
            }
            let (row, column) = (n / groups.0, n % groups.0);
            for turn in turns.iter_mut() {
                let part = &mut self.parts[turn.part];
                for i in 0..part.across * part.down {
                    let is_flat = bits.block(turn, &mut block)?;
                    let (down, across) = (i / part.across, i % part.across);
                    part.put(row * part.down + down, column * part.across + across, &mut block, is_flat);
                }
            }
        }
        Some(())
    }

    fn in_colour(self) -> Result<Bgra, String> {
        if self.parts.iter().any(|part| !part.is_read) {
            return Err(CUT_SHORT.into());
        }
        let mut data = vec![0; self.width * self.height * 4];
        let mut lines = [const { Vec::new() }; 3];
        for (y, out) in data.chunks_exact_mut(self.width * 4).enumerate() {
            for (n, line) in lines.iter_mut().enumerate() {
                self.stretch(n, y, line);
            }
            colour(out, &lines);
        }
        Ok(Bgra::new(self.width as u32, self.height as u32, data))
    }

    /// A line of a part, as wide as the picture or a little more. A part that is not there has no colour.
    fn stretch(&self, part: usize, y: usize, line: &mut Vec<u8>) {
        let across = self.width.div_ceil(SIDE * self.across) * self.across;
        line.resize(across * SIDE, 128);
        let Some(part) = self.parts.get(part) else { return };
        let rows = self.height.div_ceil(SIDE * self.down) * self.down;
        let from = y * part.rows / rows * part.columns * SIDE;
        let samples = &part.samples[from..][..part.columns * SIDE];
        if part.columns == across {
            return line.copy_from_slice(samples);
        }
        for (two, sample) in line.chunks_exact_mut(2).zip(samples) {
            two.copy_from_slice(&[*sample; 2]);
        }
    }
}

/// From light and colours to blue, green and red (BT.601, with all its range).
fn colour(out: &mut [u8], [light, blue, red]: &[Vec<u8>; 3]) {
    for (((pixel, y), cb), cr) in out.chunks_exact_mut(4).zip(light).zip(blue).zip(red) {
        let (y, cb, cr) = (i16::from(*y), i16::from(*cb) - 128, i16::from(*cr) - 128);
        // 1.772, 0.344, 0.714 and 1.402, in 256ths of what is over or under a whole one: nothing goes over 16 bits, and that is what
        // makes it quick.
        let b = y + cb + ((198 * cb + 128) >> 8);
        let g = y - cr + ((73 * cr - 88 * cb + 128) >> 8);
        let r = y + cr + ((103 * cr + 128) >> 8);
        pixel.copy_from_slice(&[b.clamp(0, 255) as u8, g.clamp(0, 255) as u8, r.clamp(0, 255) as u8, 255]);
    }
}

/// The same picture as it is seen with the phone turned like this (`UIInterfaceOrientation`): the phone always gives it upright.
pub fn turned(image: Bgra, turn: u8) -> Bgra {
    let (width, height) = (image.width as usize, image.height as usize);
    let pixels = image.data.as_chunks::<4>().0;
    match turn {
        2 => Bgra::new(image.width, image.height, pixels.iter().rev().flatten().copied().collect()),
        3 => on_its_side(&image, |x, y| pixels[x * width + width - 1 - y]),
        4 => on_its_side(&image, |x, y| pixels[(height - 1 - x) * width + y]),
        _ => image,
    }
}

/// `from`: the pixel that is seen there. It goes by small squares: by whole lines, each pixel would come from another place of the
/// memory.
fn on_its_side(image: &Bgra, from: impl Fn(usize, usize) -> [u8; 4]) -> Bgra {
    const PIECE: usize = 32;
    let (width, height) = (image.height as usize, image.width as usize);
    let mut data = vec![0; image.data.len()];
    let pixels = data.as_chunks_mut::<4>().0;
    for top in (0..height).step_by(PIECE) {
        for left in (0..width).step_by(PIECE) {
            for y in top..height.min(top + PIECE) {
                for x in left..width.min(left + PIECE) {
                    pixels[y * width + x] = from(x, y);
                }
            }
        }
    }
    Bgra::new(image.height, image.width, data)
}

#[cfg(test)]
mod tests {
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

    use super::*;

    /// Above, sharp and without colours, like a text; below, soft and with them, like a photo.
    fn drawing(width: u32, height: u32) -> Bgra {
        let mut data = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let shade = if (x / 3 + y / 5) % 2 == 0 { 250 } else { 20 };
                let soft = |n: u32, most: u32| (40 + 180 * n / most.max(200)) as u8;
                let below = [soft(x, width), soft(y, height), soft(width - x, width)];
                let [b, g, r] = if y < height / 2 / 16 * 16 { [shade; 3] } else { below };
                data.extend([b, g, r, 255]);
            }
        }
        Bgra::new(width, height, data)
    }

    /// Tables made for the picture, for which each of its parts comes by itself.
    const APART: fn(&mut Encoder<&mut Vec<u8>>) = |e| e.set_optimized_huffman_tables(true);

    fn encoded(image: &Bgra, sampling: SamplingFactor, set: impl FnOnce(&mut Encoder<&mut Vec<u8>>)) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = Encoder::new(&mut out, 98);
        encoder.set_sampling_factor(sampling);
        set(&mut encoder);
        encoder.encode(&image.data, image.width as u16, image.height as u16, ColorType::Bgra).unwrap();
        out
    }

    /// How far it is from the other one: at most, and on average.
    fn difference(a: &Bgra, b: &Bgra) -> (u8, f64) {
        assert_eq!((a.width, a.height), (b.width, b.height));
        let all = a.data.iter().zip(&b.data).map(|(a, b)| a.abs_diff(*b));
        (all.clone().max().unwrap(), all.map(f64::from).sum::<f64>() / a.data.len() as f64)
    }

    #[track_caller]
    fn is_like(bytes: &[u8], image: &Bgra) {
        let (most, average) = difference(&decode(bytes).unwrap(), image);
        assert!(most <= 24 && average < 1.5, "{}x{}: {most} at most, {average} on average", image.width, image.height);
    }

    #[test]
    fn a_picture_of_any_size_comes_back_as_it_was() {
        use SamplingFactor::{F_1_1, F_1_2, F_2_1, F_2_2};
        for (width, height) in [(1, 1), (7, 9), (8, 8), (16, 16), (17, 33), (64, 48), (99, 70), (201, 131)] {
            let image = drawing(width, height);
            for sampling in [F_1_1, F_2_1, F_1_2, F_2_2] {
                is_like(&encoded(&image, sampling, |_| {}), &image);
            }
        }
    }

    #[test]
    fn a_picture_without_colours_comes_back_as_it_was() {
        let mut image = drawing(53, 41);
        image.data.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| *pixel = [pixel[1], pixel[1], pixel[1], 255]);
        let light: Vec<u8> = image.data.iter().step_by(4).copied().collect();
        let mut out = Vec::new();
        Encoder::new(&mut out, 98).encode(&light, 53, 41, ColorType::Luma).unwrap();
        is_like(&out, &image);
    }

    #[test]
    fn it_does_not_matter_how_the_picture_is_divided() {
        let image = drawing(99, 70);
        for sampling in [SamplingFactor::F_1_1, SamplingFactor::F_2_1, SamplingFactor::F_2_2] {
            let whole = decode(&encoded(&image, sampling, |_| {})).unwrap();
            for every in [1, 4, 7, 1000] {
                assert_eq!(decode(&encoded(&image, sampling, |e| e.set_restart_interval(every))).unwrap(), whole);
            }
            assert_eq!(decode(&encoded(&image, sampling, APART)).unwrap(), whole);
        }
    }

    /// Where the markers of a file are.
    fn markers(bytes: &[u8]) -> Vec<usize> {
        let mut at = 2;
        let mut all = vec![0];
        while at < bytes.len() {
            all.push(at);
            let marker = bytes[at + 1];
            at += 2 + if matches!(marker, 0xD0..=0xD9) { 0 } else { number(&bytes[at + 2..]) };
            if matches!(marker, 0xD0..=0xD7 | 0xDA) {
                while bytes[at] != 0xFF || bytes[at + 1] == 0 {
                    at += 1;
                }
            }
        }
        all
    }

    #[test]
    fn a_marker_can_have_more_than_one_byte_before_it() {
        let image = drawing(60, 40);
        let bytes = encoded(&image, SamplingFactor::F_2_2, |e| e.set_restart_interval(4));
        let mut padded = bytes.clone();
        let markers = markers(&bytes);
        assert!(markers.len() > 8);
        for at in markers.into_iter().skip(1).rev() {
            padded.splice(at..at, [0xFF; 3]);
        }
        assert_eq!(decode(&padded).unwrap(), decode(&bytes).unwrap());
    }

    #[test]
    fn a_picture_that_is_cut_short_is_an_error_wherever_it_is_cut() {
        for set in [APART, |e| e.set_restart_interval(3)] {
            let bytes = encoded(&drawing(40, 33), SamplingFactor::F_2_2, set);
            assert!(decode(&bytes).is_ok());
            for length in 0..bytes.len() {
                assert!(decode(&bytes[..length]).is_err(), "with {length} of {} bytes", bytes.len());
            }
        }
    }

    #[test]
    fn a_broken_picture_never_ends_the_app() {
        let image = drawing(24, 24);
        for set in [APART, |e| e.set_restart_interval(1)] {
            let bytes = encoded(&image, SamplingFactor::F_2_1, set);
            for at in 0..bytes.len() {
                for value in [0, 1, 0x7F, 0xFF, bytes[at] ^ 0x10, bytes[at].wrapping_add(1)] {
                    let mut broken = bytes.clone();
                    broken[at] = value;
                    let _ = decode(&broken);
                }
            }
        }
    }

    #[test]
    fn a_picture_that_ios_does_not_write_is_an_error() {
        let image = drawing(32, 32);
        assert_eq!(decode(&encoded(&image, SamplingFactor::F_1_1, |e| e.set_progressive(true))), Err(ODD.into()));
        assert_eq!(decode(&encoded(&image, SamplingFactor::F_4_1, |_| {})), Err(ODD.into()));
        let mut inks = Vec::new();
        Encoder::new(&mut inks, 90).encode(&image.data, 32, 32, ColorType::Cmyk).unwrap();
        assert_eq!(decode(&inks), Err(ODD.into()));

        let bytes = encoded(&image, SamplingFactor::F_1_1, |_| {});
        let size = markers(&bytes).into_iter().find(|at| bytes[at + 1] == 0xC0).unwrap() + 4;
        let with = |at: usize, value: &[u8]| {
            let mut other = bytes.clone();
            other[at..at + value.len()].copy_from_slice(value);
            decode(&other)
        };
        assert_eq!(with(size, &[12]), Err(ODD.into()), "of twelve bits");
        assert_eq!(with(size + 1, &[0, 0]), Err(ODD.into()), "without a height");
        assert_eq!(with(size + 1, &[0xFF; 4]), Err(ODD.into()), "bigger than any screen");
        assert_eq!(with(size + 1, &[0x0F, 0, 0x0F, 0]), Err(CUT_SHORT.into()), "bigger than what it brings");
        assert!(decode(b"").is_err() && decode(b"<html>").is_err());
    }

    #[test]
    fn the_transform_is_the_one_of_the_standard() {
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((seed >> 16) % 401) as f64 - 200.0
        };
        let weight = |n: usize| if n == 0 { 0.5f64.sqrt() } else { 1.0 };
        let wave = |at: usize, n: usize| ((2 * at + 1) as f64 * n as f64 * std::f64::consts::PI / 16.0).cos();
        let mut tables = Tables::default();
        tables.add_factors(&[[0].as_slice(), &[1; 64]].concat()).unwrap();
        let factors = tables.factors[0].unwrap();
        for _ in 0..20 {
            let numbers: [f64; 64] = std::array::from_fn(|_| random());
            let mut block = [0.0; 64];
            (0..64).for_each(|n| block[PLACES[n]] = numbers[n] as f32 * factors[n]);
            transform(&mut block);
            for (at, value) in block.iter().enumerate() {
                let (y, x) = (at / SIDE, at % SIDE);
                let terms = (0..64).map(|n| {
                    let (across, down) = (PLACES[n] / SIDE, PLACES[n] % SIDE);
                    numbers[n] * weight(across) * weight(down) * wave(x, across) * wave(y, down) / 4.0
                });
                let expected: f64 = terms.sum();
                assert!((expected - f64::from(*value)).abs() < 0.01, "at {x},{y}: {value} and not {expected}");
            }
        }
    }

    /// A touch at a place of the screen has to fall on what the picture shows there. With the phone on its side, the place (x, y) of
    /// the screen is this one of the phone upright, as a real touch showed: W-y, x with the turn 3, and y, H-x with the 4.
    #[test]
    fn a_turned_picture_shows_what_is_under_each_touch() {
        let (width, height) = (45, 70);
        let data = (0..width * height).flat_map(|n| [(n % 251) as u8, (n / 251) as u8, 9, 255]).collect();
        let upright = Bgra::new(width, height, data);
        let pixel = |image: &Bgra, x: u32, y: u32| {
            let at = ((y * image.width + x) * 4) as usize;
            image.data[at..at + 4].to_vec()
        };
        assert_eq!(turned(upright.clone(), 1), upright);
        for turn in [2, 3, 4] {
            let seen = turned(upright.clone(), turn);
            assert_eq!((seen.width, seen.height), if turn == 2 { (width, height) } else { (height, width) });
            for (x, y) in (0..seen.height).flat_map(|y| (0..seen.width).map(move |x| (x, y))) {
                let (there_x, there_y) = match turn {
                    2 => (width - 1 - x, height - 1 - y),
                    3 => (width - 1 - y, x),
                    _ => (y, height - 1 - x),
                };
                assert_eq!(pixel(&seen, x, y), pixel(&upright, there_x, there_y), "turn {turn}, at {x},{y}");
            }
        }
    }

    /// `SKYDIVE_PICTURE`: a picture of a phone, to measure that one. With `SKYDIVE_PICTURE_OUT`, its pixels are left there.
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_a_picture_costs() {
        let bytes = std::env::var_os("SKYDIVE_PICTURE").map(|path| std::fs::read(path).unwrap()).unwrap_or_else(|| {
            let mut out = Vec::new();
            let mut encoder = Encoder::new(&mut out, 60);
            encoder.set_sampling_factor(SamplingFactor::F_2_2);
            encoder.encode(&drawing(1206, 2622).data, 1206, 2622, ColorType::Bgra).unwrap();
            out
        });
        let mut times = [Vec::new(), Vec::new()];
        for _ in 0..40 {
            let start = std::time::Instant::now();
            let image = decode(&bytes).unwrap();
            times[0].push(start.elapsed().as_secs_f64() * 1000.0);
            let start = std::time::Instant::now();
            std::hint::black_box(turned(image, 3));
            times[1].push(start.elapsed().as_secs_f64() * 1000.0);
        }
        times.iter_mut().for_each(|t| t.sort_by(f64::total_cmp));
        for (what, t) in ["decoded", "turned"].iter().zip(&times) {
            println!("{} KB {what}: {:.1} ms at best, {:.1} usually, {:.1} at worst", bytes.len() / 1024, t[0], t[20], t[39]);
        }
        if let Some(path) = std::env::var_os("SKYDIVE_PICTURE_OUT") {
            std::fs::write(path, decode(&bytes).unwrap().data).unwrap();
        }
    }
}
