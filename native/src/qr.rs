//! Pure-Rust QR code generator (Byte mode, Error Correction Level L, Versions 1..=10)
//! that produces a crisp, scannable SVG without any external or C/C++ dependencies.

/// Error correction codewords and data capacity for Versions 1..=10 at EC Level L.
/// Tuple: (version, size, data_codewords, ec_per_block, blocks_g1, data_g1, blocks_g2, data_g2)
type VersionSpec = (usize, usize, usize, usize, usize, usize, usize, usize);
const VERSIONS: [VersionSpec; 10] = [
    (1, 21, 19, 7, 1, 19, 0, 0),
    (2, 25, 34, 10, 1, 34, 0, 0),
    (3, 29, 55, 15, 1, 55, 0, 0),
    (4, 33, 80, 20, 1, 80, 0, 0),
    (5, 37, 108, 26, 1, 108, 0, 0),
    (6, 41, 136, 18, 2, 68, 0, 0),
    (7, 45, 156, 20, 2, 78, 0, 0),
    (8, 49, 194, 24, 2, 97, 0, 0),
    (9, 53, 232, 30, 2, 116, 0, 0),
    (10, 57, 274, 18, 2, 68, 2, 69),
];

/// Alignment pattern center coordinates for Versions 1..=10.
const ALIGNMENT: [&[usize]; 10] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
];

/// Precomputed 15-bit format strings for EC Level L (01) and masks 0..=7.
const FORMAT_L: [u16; 8] = [
    0x77C4, 0x72F3, 0x7DAA, 0x789D, 0x662F, 0x6318, 0x6C41, 0x6976,
];

/// Precomputed 18-bit version strings for Versions 7..=10.
const VERSION_BITS: [u32; 4] = [0x07C94, 0x085BC, 0x09A99, 0x0A4D3];

/// A rendered QR code matrix.
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    /// Renders the QR code as a self-contained SVG with a 4-module quiet zone.
    pub fn to_svg(&self, dark: &str, light: &str) -> String {
        let quiet = 4;
        let total = self.size + quiet * 2;
        let mut path = String::with_capacity(self.size * self.size * 4);
        for y in 0..self.size {
            let mut x = 0;
            while x < self.size {
                if self.get(x, y) {
                    let start = x;
                    while x < self.size && self.get(x, y) {
                        x += 1;
                    }
                    let run = x - start;
                    use std::fmt::Write;
                    let _ = write!(path, "M{},{}h{}v1h-{}z", start + quiet, y + quiet, run, run);
                } else {
                    x += 1;
                }
            }
        }
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {total} {total}' shape-rendering='crispEdges'>             <rect width='{total}' height='{total}' fill='{light}'/>             <path d='{path}' fill='{dark}'/></svg>"
        )
    }
}

