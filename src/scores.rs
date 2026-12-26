use std::collections::BTreeSet;
use std::sync::Mutex;

use prost::Message;

use crate::npln::proto::nn::npln::leaderboard::v1::Score as NplnScore;
use crate::npln::services::leaderboard::season_of;
use crate::services::{RANKING_SCORES, RANKING2_SCORES, RankingScore};

/// A kept record read as a score on a board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Score {
    /// The start of the record's key that every score on the same board shares.
    pub board: String,
    /// What the game calls the board: a number, or the category of an NPLN name in words, with its
    /// season when the game numbers them.
    pub name: String,
    /// What was scored: a score sent as a high ceiling minus something is that something, and the
    /// lowest wins.
    pub value: i64,
    /// None when the game doesn't say which end of the board wins.
    pub lower_is_better: Option<bool>,
    /// Seconds since 1970, None when the record holds no time.
    pub time: Option<u64>,
}

const CEILINGS: [i64; 13] = [
    1_000_000_000,
    10_000_000_000,
    100_000_000_000,
    1_000_000_000_000,
    10_000_000_000_000,
    100_000_000_000_000,
    1_000_000_000_000_000,
    10_000_000_000_000_000,
    100_000_000_000_000_000,
    1_000_000_000_000_000_000,
    i32::MAX as i64,
    u32::MAX as i64,
    i64::MAX,
];
const CURRENT: &str = "current";
const ROOM_BELOW: i64 = 1000;

fn below_ceiling(score: i64) -> Option<i64> {
    CEILINGS.into_iter().find_map(|ceiling| {
        let below = ceiling.checked_sub(score)?;
        (below > 1 && below <= ceiling / ROOM_BELOW).then_some(below)
    })
}

fn highest_wins(score: i64) -> (i64, Option<bool>) {
    match below_ceiling(score) {
        Some(below) => (below, Some(true)),
        None => (score, None),
    }
}

fn in_words(id: &str) -> String {
    let words = id.split(['_', '-']).filter(|word| !word.is_empty());
    let words: Vec<String> = words
        .map(|word| number(word).unwrap_or(word.into()))
        .collect();
    words.join(" ")
}

fn number(word: &str) -> Option<String> {
    let radix = if word.len() == 8 { 16 } else { 10 };
    let padded = word.len() > 1 && word.starts_with('0');
    let value = u32::from_str_radix(word, radix).ok()?;
    padded.then(|| value.to_string())
}

/// Reads a kept record as a score; None for a record that is something else.
pub fn read(key: &str, value: &[u8]) -> Option<Score> {
    let number = |rest: &str| {
        let digits = rest.split('/').next()?;
        let category = u32::from_str_radix(digits, 16).ok()?;
        Some((
            key[..key.len() - rest.len() + digits.len()].to_string(),
            category.to_string(),
        ))
    };
    if let Some(rest) = key.strip_prefix(RANKING_SCORES) {
        let (board, name) = number(rest)?;
        let score = RankingScore::parse(value)?;
        let (value, lower_is_better) = if score.descending {
            highest_wins(score.score.into())
        } else {
            (score.score.into(), Some(true))
        };
        return Some(Score {
            board,
            name,
            value,
            lower_is_better: lower_is_better.or(Some(false)),
            time: Some(score.time),
        });
    }
    if let Some(rest) = key.strip_prefix(RANKING2_SCORES) {
        let (board, name) = number(rest)?;
        let score = u32::from_le_bytes(value.try_into().ok()?);
        let (value, lower_is_better) = highest_wins(score.into());
        return Some(Score {
            board,
            name,
            value,
            lower_is_better,
            time: None,
        });
    }
    let rest = key.strip_prefix(crate::npln::kept::SCORES)?;
    let season = season_of(rest);
    let score = NplnScore::decode(value).ok()?;
    let path = season
        .split_once("categories/")
        .map_or(season, |(_, path)| path);
    let (category, number) = path.split_once("/seasons/").unwrap_or((path, CURRENT));
    let mut name = in_words(category);
    if number != CURRENT {
        name = format!("{name} {number}");
    }
    let (value, lower_is_better) = highest_wins(score.score);
    Some(Score {
        board: key[..key.len() - rest.len() + season.len()].to_string(),
        name,
        value,
        lower_is_better,
        time: score
            .update_time
            .and_then(|t| u64::try_from(t.seconds).ok()),
    })
}

/// The accounts whose games are shown only their own scores.
#[derive(Default)]
pub struct OwnOnly(Mutex<BTreeSet<u64>>);

