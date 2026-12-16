//! The fixed Janome thread palette that JEF files index into.
//!
//! JEF files do not store RGB colors; they store an index into this table
//! (1-based). The table and values come from pyembroidery (MIT), see
//! THIRD_PARTY_NOTICES.md. RGB values are approximate and only used for
//! previews and nearest-color matching.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JefColor {
    pub rgb: u32,
    pub name: &'static str,
    pub code: &'static str,
}

const fn c(rgb: u32, name: &'static str, code: &'static str) -> JefColor {
    JefColor { rgb, name, code }
}

/// Number of usable palette entries (indices `1..=PALETTE_LEN`).
pub const PALETTE_LEN: usize = 78;

static PALETTE: [JefColor; PALETTE_LEN] = [
    c(0x000000, "Black", "002"),
    c(0xFFFFFF, "White", "001"),
    c(0xFFFF17, "Yellow", "204"),
    c(0xFF6600, "Orange", "203"),
    c(0x2F5933, "Olive Green", "219"),
    c(0x237336, "Green", "226"),
    c(0x65C2C8, "Sky", "217"),
    c(0xAB5A96, "Purple", "208"),
    c(0xF669A0, "Pink", "201"),
    c(0xFF0000, "Red", "225"),
    c(0xB1704E, "Brown", "214"),
    c(0x0B2F84, "Blue", "207"),
    c(0xE4C35D, "Gold", "003"),
    c(0x481A05, "Dark Brown", "205"),
    c(0xAC9CC7, "Pale Violet", "209"),
    c(0xFCF294, "Pale Yellow", "210"),
    c(0xF999B7, "Pale Pink", "211"),
    c(0xFAB381, "Peach", "212"),
    c(0xC9A480, "Beige", "213"),
    c(0x970533, "Wine Red", "215"),
    c(0xA0B8CC, "Pale Sky", "216"),
    c(0x7FC21C, "Yellow Green", "218"),
    c(0xE5E5E5, "Silver Gray", "220"),
    c(0x889B9B, "Gray", "221"),
    c(0x98D6BD, "Pale Aqua", "227"),
    c(0xB2E1E3, "Baby Blue", "228"),
    c(0x368BA0, "Powder Blue", "229"),
    c(0x4F83AB, "Bright Blue", "230"),
    c(0x386A91, "Slate Blue", "231"),
    c(0x071650, "Navy Blue", "232"),
    c(0xF999A2, "Salmon Pink", "233"),
    c(0xF9676B, "Coral", "234"),
    c(0xE3311F, "Burnt Orange", "235"),
    c(0xE2A188, "Cinnamon", "236"),
    c(0xB59474, "Umber", "237"),
    c(0xE4CF99, "Blond", "238"),
    c(0xFFCB00, "Sunflower", "239"),
    c(0xE1ADD4, "Orchid Pink", "240"),
    c(0xC3007E, "Peony Purple", "241"),
    c(0x80004B, "Burgundy", "242"),
    c(0x540571, "Royal Purple", "243"),
    c(0xB10525, "Cardinal Red", "244"),
    c(0xCAE0C0, "Opal Green", "245"),
    c(0x899856, "Moss Green", "246"),
    c(0x5C941A, "Meadow Green", "247"),
    c(0x003114, "Dark Green", "248"),
    c(0x5DAE94, "Aquamarine", "249"),
    c(0x4CBF8F, "Emerald Green", "250"),
    c(0x007772, "Peacock Green", "251"),
    c(0x595B61, "Dark Gray", "252"),
    c(0xFFFFF2, "Ivory White", "253"),
    c(0xB15818, "Hazel", "254"),
    c(0xCB8A07, "Toast", "255"),
    c(0x986C80, "Salmon", "256"),
    c(0x98692D, "Cocoa Brown", "257"),
    c(0x4D3419, "Sienna", "258"),
    c(0x4C330B, "Sepia", "259"),
    c(0x33200A, "Dark Sepia", "260"),
    c(0x523A97, "Violet Blue", "261"),
    c(0x0D217E, "Blue Ink", "262"),
    c(0x1E77AC, "Sola Blue", "263"),
    c(0xB2DD53, "Green Dust", "264"),
    c(0xF33689, "Crimson", "265"),
    c(0xDE649E, "Floral Pink", "266"),
    c(0x984161, "Wine", "267"),
    c(0x4C5612, "Olive Drab", "268"),
    c(0x4C881F, "Meadow", "269"),
    c(0xE4DE79, "Mustard", "270"),
    c(0xCB8A1A, "Yellow Ocher", "271"),
    c(0xCBA21C, "Old Gold", "272"),
    c(0xFF9805, "Honey Dew", "273"),
    c(0xFCB257, "Tangerine", "274"),
    c(0xFFE505, "Canary Yellow", "275"),
    c(0xF0331F, "Vermilion", "202"),
    c(0x1A842D, "Bright Green", "206"),
    c(0x386CAE, "Ocean Blue", "222"),
    c(0xE3C4B4, "Beige Gray", "223"),
    c(0xE3AC81, "Bamboo", "224"),
];

/// Look up a palette entry by its 1-based JEF index.
pub fn color(index: u8) -> Option<&'static JefColor> {
    (index as usize).checked_sub(1).and_then(|i| PALETTE.get(i))
}

/// All entries as `(index, color)` pairs, with 1-based indices.
pub fn entries() -> impl Iterator<Item = (u8, &'static JefColor)> {
    PALETTE.iter().enumerate().map(|(i, c)| (i as u8 + 1, c))
}

/// The palette index whose color is closest to `rgb` (weighted RGB distance).
pub fn nearest(rgb: [u8; 3]) -> u8 {
    let dist = |c: &JefColor| {
        let (r, g, b) = (
            (c.rgb >> 16) as i32,
            ((c.rgb >> 8) & 0xFF) as i32,
            (c.rgb & 0xFF) as i32,
        );
        let (dr, dg, db) = (r - rgb[0] as i32, g - rgb[1] as i32, b - rgb[2] as i32);
        // "Redmean" approximation: cheap and much closer to perception than plain RGB.
        let rm = (r + rgb[0] as i32) / 2;
        (2 * 256 + rm) * dr * dr + 4 * 256 * dg * dg + (2 * 256 + (255 - rm)) * db * db
    };
    entries()
        .min_by_key(|(_, c)| dist(c))
        .map(|(i, _)| i)
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_are_one_based() {
        assert_eq!(color(1).unwrap().name, "Black");
        assert_eq!(color(78).unwrap().name, "Bamboo");
        assert!(color(0).is_none());
        assert!(color(79).is_none());
    }

    #[test]
    fn nearest_exact_matches() {
        assert_eq!(nearest([0xFF, 0x00, 0x00]), 10); // Red
        assert_eq!(nearest([0xFF, 0xFF, 0xFF]), 2); // White
        assert_eq!(nearest([0x00, 0x00, 0x00]), 1); // Black
    }
}
