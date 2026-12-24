use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use log::info;

pub trait Summary {
    fn summary(&self) -> String {
        String::new()
    }
}

impl Summary for () {}
impl<T> Summary for tonic::Streaming<T> {
    fn summary(&self) -> String {
        "stream".into()
    }
}
impl<T> Summary for super::services::Stream<T> {
    fn summary(&self) -> String {
        "stream opened".into()
    }
}

pub fn short(value: &str) -> String {
    value.chars().take(96).collect()
}

include!(concat!(env!("OUT_DIR"), "/summary.rs"));

#[derive(Default)]
pub struct Call {
    user: String,
    request: String,
    response: String,
    detail: String,
}

tokio::task_local! { pub static CALL: RefCell<Call>; }

pub fn request(user: &str, message: &impl Summary) {
    let _ = CALL.try_with(|cell| {
        let mut call = cell.borrow_mut();
        call.user = short(user);
        call.request = message.summary();
    });
}

pub fn response(message: &impl Summary) {
    let _ = CALL.try_with(|cell| cell.borrow_mut().response = message.summary());
}

pub fn detail(summary: impl FnOnce() -> String) {
    let _ = CALL.try_with(|cell| cell.borrow_mut().detail = summary());
}

type Key = (String, String, bool);
const WINDOW: Duration = Duration::from_secs(2);
const BURST: usize = 4;

#[derive(Default)]
pub struct Log {
    windows: Mutex<HashMap<Key, (Instant, usize)>>,
    calls: crate::calls::Seen,
}

impl Log {
    pub fn note(&self, call: &str, outcome: &str) {
        self.calls.note(call, outcome);
    }

    pub fn finish(&self, path: String, headers: &http::HeaderMap, started: Instant) {
        let call = CALL.with(|c| c.take());
        let code = headers
            .get("grpc-status")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("0");
        let outcome = if code == "0" { "ok" } else { code };
        self.calls.note(&short(&path), outcome);
        let user = if call.user.is_empty() {
            "-"
        } else {
            &call.user
        };
        let key = (short(&path), user.to_owned(), code != "0");
        let Some(skipped) = self.admit(key, Instant::now()) else {
            return;
        };
        let status = if code == "0" {
            "ok".into()
        } else {
            let reason = headers
                .get("grpc-message")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            format!("status {code} {}", short(reason))
        };
        let suppressed = if skipped == 0 {
            String::new()
        } else {
            format!(" suppressed={skipped}")
        };
        info!(
            "NPLN {path} user={user:?} {} -> {status} {} {} {}ms{suppressed}",
            call.request,
            call.response,
            call.detail,
            started.elapsed().as_millis()
        );
    }

    fn admit(&self, key: Key, now: Instant) -> Option<usize> {
        let mut windows = crate::sync::lock(&self.windows);
        if windows.len() >= 512 && !windows.contains_key(&key) {
            windows.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
            if windows.len() >= 512 {
                return None;
            }
        }
        let (start, count) = windows.entry(key).or_insert((now, 0));
        let mut skipped = 0;
        if now.duration_since(*start) >= WINDOW {
            skipped = count.saturating_sub(BURST);
            *start = now;
            *count = 0;
        }
        *count += 1;
        (*count <= BURST).then_some(skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::npln::proto::nn::npln::gamesync::v1 as pb;

    #[test]
    fn polling_does_not_hide_another_caller_or_failure() {
        let log = Log::default();
        let now = Instant::now();
        let key = ("list".into(), "a".into(), false);
        for _ in 0..BURST {
            assert_eq!(log.admit(key.clone(), now), Some(0));
        }
        assert_eq!(log.admit(key.clone(), now), None);
        assert_eq!(log.admit(("list".into(), "b".into(), false), now), Some(0));
        assert_eq!(log.admit(("list".into(), "a".into(), true), now), Some(0));
        assert_eq!(log.admit(key, now + WINDOW), Some(1));
    }

    #[test]
    fn request_summary_skips_tokens_and_escapes_newlines() {
        let request = pb::ListDocumentsRequest {
            parent: "docs/\ntest".into(),
            page_token: "private".into(),
            ..Default::default()
        };
        let text = request.summary();
        assert!(text.contains("docs/\\ntest"));
        assert!(!text.contains("token"));
        assert!(!text.contains("private"));
    }

    #[test]
    fn scalar_fields_are_bounded_and_repeated_values_are_counted() {
        use crate::npln::proto::nn::npln::matchmaking::v1::QueryGameSessionsRequest;
        let request = QueryGameSessionsRequest {
            tenant: "あ".repeat(120),
            view: 3,
            users: vec!["private".into()],
            ..Default::default()
        };
        let text = request.summary();
        assert!(text.contains("view=3"));
        assert!(text.contains("users=1"));
        assert!(!text.contains("private"));
        assert_eq!(text.matches('あ').count(), 96);
    }
}