impl OwnOnly {
    pub fn set(&self, account: u64, own_only: bool) {
        let mut accounts = crate::sync::lock(&self.0);
        if own_only {
            accounts.insert(account);
        } else {
            accounts.remove(&account);
        }
    }

    pub fn contains(&self, account: Option<u64>) -> bool {
        account.is_some_and(|a| crate::sync::lock(&self.0).contains(&a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ranking_score_tells_its_order_and_time() {
        let kept = RankingScore {
            score: 6543,
            descending: false,
            groups: vec![1, 0],
            param: 9,
            time: 1_700_000_000,
        };
        let key = "nex/ranking/scores/0000000c/000000000000004d/0000000000000000";
        assert_eq!(
            read(key, &kept.bytes()),
            Some(Score {
                board: "nex/ranking/scores/0000000c".into(),
                name: "12".into(),
                value: 6543,
                lower_is_better: Some(true),
                time: Some(1_700_000_000),
            })
        );
    }

    #[test]
    fn a_ranking2_score_has_neither() {
        let score = read(
            "nex/ranking2/scores/00000005/000000000000004d",
            &900u32.to_le_bytes(),
        )
        .unwrap();
        assert_eq!(score.board, "nex/ranking2/scores/00000005");
        assert_eq!((score.name.as_str(), score.value), ("5", 900));
        assert_eq!((score.lower_is_better, score.time), (None, None));
    }

    #[test]
    fn an_npln_score_is_named_by_category_and_season() {
        let kept = NplnScore {
            score: -3,
            update_time: Some(prost_types::Timestamp {
                seconds: 50,
                nanos: 1,
            }),
            ..Default::default()
        };
        let score = read(
            "npln/leaderboard/scores/tenants/x/categories/rank/seasons/2/scores/u1",
            &kept.encode_to_vec(),
        )
        .unwrap();
        assert_eq!(
            score.board,
            "npln/leaderboard/scores/tenants/x/categories/rank/seasons/2"
        );
        assert_eq!((score.name.as_str(), score.value), ("rank 2", -3));
        assert_eq!(score.time, Some(50));
    }

    fn npln(board: &str, score: i64) -> Score {
        let kept = NplnScore {
            score,
            ..Default::default()
        };
        let key = format!("npln/leaderboard/scores/tenants/x/categories/{board}");
        read(&key, &kept.encode_to_vec()).unwrap()
    }

    #[test]
    fn a_score_under_its_holder_is_on_the_seasons_board() {
        let score = npln("Trial_0000000a/seasons/current/scoreHolders/u1", 30);
        assert!(score.board.ends_with("/Trial_0000000a/seasons/current"));
        assert_eq!(score.name, "Trial 10");
        assert_eq!((score.value, score.lower_is_better), (30, None));
    }

    #[test]
    fn ids_read_as_words() {
        for (id, name) in [
            ("time-attack_03", "time attack 3"),
            ("Day_20260102", "Day 20260102"),
            ("cafe", "cafe"),
            ("0", "0"),
        ] {
            assert_eq!(
                npln(&format!("{id}/seasons/current/scores/u"), 1).name,
                name
            );
        }
    }

    #[test]
    fn a_score_counted_down_from_a_ceiling_is_what_was_taken_off() {
        for (sent, value, lower) in [
            (1_000_000_000_000 - 7250, 7250, Some(true)),
            (i64::MAX - 7250, 7250, Some(true)),
            (999_999_999, 999_999_999, None),
            (987_654_321, 987_654_321, None),
            (1_000_000_007, 1_000_000_007, None),
            (99_999_990, 99_999_990, None),
        ] {
            let score = npln("a/seasons/1/scoreHolders/u", sent);
            assert_eq!(
                (score.value, score.lower_is_better),
                (value, lower),
                "{sent}"
            );
        }
        let key = "nex/ranking2/scores/00000005/000000000000004d";
        let score = read(key, &(u32::MAX - 600).to_le_bytes()).unwrap();
        assert_eq!((score.value, score.lower_is_better), (600, Some(true)));
    }

    #[test]
    fn other_records_and_broken_scores_are_no_score() {
        for (key, value) in [
            ("nex/ranking/common/000000000000004d/0", &b"abcd"[..]),
            ("nex/ranking2/common/000000000000004d", b"abcd"),
            ("nex/ranking2/scores/00000005/4d", b"abc"),
            ("nex/ranking2/scores/zz/4d", b"abcd"),
            ("nex/ranking/scores/00000005/4d/0", b"ab"),
            ("npln/leaderboard/holders/h", b""),
            ("acnh/islands/1", b"abcd"),
            ("", b""),
        ] {
            assert_eq!(read(key, value), None, "{key}");
        }
    }
}