/// Encodes `text` into a scannable QR code matrix (up to 271 UTF-8 bytes).
/// If `text` exceeds 271 bytes, it is truncated cleanly on a UTF-8 boundary.
pub fn encode(text: &str) -> QrMatrix {
    let mut data = text.as_bytes();
    if data.len() > 271 {
        let mut end = 271;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        data = &text.as_bytes()[..end];
    }

    // Pick smallest version that fits: 4-bit mode + (8 or 16)-bit len + data bytes + 4-bit terminator.
    let spec = VERSIONS
        .iter()
        .find(|&&(ver, _, cap, _, _, _, _, _)| {
            let count_bits = if ver < 10 { 8 } else { 16 };
            let bits = 4 + count_bits + data.len() * 8;
            bits.div_ceil(8) <= cap
        })
        .copied()
        .unwrap_or(VERSIONS[9]);

    let (ver, size, cap, ec_len, b1, d1, b2, d2) = spec;

    // Build bit stream: mode 0100 (Byte), length, bytes, terminator, pad to bytes, pad codewords.
    let mut bits = Vec::with_capacity(cap * 8);
    push_bits(&mut bits, 0b0100, 4);
    let count_bits = if ver < 10 { 8 } else { 16 };
    push_bits(&mut bits, data.len() as u32, count_bits);
    for &byte in data {
        push_bits(&mut bits, u32::from(byte), 8);
    }
    let max_bits = cap * 8;
    let term = (max_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut codewords = Vec::with_capacity(cap);
    for chunk in bits.chunks(8) {
        let mut b = 0u8;
        for &bit in chunk {
            b = (b << 1) | u8::from(bit);
        }
        codewords.push(b);
    }
    let pad = [0xECu8, 0x11u8];
    let mut pi = 0;
    while codewords.len() < cap {
        codewords.push(pad[pi & 1]);
        pi += 1;
    }

    // Split into blocks and compute Reed-Solomon EC codewords.
    let mut data_blocks: Vec<Vec<u8>> = Vec::with_capacity(b1 + b2);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(b1 + b2);
    let poly = rs_generator(ec_len);
    let mut offset = 0;
    for _ in 0..b1 {
        let blk = codewords[offset..offset + d1].to_vec();
        ec_blocks.push(rs_remainder(&blk, &poly));
        data_blocks.push(blk);
        offset += d1;
    }
    for _ in 0..b2 {
        let blk = codewords[offset..offset + d2].to_vec();
        ec_blocks.push(rs_remainder(&blk, &poly));
        data_blocks.push(blk);
        offset += d2;
    }

    // Interleave data codewords, then EC codewords.
    let mut final_bytes = Vec::with_capacity(cap + ec_len * (b1 + b2));
    let max_d = d1.max(d2);
    for i in 0..max_d {
        for blk in &data_blocks {
            if i < blk.len() {
                final_bytes.push(blk[i]);
            }
        }
    }
    for i in 0..ec_len {
        for blk in &ec_blocks {
            final_bytes.push(blk[i]);
        }
    }

    // Build base function-pattern matrix.
    let mut base = vec![false; size * size];
    let mut is_func = vec![false; size * size];
    draw_function_patterns(ver, size, &mut base, &mut is_func);
    draw_codewords(size, &final_bytes, &mut base, &is_func);

    // Choose best mask 0..=7 by penalty score.
    let mut best_mask = 0usize;
    let mut best_score = u32::MAX;
    let mut best_modules = Vec::new();
    for mask in 0..8 {
        let mut candidate = base.clone();
        apply_mask(size, mask, &mut candidate, &is_func);
        draw_format(size, mask, &mut candidate);
        let score = penalty_score(size, &candidate);
        if score < best_score {
            best_score = score;
            best_mask = mask;
            best_modules = candidate;
        }
    }
    let _ = best_mask;

    QrMatrix {
        size,
        modules: best_modules,
    }
}

/// Convenience helper: encodes `text` directly to an SVG string.
pub fn to_svg(text: &str) -> String {
    encode(text).to_svg("#1a1412", "#ffffff")
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for i in (0..count).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            r ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    r
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![0u8; degree];
    poly[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            poly[j] = gf_mul(poly[j], root);
            if j + 1 < degree {
                poly[j] ^= poly[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    poly
}

fn rs_remainder(data: &[u8], poly: &[u8]) -> Vec<u8> {
    let mut rem = vec![0u8; poly.len()];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        *rem.last_mut().unwrap() = 0;
        for (r, &g) in rem.iter_mut().zip(poly.iter()) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn set_func(size: usize, x: usize, y: usize, dark: bool, mods: &mut [bool], func: &mut [bool]) {
    let idx = y * size + x;
    mods[idx] = dark;
    func[idx] = true;
}

fn draw_finder(size: usize, cx: usize, cy: usize, mods: &mut [bool], func: &mut [bool]) {
    for dy in -4isize..=4 {
        for dx in -4isize..=4 {
            let x = cx as isize + dx;
            let y = cy as isize + dy;
            if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                let dist = dx.abs().max(dy.abs());
                let dark = dist != 2 && dist != 4;
                set_func(size, x as usize, y as usize, dark, mods, func);
            }
        }
    }
}

fn draw_alignment(size: usize, cx: usize, cy: usize, mods: &mut [bool], func: &mut [bool]) {
    for dy in -2isize..=2 {
        for dx in -2isize..=2 {
            let dist = dx.abs().max(dy.abs());
            let dark = dist != 1;
            set_func(
                size,
                (cx as isize + dx) as usize,
                (cy as isize + dy) as usize,
                dark,
                mods,
                func,
            );
        }
    }
}

fn draw_function_patterns(ver: usize, size: usize, mods: &mut [bool], func: &mut [bool]) {
    // Timing patterns
    for i in 0..size {
        set_func(size, 6, i, i % 2 == 0, mods, func);
        set_func(size, i, 6, i % 2 == 0, mods, func);
    }
    // Finder patterns
    draw_finder(size, 3, 3, mods, func);
    draw_finder(size, size - 4, 3, mods, func);
    draw_finder(size, 3, size - 4, mods, func);

    // Alignment patterns
    let centers = ALIGNMENT[ver - 1];
    for (i, &cy) in centers.iter().enumerate() {
        for (j, &cx) in centers.iter().enumerate() {
            let corner = (i == 0 && j == 0)
                || (i == 0 && j == centers.len() - 1)
                || (i == centers.len() - 1 && j == 0);
            if !corner {
                draw_alignment(size, cx, cy, mods, func);
            }
        }
    }

    // Reserve format info areas & dark module
    for i in 0..=8 {
        if i != 6 {
            set_func(size, 8, i, false, mods, func);
            set_func(size, i, 8, false, mods, func);
        }
    }
    for i in 0..8 {
        set_func(size, size - 1 - i, 8, false, mods, func);
        set_func(size, 8, size - 1 - i, false, mods, func);
    }
    set_func(size, 8, size - 8, true, mods, func);

    // Version info for versions >= 7
    if ver >= 7 {
        let bits = VERSION_BITS[ver - 7];
        for i in 0..18 {
            let dark = ((bits >> i) & 1) != 0;
            let a = size - 11 + i % 3;
            let b = i / 3;
            set_func(size, a, b, dark, mods, func);
            set_func(size, b, a, dark, mods, func);
        }
    }
}

fn draw_codewords(size: usize, data: &[u8], mods: &mut [bool], func: &[bool]) {
    let mut bit_idx = 0usize;
    let total_bits = data.len() * 8;
    let mut right = size as isize - 1;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if !func[idx] {
                    let dark = if bit_idx < total_bits {
                        ((data[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1) != 0
                    } else {
                        false
                    };
                    mods[idx] = dark;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }
}

fn apply_mask(size: usize, mask: usize, mods: &mut [bool], func: &[bool]) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if func[idx] {
                continue;
            }
            let invert = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => (y / 2 + x / 3) % 2 == 0,
                5 => (x * y) % 2 + (x * y) % 3 == 0,
                6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                7 => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
                _ => false,
            };
            if invert {
                mods[idx] = !mods[idx];
            }
        }
    }
}

fn draw_format(size: usize, mask: usize, mods: &mut [bool]) {
    let bits = FORMAT_L[mask];
    for i in 0..=5 {
        mods[i * size + 8] = ((bits >> i) & 1) != 0;
    }
    mods[7 * size + 8] = ((bits >> 6) & 1) != 0;
    mods[8 * size + 8] = ((bits >> 7) & 1) != 0;
    mods[8 * size + 7] = ((bits >> 8) & 1) != 0;
    for i in 9..15 {
        mods[8 * size + (14 - i)] = ((bits >> i) & 1) != 0;
    }
    for i in 0..8 {
        mods[8 * size + (size - 1 - i)] = ((bits >> i) & 1) != 0;
    }
    for i in 8..15 {
        mods[(size - 15 + i) * size + 8] = ((bits >> i) & 1) != 0;
    }
    mods[(size - 8) * size + 8] = true;
}

fn penalty_score(size: usize, mods: &[bool]) -> u32 {
    let mut score = 0u32;
    // Rule 1: adjacent runs of 5+ same-color modules
    for y in 0..size {
        let mut run = 1u32;
        for x in 1..size {
            if mods[y * size + x] == mods[y * size + x - 1] {
                run += 1;
                if run == 5 {
                    score += 3;
                } else if run > 5 {
                    score += 1;
                }
            } else {
                run = 1;
            }
        }
    }
    for x in 0..size {
        let mut run = 1u32;
        for y in 1..size {
            if mods[y * size + x] == mods[(y - 1) * size + x] {
                run += 1;
                if run == 5 {
                    score += 3;
                } else if run > 5 {
                    score += 1;
                }
            } else {
                run = 1;
            }
        }
    }
    // Rule 2: 2x2 blocks of same color
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = mods[y * size + x];
            if c == mods[y * size + x + 1]
                && c == mods[(y + 1) * size + x]
                && c == mods[(y + 1) * size + x + 1]
            {
                score += 3;
            }
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_urls_into_valid_qr_svg() {
        let m = encode("https://github.com/estidley/crust");
        assert!(m.size >= 25);
        // Top-left finder center (3, 3) must be dark, ring at (1, 1) must be light.
        assert!(m.get(3, 3));
        assert!(!m.get(1, 1));
        assert!(m.get(0, 0));

        let svg = to_svg("https://example.com/");
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("<path d='M"));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn handles_empty_and_long_inputs() {
        let empty = encode("");
        assert_eq!(empty.size, 21);
        let long = "https://example.com/".repeat(20);
        let m = encode(&long);
        assert_eq!(m.size, 57);
    }
}
