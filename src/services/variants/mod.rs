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
