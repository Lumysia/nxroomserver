mod clubhouse;
pub mod scarlet_violet;

pub struct Title {
    pub name: &'static str,
    pub title_id: u64,
    pub nex_version: u32,
}

pub const ALL: &[Title] = &[clubhouse::TITLE];

const GENERIC: Title = Title {
    name: "a NEX game",
    title_id: 0,
    nex_version: 40600,
};

pub fn find(title_id: u64) -> &'static Title {
    ALL.iter()
        .find(|t| t.title_id == title_id)
        .unwrap_or(&GENERIC)
}
