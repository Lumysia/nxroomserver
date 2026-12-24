use std::collections::BTreeMap;

use serde::Deserialize;

use super::variants::Variant;

type Settings = BTreeMap<u32, BTreeMap<u16, i32>>;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Title {
    pub name: String,
    ids: Vec<String>,
    #[serde(default)]
    pub protocols: Variant,
    #[serde(default, deserialize_with = "numbered")]
    settings: Settings,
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
            .map(|text| toml::from_str(text).expect("a bundled title file is valid"))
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
    fn a_title_picks_its_protocols() {
        assert_eq!(Title::of(0x0100152000022000).protocols, Variant::Mk8d);
        assert_eq!(Title::of(0x010047700D540000).protocols, Variant::Common);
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
