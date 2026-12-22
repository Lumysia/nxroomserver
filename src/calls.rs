use std::collections::BTreeSet;
use std::sync::Mutex;

use log::info;

const KINDS: usize = 1024;

#[derive(Default)]
pub struct Seen(Mutex<BTreeSet<(String, String)>>);

impl Seen {
    pub fn note(&self, call: &str, outcome: &str) {
        if self.is_new(call, outcome) {
            info!("first call {call} -> {outcome}");
        }
    }

    fn is_new(&self, call: &str, outcome: &str) -> bool {
        let mut seen = crate::sync::lock(&self.0);
        seen.len() < KINDS && seen.insert((call.into(), outcome.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_outcome_of_a_call_is_told_once() {
        let seen = Seen::default();
        assert!(seen.is_new("Match Making 3", "ok"));
        assert!(!seen.is_new("Match Making 3", "ok"));
        assert!(seen.is_new("Match Making 3", "0x80010002"));
        assert!(Seen::default().is_new("Match Making 3", "ok"));
    }

    #[test]
    fn a_game_cannot_make_the_list_grow_without_end() {
        let seen = Seen::default();
        let told = (0..2 * KINDS).filter(|n| seen.is_new(&n.to_string(), "ok"));
        assert_eq!(told.count(), KINDS);
    }
}
