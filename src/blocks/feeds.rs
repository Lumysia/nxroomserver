use std::collections::{BTreeMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use prost_reflect::{DynamicMessage, Value};
use serde::Deserialize;
use toml::Table;
use tonic::Status;

use super::calls::{Look, Outcome, Run, asked, bad};
use super::fields;
use super::words::{Scope, Word};

const KEPT: usize = 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedKind {
    pub message: String,
    pub post: Table,
    pub token: String,
}

type Place = (u64, u64);

struct Post {
    place: Place,
    to: Vec<String>,
    message: DynamicMessage,
}

#[derive(Default)]
pub struct Feed {
    last: Place,
    posts: VecDeque<Post>,
}

impl Feed {
    fn next(&mut self) -> Place {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let now = since.as_millis() as u64;
        self.last = match self.last {
            (at, count) if at >= now => (at, count + 1),
            _ => (now, 0),
        };
        self.last
    }
}

fn spell(place: Place) -> String {
    format!("{}-{}", place.0, place.1)
}

fn read(text: &str) -> Option<Place> {
    let (at, count) = text.split_once('-')?;
    Some((at.parse().ok()?, count.parse().ok()?))
}

impl FeedKind {
    pub fn check(&self) -> Result<(), String> {
        let shape = self.token.split_once("{time}");
        match shape.is_some_and(|(_, rest)| rest.contains("{count}")) {
            true => Ok(()),
            false => Err("token needs {time} and then {count}".into()),
        }
    }

    fn token(&self, place: Place) -> String {
        self.token
            .replace("{time}", &place.0.to_string())
            .replace("{count}", &place.1.to_string())
    }

    fn place(&self, token: &str) -> Option<Place> {
        let (before, rest) = self.token.split_once("{time}")?;
        let (between, after) = rest.split_once("{count}")?;
        let inner = token.strip_prefix(before)?.strip_suffix(after)?;
        let (at, count) = inner.split_once(between)?;
        Some((at.parse().ok()?, count.parse().ok()?))
    }
}

impl<'a> Run<'a> {
    fn feed(&self) -> (&'a str, &'a FeedKind) {
        let name = self.call.feed.as_deref().unwrap_or_default();
        (name, &self.title.description.feeds[name])
    }

    pub(super) fn send(&mut self) -> Result<Outcome, Status> {
        self.signed()?;
        let (name, kind) = self.feed();
        let scope = self.scope();
        let mut to = Vec::new();
        for path in &self.call.to {
            match scope.word(&format!("request.{path}")) {
                Some(Ok(Some(Word::Value(Value::List(all))))) => {
                    to.extend(all.iter().filter_map(|v| v.as_str().map(str::to_string)));
                }
                _ => to.push(scope.string(path)),
            }
        }
        to.retain(|name| !name.is_empty());
        let feed = self.store.feeds.entry(name.to_string()).or_default();
        let place = feed.next();
        let scope = scope.with("token", Some(Word::text(kind.token(place))));
        let mut message = DynamicMessage::new(self.title.named(&kind.message));
        fields::assign(&scope, &mut message, &kind.post).map_err(bad)?;
        feed.posts.push_back(Post { place, to, message });
        if feed.posts.len() > KEPT {
            feed.posts.pop_front();
        }
        Ok(Outcome::default())
    }

    fn told(&self, table: &Table, place: Place, post: Option<Word>) -> Result<Look, Status> {
        let words = [("post", post), ("token", self.token(place))];
        let outcome = Outcome {
            words: words.into(),
            ..Outcome::default()
        };
        Ok(Look::Changed(
            spell(place),
            self.reply(Some(table), &outcome)?,
        ))
    }

    fn token(&self, place: Place) -> Option<Word> {
        Some(Word::text(self.feed().1.token(place)))
    }

    pub(super) fn receive(&mut self, seen: Option<&str>) -> Result<Look, Status> {
        let me = self.signed()?;
        let (name, kind) = self.feed();
        let call = self.call;
        let feed = self.store.feeds.entry(name.to_string()).or_default();
        let Some(seen) = seen.and_then(read) else {
            let from = kind.place(&asked(self.request, call.after.as_deref()));
            let place = from.unwrap_or_else(|| feed.next());
            return self.told(call.start.as_ref().unwrap_or(&Table::new()), place, None);
        };
        let scope = self.scope();
        let mut hears = vec![self.who.user_name(&me)];
        hears.extend(call.hear.iter().map(|path| scope.string(path)));
        let feed = &self.store.feeds[name];
        let mut news = feed.posts.iter().filter(|post| post.place > seen);
        let next = news.find(|post| post.to.iter().any(|to| hears.contains(to)));
        match (next, &call.change) {
            (Some(post), Some(change)) => {
                self.told(change, post.place, Some(Word::message(&post.message)))
            }
            _ => Ok(Look::Same(spell(seen))),
        }
    }
}

pub fn seen<'a>(scope: Scope<'a>, kind: Option<&FeedKind>, seen: Option<&str>) -> Scope<'a> {
    let token = kind.zip(seen.and_then(read));
    let token = token.map(|(kind, place)| Word::text(kind.token(place)));
    scope.with("token", token)
}

pub type Feeds = BTreeMap<String, Feed>;
