mod conditions;
mod read;
mod run;
mod select;
mod shelf;
mod steps;
mod values;
mod words;

use std::collections::{BTreeMap, HashMap};

use prost_reflect::{DynamicMessage, FieldDescriptor, MessageDescriptor, MethodDescriptor, Value};

pub use shelf::{Row, Shelf, parse, spell};

pub trait Dictionary {
    fn message(&self, name: &str) -> Option<MessageDescriptor>;
    fn method(&self, name: &str) -> Option<MethodDescriptor>;
    fn refusal(&self, name: &str) -> Option<u32>;
}

pub trait World {
    fn caller(&self) -> u64;
    fn players(&self) -> Vec<u64>;
    fn online(&self, player: u64) -> bool;
    fn time(&self, seconds_from_now: i64) -> u64;
    fn ask(
        &mut self,
        method: &MethodDescriptor,
        with: DynamicMessage,
    ) -> Result<DynamicMessage, u32>;
}

#[derive(Default)]
pub struct Plans {
    pub kinds: BTreeMap<String, Kind>,
    views: HashMap<String, Expr>,
    calls: HashMap<String, Plan>,
}

pub struct Kind {
    pub message: MessageDescriptor,
    pub kept: bool,
    under: Option<String>,
    parts: usize,
    id: Option<FieldDescriptor>,
    owner: Option<FieldDescriptor>,
    code: Option<Code>,
    made: Option<FieldDescriptor>,
    changed: Option<FieldDescriptor>,
    start: Vec<Edit>,
}

struct Code {
    field: FieldDescriptor,
    letters: Vec<char>,
    length: usize,
}

struct Plan {
    steps: Vec<Step>,
    reply: Fields,
}

type Fields = Vec<(FieldDescriptor, Expr)>;

enum Expr {
    Fixed(Value),
    Path(Vec<String>),
    List(Vec<Expr>),
    Message(MessageDescriptor, Option<Box<Expr>>, Fields),
    View(String),
    Look {
        kind: String,
        at: Vec<Expr>,
        show: Option<Box<Expr>>,
        other: Option<Box<Expr>>,
    },
    Each(Box<Select>, Option<Box<Expr>>),
    Count(Box<Select>),
    Sum(Box<Select>, Box<Expr>),
    If {
        when: Box<Cond>,
        then: Box<Expr>,
        other: Option<Box<Expr>>,
    },
    First(Vec<Expr>),
    Pick {
        from: Box<Expr>,
        among: Vec<(String, Expr)>,
        other: Option<Box<Expr>>,
    },
    Nth(Box<Expr>, Box<Expr>),
    Sums(Sums, Vec<Expr>),
    Join(Vec<Expr>),
    Online(Box<Expr>),
    Time(i64),
    Ask {
        method: MethodDescriptor,
        with: Fields,
        show: Option<Box<Expr>>,
        other: Option<Box<Expr>>,
    },
}

#[derive(Clone, Copy)]
enum Sums {
    Plus,
    Minus,
    Times,
    Over,
    Least,
    Most,
}

enum Source {
    Kind(String),
    Items(Expr),
}

struct Select {
    source: Source,
    name: String,
    ids: Option<Expr>,
    under: Vec<Expr>,
    under_kind: Option<String>,
    filter: Option<Cond>,
    sort: Vec<(Expr, bool)>,
    reverse: Option<Cond>,
    range: Option<Expr>,
    limit: Option<Expr>,
}

enum Cond {
    All(Vec<Cond>),
    Any(Vec<Cond>),
    Not(Box<Cond>),
    Every(Box<Select>, Box<Cond>),
    Test(Expr, Vec<(Check, Expr)>),
}

#[derive(Clone, Copy)]
enum Check {
    Is,
    Not,
    Above,
    Below,
    From,
    Upto,
    In,
    Has,
    Bits,
    Asked,
}

struct Step {
    when: Option<Cond>,
    refusal: Option<u32>,
    verb: Verb,
}

enum Target {
    Bound,
    At(Vec<Expr>),
    Selected(Box<Select>),
}

struct Put {
    kind: String,
    target: Target,
    own: Option<u32>,
    from: Option<Expr>,
    edits: Vec<Edit>,
}

enum Verb {
    Find(Put),
    Make(Put),
    Change(Put, bool),
    Drop(Put),
    Do(Vec<Step>),
    For(Box<Select>, Vec<Step>),
    To(MethodDescriptor, Fields),
    Let(Vec<(String, Expr)>),
    Refuse,
}

struct Edit {
    how: How,
    field: FieldDescriptor,
    at: Option<Expr>,
    value: Expr,
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Set,
    Init,
    Add,
    Least,
    Most,
    Push,
    Pull,
}

impl Plans {
    pub fn describes(&self, method: &MethodDescriptor) -> bool {
        self.calls.contains_key(method.full_name())
    }

    pub fn run(
        &self,
        shelf: &mut Shelf,
        world: &mut dyn World,
        method: &MethodDescriptor,
        request: DynamicMessage,
    ) -> Option<Result<DynamicMessage, u32>> {
        let plan = self.calls.get(method.full_name())?;
        let mut run = run::Run::new(self, shelf, world, request);
        Some(run.steps(&plan.steps).map(|()| {
            let mut reply = DynamicMessage::new(method.output());
            run.fill(&mut reply, &plan.reply);
            reply
        }))
    }
}

#[cfg(test)]
mod tests;
