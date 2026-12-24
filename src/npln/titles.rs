use serde_json::Value;

use super::services::leaderboard::Order;

pub struct Title {
    pub name: String,
    pub tenant: String,
    pub title_ids: Vec<u64>,
    pub config_name: Option<String>,
    pub evidence: String,
    pub score_order: Order,
}

pub struct Titles {
    pub all: Vec<Title>,
    generic: Title,
}

impl Titles {
    pub fn bundled() -> Self {
        Self::parse(include_str!("../../npln-titles.json")).expect("npln-titles.json is valid")
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let data: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let list = data["titles"].as_array().ok_or("no titles")?;
        let mut all = Vec::new();
        for t in list {
            let text = |key: &str| t[key].as_str().unwrap_or_default().to_string();
            let strings = |key: &str| -> Vec<String> {
                t[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            };
            let title_ids = strings("title_ids")
                .iter()
                .map(|id| u64::from_str_radix(id, 16).map_err(|e| format!("{id}: {e}")))
                .collect::<Result<_, _>>()?;
            all.push(Title {
                name: text("name"),
                tenant: text("tenant"),
                title_ids,
                config_name: t["config"]["mcn"].as_str().map(str::to_string),
                evidence: text("evidence"),
                score_order: match t["scores"].as_str() {
                    None | Some("highest_first") => Order::HighestFirst,
                    Some("lowest_first") => Order::LowestFirst,
                    Some(other) => return Err(format!("no score order {other}")),
                },
            });
        }
        Ok(Self {
            all,
            generic: Title {
                name: "an NPLN game".into(),
                tenant: String::new(),
                title_ids: Vec::new(),
                config_name: None,
                evidence: String::new(),
                score_order: Order::default(),
            },
        })
    }

    pub fn for_tenant(&self, tenant: &str, room_title: u64) -> &Title {
        let tenant = tenant.trim_start_matches("tenants/");
        self.all
            .iter()
            .find(|t| !t.tenant.is_empty() && t.tenant == tenant)
            .or_else(|| self.all.iter().find(|t| t.title_ids.contains(&room_title)))
            .unwrap_or(&self.generic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scarlet_and_violet_share_one_title() {
        let titles = Titles::bundled();
        let scarlet = titles.for_tenant("tenants/t-50e39f8f-lp1", 0);
        let violet = titles.for_tenant("t-unknown", 0x0100_8F60_08C5_E000);
        assert!(std::ptr::eq(scarlet, violet));
        assert_eq!(scarlet.name, "Pokémon Scarlet and Violet");
        assert_eq!(titles.for_tenant("t-x", 1).name, "an NPLN game");
        let tenants: std::collections::HashSet<_> = titles
            .all
            .iter()
            .filter(|t| !t.tenant.is_empty())
            .map(|t| &t.tenant)
            .collect();
        assert_eq!(
            tenants.len(),
            titles.all.iter().filter(|t| !t.tenant.is_empty()).count()
        );
    }
}
