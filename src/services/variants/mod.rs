mod eagle;
mod mhxx;
mod mk8d;

use serde::Deserialize;

use super::{Served, serve};

pub use mk8d::Tournaments;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    #[default]
    Common,
    Mk8d,
    Mhxx,
    Eagle,
}

#[derive(Deserialize)]
struct Title {
    ids: Vec<String>,
    protocols: Variant,
}

#[derive(Deserialize)]
struct Titles {
    title: Vec<Title>,
}

impl Variant {
    pub fn of(title_id: u64) -> Self {
        let titles: Titles = toml::from_str(crate::titles::NEX).expect("src/titles/nex.toml");
        let wanted = format!("{title_id:016X}");
        titles
            .title
            .iter()
            .find(|t| t.ids.iter().any(|id| id.eq_ignore_ascii_case(&wanted)))
            .map(|t| t.protocols)
            .unwrap_or_default()
    }
}

pub fn served(variant: Variant) -> &'static [Served] {
    match variant {
        Variant::Common => &[],
        Variant::Mk8d => serve![
            matchmaking_mk8d::matchmake_extension_mk8d,
            ranking_mk8d::ranking_mk8d,
        ],
        Variant::Mhxx => serve![matchmaking_mhxx::matchmake_extension_mhxx],
        Variant::Eagle => serve![
            matchmaking_eagle::matchmake_referee,
            ranking2_eagle::ranking2
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_picks_its_protocols() {
        assert_eq!(Variant::of(0x0100152000022000), Variant::Mk8d);
        assert_eq!(Variant::of(0x010047700D540000), Variant::Common);
    }
}
