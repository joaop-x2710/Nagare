//! Os estilos de legenda, como propriedades do mpv.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    File,
    Nagare,
    Shadow,
    Box,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Look {
    pub const ALL: [Look; 4] = [Look::File, Look::Nagare, Look::Shadow, Look::Box];

    pub fn key(self) -> &'static str {
        match self {
            Look::File => "arquivo",
            Look::Nagare => "nagare",
            Look::Shadow => "sombra",
            Look::Box => "caixa",
        }
    }

    pub fn from_key(key: Option<&str>) -> Look {
        Look::ALL.into_iter().find(|l| Some(l.key()) == key).unwrap_or(Look::File)
    }
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Small, Size::Medium, Size::Large];

    pub fn key(self) -> &'static str {
        match self {
            Size::Small => "pequena",
            Size::Medium => "media",
            Size::Large => "grande",
        }
    }

    pub fn from_key(key: Option<&str>) -> Size {
        Size::ALL.into_iter().find(|s| Some(s.key()) == key).unwrap_or(Size::Medium)
    }
}

/// Todo estilo devolve as mesmas propriedades, pra trocar de um pro outro sem deixar resto.
pub fn options(look: Look, size: Size) -> Vec<(&'static str, String)> {
    let (font, bold, points, outline, edge, blur, shadow, back, border) = match look {
        Look::File | Look::Nagare => {
            ("Trebuchet MS", "yes", 44, 4, "#FF000000", 0, 2, "#FF000000", "outline-and-shadow")
        }
        // sem contorno o desfoque borra a própria letra: a sombra suave precisa deste, fino e translúcido
        Look::Shadow => ("Arial", "no", 42, 1, "#90000000", 2, 2, "#90000000", "outline-and-shadow"),
        // na background-box a cor é a sub-back-color e a folga é a sub-shadow-offset
        Look::Box => ("Arial", "no", 40, 0, "#FF000000", 0, 5, "#CC000000", "background-box"),
    };
    let scale = match size {
        Size::Small => "0.82",
        Size::Medium => "1",
        Size::Large => "1.22",
    };
    [
        ("sub-ass-override", if look == Look::File { "scale" } else { "force" }.to_string()),
        ("sub-font", font.to_string()),
        ("sub-bold", bold.to_string()),
        ("sub-font-size", points.to_string()),
        ("sub-color", "#FFFFFFFF".to_string()),
        ("sub-outline-color", edge.to_string()),
        ("sub-outline-size", outline.to_string()),
        ("sub-blur", blur.to_string()),
        ("sub-shadow-offset", shadow.to_string()),
        ("sub-back-color", back.to_string()),
        ("sub-border-style", border.to_string()),
        ("sub-margin-y", "30".to_string()),
        ("sub-scale", scale.to_string()),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estilo_e_tamanho_ida_e_volta() {
        for look in Look::ALL {
            assert_eq!(Look::from_key(Some(look.key())), look);
        }
        for size in Size::ALL {
            assert_eq!(Size::from_key(Some(size.key())), size);
        }
        assert_eq!((Look::from_key(Some("x")), Size::from_key(None)), (Look::File, Size::Medium));
    }

    #[test]
    fn todo_estilo_define_tudo() {
        let keys = |look| options(look, Size::Medium).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        for look in [Look::Nagare, Look::Shadow, Look::Box] {
            assert_eq!(keys(look), keys(Look::File));
            assert!(options(look, Size::Large).contains(&("sub-ass-override", "force".into())));
            assert!(options(look, Size::Large).contains(&("sub-scale", "1.22".into())));
        }
        assert!(options(Look::File, Size::Small).contains(&("sub-ass-override", "scale".into())));
    }
}
