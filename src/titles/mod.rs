pub const DESCRIPTIONS: [&str; 3] = [
    include_str!("application_config.toml"),
    include_str!("scarlet_violet.toml"),
    include_str!("splatoon_3.toml"),
];
pub const NEX_SHARED: [(&str, &str); 1] = [("eagle", include_str!("nex/shared/eagle.toml"))];

pub const NEX: [&str; 12] = [
    include_str!("nex/mario_kart_8_deluxe.toml"),
    include_str!("nex/mario_party_superstars.toml"),
    include_str!("nex/mario_strikers_battle_league.toml"),
    include_str!("nex/monster_hunter_generations_ultimate.toml"),
    include_str!("nex/nintendo_switch_sports.toml"),
    include_str!("nex/pac_man_99.toml"),
    include_str!("nex/splatoon_2.toml"),
    include_str!("nex/super_mario_bros_35.toml"),
    include_str!("nex/super_mario_maker_2.toml"),
    include_str!("nex/super_mario_odyssey.toml"),
    include_str!("nex/super_smash_bros_ultimate.toml"),
    include_str!("nex/tetris_99.toml"),
];
pub const HTTP: [&str; 1] = [include_str!("animal_crossing.toml")];

#[cfg(test)]
mod tests;
