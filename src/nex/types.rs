use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StationUrl {
    pub scheme: String,
    pub params: BTreeMap<String, String>,
}

impl StationUrl {
    pub const DIRECT: u32 = 2;

    pub fn parse(text: &str) -> Self {
        let Some((scheme, fields)) = text.split_once(":/") else {
            return Self::default();
        };
        let params = fields
            .split(';')
            .filter_map(|f| f.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Self {
            scheme: scheme.to_string(),
            params,
        }
    }

    pub fn new(scheme: &str, params: &[(&str, String)]) -> Self {
        Self {
            scheme: scheme.to_string(),
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.params.get(key).map(String::as_str)
    }

    pub fn number(&self, key: &str) -> u64 {
        self.get(key).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    pub fn set(&mut self, key: &str, value: impl ToString) {
        self.params.insert(key.to_string(), value.to_string());
    }

    pub fn remove(&mut self, key: &str) {
        self.params.remove(key);
    }
}

impl std::fmt::Display for StationUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.scheme.is_empty() {
            return Ok(());
        }
        write!(f, "{}:/", self.scheme)?;
        let order = ["address", "port", "stream", "sid", "CID", "PID", "type"];
        let mut keys: Vec<&String> = self.params.keys().collect();
        keys.sort_by_key(|k| {
            (
                order.iter().position(|o| o == k).unwrap_or(order.len()),
                k.to_string(),
            )
        });
        for (i, k) in keys.into_iter().enumerate() {
            if i > 0 {
                f.write_str(";")?;
            }
            write!(f, "{}={}", k, self.params[k])?;
        }
        Ok(())
    }
}

pub fn datetime_from_unix(secs: u64) -> u64 {
    let days = secs / 86400;
    let rem = secs % 86400;
    let (y, m, d) = civil_from_days(days as i64);
    (rem % 60)
        | ((rem / 60 % 60) << 6)
        | ((rem / 3600) << 12)
        | ((d as u64) << 17)
        | ((m as u64) << 22)
        | ((y as u64) << 26)
}

pub fn datetime_to_unix(value: u64) -> u64 {
    let (sec, min, hour) = (value & 63, (value >> 6) & 63, (value >> 12) & 31);
    let (day, month, year) = ((value >> 17) & 31, (value >> 22) & 15, value >> 26);
    let days = days_from_civil(year as i64, month as u32, day as u32);
    (days.max(0) as u64) * 86400 + hour * 3600 + min * 60 + sec
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn datetime_now() -> u64 {
    datetime_from_unix(now_unix())
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_url_round_trip() {
        let url = StationUrl::parse("prudps:/address=10.13.0.2;port=5000;PID=7;type=3");
        assert_eq!(url.get("address"), Some("10.13.0.2"));
        assert_eq!(url.number("PID"), 7);
        assert_eq!(
            url.to_string(),
            "prudps:/address=10.13.0.2;port=5000;PID=7;type=3"
        );
    }

    #[test]
    fn datetime_round_trip() {
        let t = 1_765_000_000;
        assert_eq!(datetime_to_unix(datetime_from_unix(t)), t);
    }
}
