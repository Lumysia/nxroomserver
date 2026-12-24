use std::cmp::Ordering;

use prost_reflect::Value;

use super::run::Run;
use super::values::{holds, number, order, same};
use super::{Check, Cond, Expr};

impl<'a> Run<'a> {
    pub fn is(&mut self, cond: &'a Cond) -> bool {
        match cond {
            Cond::All(all) => all.iter().all(|cond| self.is(cond)),
            Cond::Any(any) => any.iter().any(|cond| self.is(cond)),
            Cond::Not(cond) => !self.is(cond),
            Cond::Every(select, cond) => {
                let held = self.each(select, |run| Some(run.is(cond)));
                held.into_iter().all(|held| held)
            }
            Cond::Test(left, checks) => {
                let left = self.eval(left);
                checks
                    .iter()
                    .all(|(check, right)| self.passes(*check, left.as_ref(), right))
            }
        }
    }

    fn passes(&mut self, check: Check, left: Option<&Value>, right: &'a Expr) -> bool {
        let Some(right) = self.eval(right) else {
            return matches!(check, Check::Not | Check::Asked);
        };
        let Some(left) = left else {
            return match check {
                Check::Is => right == Value::Bool(false),
                Check::Not => right != Value::Bool(false),
                Check::Asked => !holds(&right),
                _ => false,
            };
        };
        match check {
            Check::Is => same(left, &right),
            Check::Not => !same(left, &right),
            Check::Above => order(left, &right) == Ordering::Greater,
            Check::Below => order(left, &right) == Ordering::Less,
            Check::From => order(left, &right) != Ordering::Less,
            Check::Upto => order(left, &right) != Ordering::Greater,
            Check::In => contains(&right, left),
            Check::Has => contains(left, &right),
            Check::Bits => number(left)
                .zip(number(&right))
                .is_some_and(|(a, b)| a & b != 0),
            Check::Asked => !holds(&right) || same(left, &right),
        }
    }
}

fn contains(list: &Value, item: &Value) -> bool {
    match (list, item) {
        (Value::List(items), item) => items.iter().any(|held| same(held, item)),
        (Value::Bytes(bytes), item) => bytes.iter().any(|b| number(item) == Some(*b as i128)),
        (Value::String(text), Value::String(part)) => text.contains(part),
        _ => false,
    }
}
