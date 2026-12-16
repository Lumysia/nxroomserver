pub mod calls;
pub mod description;
mod fields;
mod matching;
mod reads;
pub mod records;
mod writes;

pub use calls::{Look, look, run};
pub use description::{Block, Call, Described, Description};
pub use records::Store;

pub trait Names {
    fn tenant(&self) -> String;
    fn user(&self) -> Option<String>;
    fn user_name(&self, id: &str) -> String;
    fn user_in(&self, name: &str) -> String;
    fn resolve(&self, name: &str) -> String;
    fn fresh_id(&self) -> String;
}

#[cfg(test)]
mod tests;
