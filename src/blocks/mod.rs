pub mod calls;
mod checks;
mod clocks;
pub mod description;
mod documents;
mod feeds;
mod fields;
pub mod http;
mod maps;
mod matching;
pub mod plans;
mod reads;
pub mod records;
mod words;
mod writes;

pub use calls::{Asked, Look, idle, look, run};
pub use description::{Block, Call, Described, Description};
pub use documents::Documents;
pub use records::Store;

pub use fields::name as name_of;

pub trait Names {
    fn tenant(&self) -> String;
    fn user(&self) -> Option<String>;
    fn user_name(&self, id: &str) -> String;
    fn resolve(&self, name: &str) -> String;
    fn fresh_id(&self) -> String;
}

#[cfg(test)]
mod tests;
