//! The administrator's post-its and tasks: their kinds and colours.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Note,
    Task,
}

impl NoteKind {
    pub const ALL: [NoteKind; 2] = [NoteKind::Note, NoteKind::Task];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Task => "task",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "Nota",
            Self::Task => "Tarefa",
        }
    }
}

/// The colour of a post-it. Each maps to one of the theme's soft colours in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteColor {
    Sand,
    Green,
    Blue,
    Rose,
}

impl NoteColor {
    pub const ALL: [NoteColor; 4] = [Self::Sand, Self::Green, Self::Blue, Self::Rose];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sand => "sand",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Rose => "rose",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sand => "Areia",
            Self::Green => "Verde",
            Self::Blue => "Azul",
            Self::Rose => "Rosa",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_colours_round_trip_through_their_stored_names() {
        for kind in NoteKind::ALL {
            assert_eq!(NoteKind::parse(kind.as_str()), Some(kind));
        }
        for color in NoteColor::ALL {
            assert_eq!(NoteColor::parse(color.as_str()), Some(color));
        }
        assert_eq!(NoteKind::parse("memo"), None);
        assert_eq!(NoteColor::parse("purple"), None);
    }
}
