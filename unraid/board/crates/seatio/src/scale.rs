//! From the rows of a screen to a small picture.

/// A pixel format sway can hand out, by its number in wl_shm.
///
/// Which one it is depends on the graphics driver. NVIDIA's gives three bytes per pixel, and rows
/// that are not padded to whole words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// Bytes per pixel, and where red, green and blue are in them.
    Bytes(usize, [usize; 3]),
    /// Ten bits for each colour in a word, and where they begin.
    Tens([u32; 3]),
}

impl Format {
    pub fn from_shm(number: u32) -> Option<Format> {
        Some(match &number.to_le_bytes() {
            // ARGB8888 and XRGB8888 have numbers of their own, all others the four letters drm
            // calls them by.
            [0 | 1, 0, 0, 0] => Format::Bytes(4, [2, 1, 0]),
            b"AB24" | b"XB24" => Format::Bytes(4, [0, 1, 2]),
            b"RG24" => Format::Bytes(3, [2, 1, 0]),
            b"BG24" => Format::Bytes(3, [0, 1, 2]),
            b"AR30" | b"XR30" => Format::Tens([20, 10, 0]),
            b"AB30" | b"XB30" => Format::Tens([0, 10, 20]),
            _ => return None,
        })
    }

    pub fn bytes(self) -> usize {
        match self {
            Format::Bytes(n, _) => n,
            Format::Tens(_) => 4,
        }
    }

    /// Turns one row into red, green and blue, a byte each. Both slices are as long as the shorter
    /// one allows.
    pub fn unpack(self, row: &[u8], rgb: &mut [u8]) {
        let pixels = rgb.as_chunks_mut::<3>().0;
        match self {
            Format::Bytes(3, colours) => {
                for (from, to) in row.as_chunks::<3>().0.iter().zip(pixels) {
                    *to = colours.map(|at| from[at]);
                }
            }
            Format::Bytes(_, colours) => {
                for (from, to) in row.as_chunks::<4>().0.iter().zip(pixels) {
                    *to = colours.map(|at| from[at]);
                }
            }
            Format::Tens(colours) => {
                for (from, to) in row.as_chunks().0.iter().zip(pixels) {
                    let word = u32::from_le_bytes(*from);
                    // The upper eight of the ten bits.
                    *to = colours.map(|at| (word >> (at + 2)) as u8);
                }
            }
        }
    }
}

/// How large a picture becomes that may be so wide. Never larger than it is.
pub(crate) fn fit(width: u32, height: u32, max_width: u32) -> (u32, u32) {
    if width <= max_width || width == 0 {
        return (width, height);
    }
    let small = max_width.max(1);
    let scaled = (u64::from(height) * u64::from(small) + u64::from(width) / 2) / u64::from(width);
    (small, (scaled as u32).max(1))
}

/// Makes a picture smaller, row by row. Every pixel of the result is the exact mean of the area it
/// covers, so thin lines and small letters fade instead of breaking up.
///
/// Along both edges the picture is measured in units that fit into pixels before and after without
/// a rest: one old pixel is as many of them as there are new ones, and the other way round.
pub(crate) struct Scaler {
    from: (u64, u64),
    to: (u64, u64),
    /// For every new pixel of a row the old ones it covers.
    spans: Vec<Span>,
    /// One row, as wide as the result, and the sum of those that go into the next row of it.
    line: Vec<u32>,
    sum: Vec<u64>,
    /// How much of the next row of the result is still to come.
    left: u64,
    pub rgb: Vec<u8>,
}

struct Span {
    /// The first pixel, and how much of it counts. Those up to the last count in full.
    first: usize,
    head: u32,
    last: usize,
    tail: u32,
}

impl Scaler {
    /// The result must not be larger than the picture, in either direction, nor empty.
    pub fn new(from: (u32, u32), to: (u32, u32)) -> Scaler {
        let (from, to) = (
            (u64::from(from.0), u64::from(from.1)),
            (u64::from(to.0), u64::from(to.1)),
        );
        let spans = (0..to.0).map(|x| {
            let (start, end) = (x * from.0, (x + 1) * from.0);
            Span {
                first: (start / to.0) as usize,
                head: (to.0 - start % to.0) as u32,
                last: (end / to.0) as usize,
                tail: (end % to.0) as u32,
            }
        });
        let width = to.0 as usize * 3;
        Scaler {
            from,
            to,
            spans: spans.collect(),
            line: vec![0; width],
            sum: vec![0; width],
            left: from.1,
            rgb: Vec::with_capacity(width * to.1 as usize),
        }
    }

