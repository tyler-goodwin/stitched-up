/// Hoop codes stored in the JEF header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hoop {
    #[default]
    H110x110 = 0,
    H50x50 = 1,
    H140x200 = 2,
    H126x110 = 3,
    H200x200 = 4,
}

impl Hoop {
    /// Hoop size in millimetres, `(width, height)`.
    pub fn size_mm(self) -> (f64, f64) {
        match self {
            Hoop::H110x110 => (110.0, 110.0),
            Hoop::H50x50 => (50.0, 50.0),
            Hoop::H140x200 => (140.0, 200.0),
            Hoop::H126x110 => (126.0, 110.0),
            Hoop::H200x200 => (200.0, 200.0),
        }
    }

    pub fn from_code(code: i32) -> Option<Hoop> {
        Some(match code {
            0 => Hoop::H110x110,
            1 => Hoop::H50x50,
            2 => Hoop::H140x200,
            3 => Hoop::H126x110,
            4 => Hoop::H200x200,
            _ => return None,
        })
    }
}
