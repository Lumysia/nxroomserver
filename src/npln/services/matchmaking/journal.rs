use std::collections::HashMap;

use log::info;

use super::{Room, last};

const KNOWN: usize = 4096;

#[derive(Default)]
pub struct Journal {
    players: Numbers,
    rooms: Numbers,
    found: HashMap<usize, usize>,
}

#[derive(Default)]
struct Numbers {
    given: HashMap<String, usize>,
    count: usize,
}

impl Numbers {
    fn of(&mut self, key: &str) -> usize {
        if let Some(n) = self.given.get(key) {
            return *n;
        }
        if self.given.len() >= KNOWN {
            self.given.clear();
        }
        self.count += 1;
        self.given.insert(key.to_string(), self.count);
        self.count
    }
}

fn plain(config: &str) -> String {
    last(config)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(64)
        .collect()
}

impl Journal {
    pub fn search(&mut self, user: &str, config: &str, did: &str) {
        let player = self.players.of(user);
        info!("match player {player} {did} {}", plain(config));
    }

    pub fn room(&mut self, user: &str, did: &str, room: &Room) {
        let line = self.entry(user, did, room);
        info!("{line}");
    }

    fn entry(&mut self, user: &str, did: &str, room: &Room) -> String {
        let player = self.players.of(user);
        let place = self.place(room);
        format!("match player {player} {did} {place}")
    }

    pub fn refused(&mut self, user: &str, why: &str, room: &Room) {
        let player = self.players.of(user);
        let place = self.place(room);
        info!("match player {player} is refused {place}: {why}");
    }

    pub fn door(&mut self, room: &Room, before: bool) {
        let open = room.session.can_participate;
        if open != before {
            let place = self.place(room);
            let now = if open { "opened" } else { "closed" };
            info!("match {place} is {now}");
        }
    }

    pub fn battle(&mut self, room: &Room, did: &str) {
        let place = self.place(room);
        info!("match battle in {place} is {did}");
    }

    pub fn listed(&mut self, user: &str, count: usize) {
        let player = self.players.of(user);
        if self.found.len() >= KNOWN {
            self.found.clear();
        }
        if self.found.insert(player, count) != Some(count) {
            info!("match player {player} looks for rooms and finds {count}");
        }
    }

    fn place(&mut self, room: &Room) -> String {
        format!(
            "room {} of {}, {} of {}",
            self.rooms.of(&room.session.name),
            plain(&room.config),
            room.members.len(),
            room.session.max_participant_count
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::npln::proto::nn::npln::matchmaking::v1::GameSession;

    #[test]
    fn a_line_numbers_players_and_rooms_and_names_neither() {
        let room = |name: &str| Room {
            session: GameSession {
                name: format!("tenants/t-secret/gameSessions/{name}"),
                max_participant_count: 10,
                ..Default::default()
            },
            config: "tenants/t-secret/matchmakingConfigs/private_match_config".into(),
            members: Vec::new(),
            matched: false,
            rule: None,
        };
        let mut journal = Journal::default();
        let (one, two) = (room("gs-secret-1"), room("gs-secret-2"));
        assert_eq!(
            journal.entry("u-secret-1", "opens", &one),
            "match player 1 opens room 1 of private_match_config, 0 of 10"
        );
        assert_eq!(
            journal.entry("u-secret-2", "joins", &two),
            "match player 2 joins room 2 of private_match_config, 0 of 10"
        );
        assert_eq!(
            journal.entry("u-secret-1", "leaves", &one),
            "match player 1 leaves room 1 of private_match_config, 0 of 10"
        );
    }
}
