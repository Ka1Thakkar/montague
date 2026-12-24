//! LUTs: tables of colours read from `.cube` files, as cameras and other
//! editors make them.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;

use crate::project::{Project, TrackKind};

/// The most colours along a side: the largest any editor writes.
const MOST: usize = 129;

/// A table of colours: what each of `size`³ evenly spaced colours becomes.
#[derive(Debug, PartialEq)]
pub struct Cube {
    pub size: usize,
    /// The colours at the table's first and last places.
    pub from: [f32; 3],
    pub to: [f32; 3],
    /// Red, green and blue from 0 to 1, red changing fastest and blue
    /// slowest.
    pub colors: Vec<[f32; 3]>,
}

impl Cube {
    pub fn load(path: &Path) -> Result<Arc<Cube>, String> {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let file = std::fs::File::open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("the LUT {name} isn't where it was"),
            _ => format!("couldn't open the LUT {name}: {e}"),
        })?;
        Self::parse(BufReader::new(file)).map(Arc::new).map_err(|e| format!("couldn't read the LUT {name}: {e}"))
    }

    pub fn parse(text: impl BufRead) -> Result<Cube, String> {
        let mut size = None;
        let (mut from, mut to) = ([0.0; 3], [1.0; 3]);
        let mut colors = Vec::new();
        for line in text.split(b'\n') {
            // A title can be in any encoding.
            let line = line.map_err(|e| e.to_string())?;
            let line = String::from_utf8_lossy(&line);
            let line = line.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut words = line.split_whitespace();
            let first = words.next().unwrap_or_default();
            let numbers = |words: std::str::SplitWhitespace| -> Result<Vec<f32>, String> {
                words.map(|w| w.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("“{w}” isn't a number"))).collect()
            };
            let three = |v: Vec<f32>| <[f32; 3]>::try_from(v).map_err(|_| "a colour needs three numbers".to_string());
            match first {
                "TITLE" => {}
                "LUT_3D_SIZE" => {
                    let n = words.next().and_then(|w| w.parse().ok()).filter(|n| (2..=MOST).contains(n));
                    size = Some(n.ok_or_else(|| format!("its size must be from 2 to {MOST}"))?);
                }
                "LUT_1D_SIZE" => return Err("it is a 1D LUT, and only 3D ones are supported".into()),
                "DOMAIN_MIN" => from = three(numbers(words)?)?,
                "DOMAIN_MAX" => to = three(numbers(words)?)?,
                "LUT_3D_INPUT_RANGE" => match numbers(words)?[..] {
                    [a, b] => (from, to) = ([a; 3], [b; 3]),
                    _ => return Err("its input range needs two numbers".into()),
                },
                // A word some program added.
                w if w.starts_with(|c: char| c.is_ascii_alphabetic()) => {}
                _ => {
                    let size: usize = size.ok_or("it isn't a 3D LUT")?;
                    if colors.len() == size.pow(3) {
                        return Err("it has more colours than its size says".into());
                    }
                    colors.push(three(numbers(line.split_whitespace())?)?.map(|v| if v > 0.0 { v.min(1.0) } else { 0.0 }));
                }
            }
        }
        let size = size.ok_or("it isn't a 3D LUT")?;
        if colors.len() != size.pow(3) {
            return Err(format!("it has {} colours where there should be {}", colors.len(), size.pow(3)));
        }
        if (0..3).any(|i| from[i] >= to[i]) {
            return Err("its range is empty".into());
        }
        Ok(Cube { size, from, to, colors })
    }

    /// Its colours as the GPU takes them: half floats, four to a colour.
    pub(super) fn texels(&self) -> Vec<[u16; 4]> {
        self.colors.iter().map(|c| [half(c[0]), half(c[1]), half(c[2]), half(1.0)]).collect()
    }
}

/// `v`, from 0 (not -0) to 1, as a half float. Those too small for a normal one, under
/// a hundredth of the least step on screen, become 0.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let exponent = (bits >> 23) as i32 - 127 + 15;
    if exponent <= 0 {
        return 0;
    }
    // Rounded: a carry out of the fraction goes into the exponent, rightly.
    (((exponent as u32) << 10 | (bits >> 13) & 0x3ff) + ((bits >> 12) & 1)) as u16
}

