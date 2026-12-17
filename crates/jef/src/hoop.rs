/// The hoops a design can be made for.
///
/// Only five of them have a code in the JEF header that we know of; see [`Hoop::code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hoop {
    #[default]
    H110x110,
    H50x50,
    H140x200,
    H126x110,
    H200x200,
    H140x140,
    H230x200,
    H200x280,
    H200x360,
    H230x300,
    H280x280,
    H280x460,
}

impl Hoop {
    /// Every hoop, smallest first.
    pub const ALL: [Hoop; 12] = [
        Hoop::H50x50,
        Hoop::H110x110,
        Hoop::H126x110,
        Hoop::H140x140,
        Hoop::H140x200,
        Hoop::H200x200,
        Hoop::H230x200,
        Hoop::H200x280,
        Hoop::H230x300,
        Hoop::H200x360,
        Hoop::H280x280,
        Hoop::H280x460,
    ];

    /// What Janome calls it. Letters are the Memory Craft 300E/350E names, the others are from
    /// the larger machines (their hoops carry a suffix per model, such as SQ14b).
    pub fn name(self) -> &'static str {
        match self {
            Hoop::H50x50 => "Hoop C",
            Hoop::H110x110 => "Standard",
            Hoop::H126x110 => "Hoop A/F",
            Hoop::H140x140 => "SQ14",
            Hoop::H140x200 => "Hoop B",
            Hoop::H200x200 => "SQ20",
            Hoop::H230x200 => "Giga D",
            Hoop::H200x280 => "RE28",
            Hoop::H230x300 => "GR",
            Hoop::H200x360 => "RE36",
            Hoop::H280x280 => "SQ28",
            Hoop::H280x460 => "RE46",
        }
    }

    /// Name and size, for people: `Hoop A (126x110 mm)`.
    pub fn label(self) -> String {
        let (w, h) = self.size_mm();
        format!("{} ({w}x{h} mm)", self.name())
    }

    /// Hoop size in millimetres, `(width, height)`.
    pub fn size_mm(self) -> (f64, f64) {
        match self {
            Hoop::H110x110 => (110.0, 110.0),
            Hoop::H50x50 => (50.0, 50.0),
            Hoop::H140x200 => (140.0, 200.0),
            Hoop::H126x110 => (126.0, 110.0),
            Hoop::H200x200 => (200.0, 200.0),
            Hoop::H140x140 => (140.0, 140.0),
            Hoop::H230x200 => (230.0, 200.0),
            Hoop::H200x280 => (200.0, 280.0),
            Hoop::H200x360 => (200.0, 360.0),
            Hoop::H230x300 => (230.0, 300.0),
            Hoop::H280x280 => (280.0, 280.0),
            Hoop::H280x460 => (280.0, 460.0),
        }
    }

    /// The hoop's code in the JEF header, if it is one of the five that are known.
    pub fn known_code(self) -> Option<i32> {
        Some(match self {
            Hoop::H110x110 => 0,
            Hoop::H50x50 => 1,
            Hoop::H140x200 => 2,
            Hoop::H126x110 => 3,
            Hoop::H200x200 => 4,
            _ => return None,
        })
    }

    /// The code written to the JEF header. Hoops without a known one get 0, as other writers do
    /// for designs larger than the hoops they know.
    pub fn code(self) -> i32 {
        self.known_code().unwrap_or(0)
    }

    pub fn from_code(code: i32) -> Option<Hoop> {
        Hoop::ALL.into_iter().find(|h| h.known_code() == Some(code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codes_read_back_and_unknown_ones_do_not() {
        for code in 0..5 {
            assert_eq!(Hoop::from_code(code).unwrap().code(), code);
        }
        assert_eq!(Hoop::from_code(5), None);
        assert_eq!(Hoop::H230x300.known_code(), None);
        assert_eq!(Hoop::H230x300.code(), 0);
        assert_eq!(Hoop::H126x110.label(), "Hoop A/F (126x110 mm)");
    }
}
