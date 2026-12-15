//! Random light programs, for the tests that compare the keypoint decoder and
//! the light player.
//!
//! The programs are mostly valid, but they may also contain infinite loops,
//! loops nested too deep, unknown commands, long durations and truncated
//! bytecode.

/// A xorshift generator. The tests need no dependencies for it, and stay
/// reproducible.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A random number below the given bound.
    pub fn below(&mut self, bound: u64) -> u8 {
        u8::try_from(self.next() % bound).unwrap_or_default()
    }

    /// Whether an event with a probability of one in `count` happens.
    pub fn one_in(&mut self, count: u64) -> bool {
        self.next().is_multiple_of(count)
    }
}

/// A random light program built from commands and loops.
pub fn structured_bytecode(rng: &mut Rng) -> Vec<u8> {
    let mut bytecode = Vec::new();
    append_body(rng, 0, &mut bytecode);
    if rng.one_in(4) {
        // Truncated bytecode
        let byte_count = u64::try_from(bytecode.len()).unwrap();
        let length = usize::try_from(rng.next() % (byte_count + 1)).unwrap();
        bytecode.truncate(length);
    } else if !rng.one_in(3) {
        bytecode.push(0x00);
    }
    bytecode
}

/// A random light program made of random bytes, mostly opcodes.
pub fn raw_bytecode(rng: &mut Rng) -> Vec<u8> {
    let byte_count = 1 + rng.below(30);
    (0..byte_count)
        .map(|_| {
            if rng.one_in(4) {
                rng.below(256)
            } else {
                rng.below(0x0e)
            }
        })
        .collect()
}

/// Appends a random body of a loop, or of the whole program.
fn append_body(rng: &mut Rng, depth: usize, bytecode: &mut Vec<u8>) {
    for _ in 0..=rng.below(5) {
        // Up to five levels of loops, one more than the player supports
        if depth < 5 && rng.one_in(4) {
            let iterations = if rng.one_in(10) { 0 } else { 1 + rng.below(4) };
            bytecode.extend([0x0c, iterations]);
            append_body(rng, depth + 1, bytecode);
            bytecode.push(0x0d);
        } else {
            append_command(rng, bytecode);
        }
    }
}

/// Appends a random command that is not a loop.
fn append_command(rng: &mut Rng, bytecode: &mut Vec<u8>) {
    let color = [rng.below(256), rng.below(256), rng.below(256)];
    match rng.below(13) {
        0 => bytecode.push(0x01),
        // Time instants in the past do not wait
        1 => bytecode.push(0x03),
        2 => bytecode.extend([&[0x04][..], &color].concat()),
        3 => bytecode.extend([0x05, color[0]]),
        4 => bytecode.push(0x06),
        5 => bytecode.push(0x07),
        6 => bytecode.extend([&[0x08][..], &color].concat()),
        7 => bytecode.extend([0x09, color[0]]),
        8 => bytecode.push(0x0a),
        9 => bytecode.push(0x0b),
        // Pyro commands, which are unknown to the player
        10 if rng.one_in(5) => {
            bytecode.extend([0x14, 0x01]);
            return;
        }
        // Other unknown commands
        11 if rng.one_in(5) => {
            bytecode.push(0x0e + rng.below(0xf0));
            return;
        }
        // Sleep, which most other choices fall back to
        _ => bytecode.push(0x02),
    }
    append_duration(rng, bytecode);
}

/// Appends a random duration in frames, or a time instant. Most durations are
/// short or zero, and a few do not fit into 32 bits.
fn append_duration(rng: &mut Rng, bytecode: &mut Vec<u8>) {
    if rng.one_in(50) {
        bytecode.extend([0x80, 0x80, 0x80, 0x80, 0x10]);
    } else if rng.one_in(20) {
        bytecode.extend([0x80 | rng.below(128), rng.below(128)]);
    } else if rng.one_in(2) {
        bytecode.push(0);
    } else {
        bytecode.push(rng.below(60));
    }
}
