use std::collections::BTreeMap;

use serde::Deserialize;

use super::described::Described;

type Settings = BTreeMap<u32, BTreeMap<u16, i32>>;

#[derive(Deserialize, Default)]
pub struct Title {
    pub name: String,
    ids: Vec<String>,
    #[serde(default, deserialize_with = "numbered")]
    settings: Settings,
    pub relay: Option<crate::eagle::Relay>,
    #[serde(default, flatten, deserialize_with = "described")]
    pub described: Described,
}

fn described<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Described, D::Error> {
    Described::read(toml::Table::deserialize(from)?).map_err(serde::de::Error::custom)
}

fn numbered<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Settings, D::Error> {
    fn key<K: std::str::FromStr, E: serde::de::Error>(text: &str) -> Result<K, E> {
        let refused = |_| E::custom(format!("{text} is not a setting number"));
        text.parse().map_err(refused)
    }
    BTreeMap::<String, BTreeMap<String, i32>>::deserialize(from)?
        .into_iter()
        .map(|(index, values)| {
            let values = values.into_iter().map(|(k, v)| Ok((key(&k)?, v)));
            Ok((key(&index)?, values.collect::<Result<_, D::Error>>()?))
        })
        .collect()
}

impl Title {
    fn all() -> impl Iterator<Item = Self> {
        crate::titles::NEX
            .iter()
            .map(|text| match toml::from_str(text) {
                Ok(title) => title,
                Err(error) => panic!("a bundled title file is wrong: {}", error.message()),
            })
    }

    pub fn of(title_id: u64) -> Self {
        let wanted = format!("{title_id:016X}");
        Self::all()
            .find(|t| t.ids.iter().any(|id| id.eq_ignore_ascii_case(&wanted)))
            .unwrap_or_default()
    }

    pub fn integer_settings(&self, index: u32) -> Vec<(u16, i32)> {
        let table = self.settings.get(&index).into_iter().flatten();
        table.map(|(key, value)| (*key, *value)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_title_has_its_own_name_and_ids() {
        let titles: Vec<Title> = Title::all().collect();
        let ids: Vec<&String> = titles.iter().flat_map(|t| &t.ids).collect();
        for id in &ids {
            assert_eq!(id.len(), 16, "{id}");
            assert_eq!(ids.iter().filter(|other| *other == id).count(), 1, "{id}");
        }
        assert!(
            titles
                .iter()
                .all(|t| !t.name.is_empty() && !t.ids.is_empty())
        );
    }

    #[test]
    fn a_title_names_the_methods_of_its_own() {
        let kart = Title::of(0x0100152000022000).described;
        assert_eq!(
            kart.method_name(109, 62).as_deref(),
            Some("MatchmakeExtension_MK8D.delete_competition")
        );
        let other = Title::of(0x010047700D540000).described;
        assert_eq!(other.method_name(109, 62), None);
    }

    #[test]
    fn settings_come_in_the_order_of_their_numbers() {
        let settings = Title::of(0x010040600C5CE000).integer_settings(0);
        assert_eq!(settings.len(), 32);
        assert_eq!(settings[..3], [(0, 15), (1, 99), (2, 30)]);
        assert!(settings.is_sorted_by_key(|(key, _)| *key));
        assert!(Title::of(0x010040600C5CE000).integer_settings(1).is_empty());
    }
}
