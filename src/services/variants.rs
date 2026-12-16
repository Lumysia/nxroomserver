use super::Served;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Variant {
    #[default]
    Common,
}

impl Variant {
    pub fn of(_title_id: u64) -> Self {
        Self::Common
    }
}

pub fn served(_variant: Variant) -> &'static [Served] {
    &[]
}
