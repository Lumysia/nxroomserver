use serde_json::Value;

pub struct Title {
    pub name: String,
    pub tenant: String,
    pub title_ids: Vec<u64>,
    pub services: Vec<String>,
    pub config_name: Option<String>,
    pub evidence: String,
}

impl Title {
    pub fn has(&self, service: &str) -> bool {
        self.services.iter().any(|s| s == service)
    }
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
                services: strings("services"),
                config_name: t["config"]["mcn"].as_str().map(str::to_string),
                evidence: text("evidence"),
            });
        }
        Ok(Self {
            all,
            generic: Title {
                name: "an NPLN game".into(),
                tenant: String::new(),
                title_ids: Vec::new(),
                services: Vec::new(),
                config_name: None,
                evidence: String::new(),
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
        assert!(scarlet.has("timber"));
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