/// Whether every LUT that shows in `project` can be read. The preview does
/// without one that can't, which a finished file mustn't.
pub fn check(project: &Project) -> Result<(), String> {
    let mut paths: Vec<_> = project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Video && !t.hidden)
        .flat_map(|t| &t.clips)
        .filter_map(|c| c.grade.lut.as_ref().filter(|l| l.amount > 0.0))
        .map(|l| &l.path)
        .collect();
    paths.sort();
    paths.dedup();
    paths.into_iter().try_for_each(|p| Cube::load(p).map(drop))
}

/// Why the LUT at `path` can't be used, if it can't.
#[tauri::command]
pub async fn lut_check(path: std::path::PathBuf) -> Result<(), String> {
    Cube::load(&path).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(text: &str) -> Result<Cube, String> {
        Cube::parse(text.as_bytes())
    }

    const EIGHT: &str = "0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    #[test]
    fn reads_what_editors_write() {
        let plain = cube(&format!("TITLE \"Warm\"\n# made by hand\nLUT_3D_SIZE 2\n\n{EIGHT}")).unwrap();
        assert_eq!((plain.size, plain.from, plain.to), (2, [0.0; 3], [1.0; 3]));
        assert_eq!(plain.colors[1], [1.0, 0.0, 0.0], "red changes fastest");
        let windows = format!("\u{feff}LUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\nLUT_IN_VIDEO_RANGE\n{EIGHT}").replace('\n', "\r\n");
        assert_eq!(cube(&windows).unwrap().to, [2.0; 3]);
        assert_eq!(cube(&format!("LUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE -1 3\n{EIGHT}")).unwrap().from, [-1.0; 3]);
        // Out of range, as some are by a hair, is brought back in.
        assert_eq!(cube(&format!("LUT_3D_SIZE 2\n{}", EIGHT.replacen("0 0 0", "-0.001 1.02 1e-9", 1))).unwrap().colors[0], [0.0, 1.0, 1e-9]);
        // Which -0 would not be, as its sign is another bit.
        assert_eq!(cube(&format!("LUT_3D_SIZE 2\n{}", EIGHT.replacen("0 0 0", "-0.000000 -0 0", 1))).unwrap().texels()[0], [0, 0, 0, 0x3c00]);
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(cube("LUT_1D_SIZE 16\n0 0 0").unwrap_err().contains("1D"));
        assert!(cube("hello\n").unwrap_err().contains("isn't a 3D LUT"));
        assert!(cube("0 0 0\n").is_err());
        assert!(cube("LUT_3D_SIZE 2\n0 0 0\n").unwrap_err().contains("1 colours"));
        assert!(cube(&format!("LUT_3D_SIZE 2\n{EIGHT}1 1 1\n")).unwrap_err().contains("more"));
        assert!(cube("LUT_3D_SIZE 4000000000\n").is_err());
        assert!(cube("LUT_3D_SIZE 2\n0 nan 0\n").unwrap_err().contains("nan"));
        assert!(cube(&format!("LUT_3D_SIZE 2\nDOMAIN_MAX 0 0 0\n{EIGHT}")).is_err());
        assert!(Cube::load(Path::new("/nowhere/Warm.cube")).unwrap_err().contains("Warm.cube isn't where it was"));
    }

    #[test]
    fn half_floats_are_near_enough() {
        for (v, bits) in [(0.0, 0), (1.0, 0x3c00), (0.5, 0x3800), (0.25, 0x3400), (0.999_99, 0x3c00), (1e-9, 0)] {
            assert_eq!(half(v), bits, "{v}");
        }
        for i in 1..=1000u16 {
            let v = f32::from(i) / 1000.0;
            let h = half(v);
            let back = f32::from(h & 0x3ff | 0x400) * 2f32.powi(i32::from(h >> 10) - 25);
            assert!((back - v).abs() < 5e-4, "{v} became {back}");
        }
    }
}
