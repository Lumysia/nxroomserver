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
    /// What the game calls the board: a number, or the category and season of an NPLN name.
    pub name: String,
    pub value: i64,
    /// None when the game doesn't say which end of the board wins.
    pub lower_is_better: Option<bool>,
    /// Seconds since 1970, None when the record holds no time.
    pub time: Option<u64>,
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
        return Some(Score {
            board,
            name,
            value: score.score.into(),
            lower_is_better: Some(!score.descending),
            time: Some(score.time),
        });
    }
    if let Some(rest) = key.strip_prefix(RANKING2_SCORES) {
        let (board, name) = number(rest)?;
        return Some(Score {
            board,
            name,
            value: u32::from_le_bytes(value.try_into().ok()?).into(),
            lower_is_better: None,
            time: None,
        });
    }
    let rest = key.strip_prefix(crate::npln::kept::SCORES)?;
    let season = season_of(rest);
    let score = NplnScore::decode(value).ok()?;
    let category = season
        .split_once("categories/")
        .map_or(season, |(_, name)| name);
    Some(Score {
        board: key[..key.len() - rest.len() + season.len()].to_string(),
        name: category.replacen("/seasons/", " ", 1),
        value: score.score,
        lower_is_better: None,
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
