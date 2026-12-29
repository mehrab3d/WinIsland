//! RGB colors are stored exactly as chosen. Only the foreground on dark
//! surfaces is lightened when needed to keep text and controls readable.
use serde::{Deserialize, Serialize};

pub const PRESETS: [(&str, u32); 8] = [
    ("Mint", 0x9cead6),
    ("Sky", 0x77d7ff),
    ("Blue", 0x81adff),
    ("Violet", 0xb79aff),
    ("Rose", 0xff93c1),
    ("Coral", 0xff927f),
    ("Amber", 0xffc568),
    ("Lime", 0xc1e880),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Accent {
    pub preset: Option<usize>,
    pub custom: u32,
}

impl Default for Accent {
    fn default() -> Self {
        Self {
            preset: Some(0),
            custom: PRESETS[0].1,
        }
    }
}

impl Accent {
    pub fn validate(&mut self) {
        if self.custom > 0xffffff {
            self.custom = Self::default().custom;
        }
        if self.preset.is_some_and(|i| i >= PRESETS.len()) {
            self.preset = Self::default().preset;
        }
    }

    pub fn selected(self) -> (&'static str, u32) {
        self.preset
            .and_then(|i| PRESETS.get(i).copied())
            .unwrap_or(("Custom", self.custom))
    }

    pub fn foreground(self) -> u32 {
        let (_, rgb) = self.selected();
        if self.preset.is_some() || luminance(rgb) >= 0.30 {
            return rgb;
        }
        // Find the smallest white mix with >4.5:1 contrast on the row background.
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..8 {
            let mid = (lo + hi) * 0.5;
            if luminance(blend(rgb, 0xffffff, mid)) < 0.30 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        blend(rgb, 0xffffff, hi)
    }
}

pub fn blend(from: u32, to: u32, amount: f32) -> u32 {
    let mix = |shift: u32| {
        let a = ((from >> shift) & 255) as f32;
        let b = ((to >> shift) & 255) as f32;
        (a + (b - a) * amount.clamp(0., 1.)).round() as u32
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

fn luminance(rgb: u32) -> f32 {
    let linear = |shift: u32| {
        let x = ((rgb >> shift) & 255) as f32 / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_remain_legible_without_changing_the_saved_color() {
        for (preset, &(_, rgb)) in PRESETS.iter().enumerate() {
            let accent = Accent {
                preset: Some(preset),
                ..Accent::default()
            };
            assert_eq!(accent.foreground(), rgb);
            assert!(luminance(rgb) >= 0.30);
        }
        for custom in [0, 0x101010, 0xff0000, 0x0000ff, 0xffee66, 0xffffff] {
            let accent = Accent {
                preset: None,
                custom,
            };
            assert_eq!(accent.selected(), ("Custom", custom));
            assert!(luminance(accent.foreground()) >= 0.30);
            if luminance(custom) >= 0.30 {
                assert_eq!(accent.foreground(), custom);
            }
        }
    }
}