    /// The next row, as [`Format::unpack`] makes it. It has to be as wide as was said.
    pub fn row(&mut self, rgb: &[u8]) {
        let whole = self.to.0 as u32;
        let pixels = rgb.as_chunks::<3>().0;
        for (span, out) in self.spans.iter().zip(self.line.as_chunks_mut::<3>().0) {
            let mut sum = [0; 3];
            let mut add = |pixel: &[u8; 3], weight: u32| {
                for (sum, value) in sum.iter_mut().zip(pixel) {
                    *sum += u32::from(*value) * weight;
                }
            };
            add(&pixels[span.first], span.head);
            for pixel in &pixels[span.first + 1..span.last] {
                add(pixel, whole);
            }
            // The last one is beyond the end of the row where nothing of it counts.
            if span.tail > 0 {
                add(&pixels[span.last], span.tail);
            }
            *out = sum;
        }
        let mut height = self.to.1;
        while height > 0 && self.rgb.len() < self.rgb.capacity() {
            let part = height.min(self.left);
            for (sum, value) in self.sum.iter_mut().zip(&self.line) {
                *sum += u64::from(*value) * part;
            }
            height -= part;
            self.left -= part;
            if self.left == 0 {
                let mean = 1.0 / (self.from.0 * self.from.1) as f64;
                self.rgb
                    .extend(self.sum.iter().map(|sum| (*sum as f64 * mean + 0.5) as u8));
                self.sum.fill(0);
                self.left = self.from.1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(from: (u32, u32), to: (u32, u32), pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut scaler = Scaler::new(from, to);
        for y in 0..from.1 {
            scaler.row(&(0..from.0).flat_map(|x| pixel(x, y)).collect::<Vec<_>>());
        }
        assert_eq!(
            scaler.rgb.len(),
            (to.0 * to.1 * 3) as usize,
            "{from:?} to {to:?}"
        );
        scaler.rgb
    }

    /// The same by the definition: the mean over every point of the area, in small steps.
    fn slowly(from: (u32, u32), to: (u32, u32), pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..to.1 {
            for x in 0..to.0 {
                let mut sum = [0u64; 3];
                for v in y * from.1..(y + 1) * from.1 {
                    for u in x * from.0..(x + 1) * from.0 {
                        for (sum, value) in sum.iter_mut().zip(pixel(u / to.0, v / to.1)) {
                            *sum += u64::from(value);
                        }
                    }
                }
                let all = u64::from(from.0 * from.1);
                out.extend(sum.map(|sum| ((sum + all / 2) / all) as u8));
            }
        }
        out
    }

    #[test]
    fn every_pixel_is_the_mean_of_what_it_covers() {
        let noise = |x: u32, y: u32| {
            let n = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503).rotate_left(13);
            [(n >> 7) as u8, (n >> 13) as u8, (n >> 21) as u8]
        };
        for (from, to) in [
            ((12, 8), (6, 4)),
            ((13, 7), (5, 3)),
            ((13, 7), (13, 7)),
            ((13, 7), (12, 7)),
            ((13, 7), (1, 1)),
            ((1, 1), (1, 1)),
            ((9, 1), (4, 1)),
            ((1, 9), (1, 2)),
            ((64, 36), (37, 21)),
        ] {
            let (fast, slow) = (scale(from, to, noise), slowly(from, to, noise));
            // Exactly half may go either way.
            let close = fast.iter().zip(&slow).all(|(a, b)| a.abs_diff(*b) <= 1);
            let equal = fast.iter().zip(&slow).filter(|(a, b)| a == b).count();
            assert!(
                close && equal * 10 >= fast.len() * 9,
                "{from:?} to {to:?}: {fast:?} {slow:?}"
            );
        }
    }

    #[test]
    fn one_colour_stays_that_colour() {
        for to in [(1919, 1079), (640, 360), (333, 187), (1, 1)] {
            let picture = scale((1920, 1080), to, |_, _| [255, 254, 1]);
            assert!(picture.chunks(3).all(|p| p == [255, 254, 1]), "{to:?}");
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(fit(3840, 2160, 960), (960, 540));
        assert_eq!(fit(1280, 800, 1920), (1280, 800));
        assert_eq!(fit(2560, 1080, 853), (853, 360));
        assert_eq!(fit(1000, 1, 10), (10, 1));
        assert_eq!(fit(1000, 700, 0), (1, 1));
        assert_eq!(fit(u32::MAX, u32::MAX, 500), (500, 500));
    }

    #[test]
    fn formats() {
        let shm = |name: &[u8; 4]| u32::from_le_bytes(*name);
        // Two pixels, 1 2 3 and 4 5 6, in every order there is.
        for (number, row) in [
            (0, vec![3, 2, 1, 9, 6, 5, 4, 9]),
            (1, vec![3, 2, 1, 9, 6, 5, 4, 9]),
            (shm(b"XB24"), vec![1, 2, 3, 9, 4, 5, 6, 9]),
            (shm(b"AB24"), vec![1, 2, 3, 9, 4, 5, 6, 9]),
            (shm(b"RG24"), vec![3, 2, 1, 6, 5, 4]),
            (shm(b"BG24"), vec![1, 2, 3, 4, 5, 6]),
        ] {
            let format = Format::from_shm(number).unwrap();
            assert_eq!(row.len(), format.bytes() * 2);
            let mut rgb = [0; 6];
            format.unpack(&row, &mut rgb);
            assert_eq!(rgb, [1, 2, 3, 4, 5, 6], "{format:?}");
        }
        let word = |high: u32, middle: u32, low: u32| {
            (3 << 30 | high << 20 | middle << 10 | low).to_le_bytes()
        };
        for (name, row) in [
            (b"XR30", word(1023, 512, 4)),
            (b"AR30", word(1023, 512, 4)),
            (b"XB30", word(4, 512, 1023)),
            (b"AB30", word(4, 512, 1023)),
        ] {
            let mut rgb = [0; 3];
            Format::from_shm(shm(name)).unwrap().unpack(&row, &mut rgb);
            assert_eq!(rgb, [255, 128, 1]);
        }
        for unknown in [2, shm(b"NV12"), shm(b"RG16"), u32::MAX] {
            assert_eq!(Format::from_shm(unknown), None);
        }
    }
}
