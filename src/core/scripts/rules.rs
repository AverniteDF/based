use super::{FieldSpec, FieldType, FieldValue};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Bool,
    Int,
    Text,
    OptionalBool,
    OptionalInt,
    OptionalText,
    Null,
}

impl Type {
    fn base(self) -> Self {
        match self {
            Self::OptionalBool => Self::Bool,
            Self::OptionalInt => Self::Int,
            Self::OptionalText => Self::Text,
            other => other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Op {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Read {
    Value,
    Checked,
    Empty,
    Count,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Expr {
    Bool(bool),
    Int(i64),
    Text(String),
    Null,
    Read(Read, usize),
    Not(Box<Self>),
    Binary(Op, Box<Self>, Box<Self>),
}

#[derive(PartialEq, Eq)]
enum Value<'a> {
    Bool(bool),
    Int(i64),
    Text(&'a str),
    Null,
}

impl Expr {
    pub(super) fn compile(source: &str, fields: &[FieldSpec]) -> Result<Self, String> {
        let mut parser = Parser {
            rest: source,
            fields,
            budget: 128,
        };
        let (expression, ty) = parser.expression(0, 0)?;
        if !parser.rest.trim().is_empty() {
            return Err("unexpected text after expression".into());
        }
        if ty != Type::Bool {
            return Err("condition must produce a boolean".into());
        }
        Ok(expression)
    }

    pub(super) fn dependencies(&self, output: &mut BTreeSet<usize>) {
        match self {
            Self::Read(_, index) => {
                output.insert(*index);
            }
            Self::Not(expr) => expr.dependencies(output),
            Self::Binary(_, lhs, rhs) => {
                lhs.dependencies(output);
                rhs.dependencies(output);
            }
            _ => {}
        }
    }

    pub(super) fn matches(&self, values: &[Option<&FieldValue>]) -> bool {
        self.evaluate(values) == Value::Bool(true)
    }

    fn evaluate<'a>(&'a self, values: &[Option<&'a FieldValue>]) -> Value<'a> {
        match self {
            Self::Bool(value) => Value::Bool(*value),
            Self::Int(value) => Value::Int(*value),
            Self::Text(value) => Value::Text(value),
            Self::Null => Value::Null,
            Self::Read(read, index) => {
                let value = values[*index];
                match read {
                    Read::Value => match value {
                        Some(FieldValue::Bool(value)) => Value::Bool(*value),
                        Some(FieldValue::Int(value)) => Value::Int(*value),
                        Some(FieldValue::Text(value)) => Value::Text(value),
                        _ => Value::Null,
                    },
                    Read::Checked => Value::Bool(value == Some(&FieldValue::Bool(true))),
                    Read::Empty => Value::Bool(value.is_none_or(FieldValue::is_empty)),
                    Read::Count => Value::Int(match value {
                        Some(FieldValue::List(items)) => items.len() as i64,
                        Some(FieldValue::Paths { include, exclude }) => include
                            .iter()
                            .filter(|item| {
                                !item.trim().is_empty() && !super::path_is_excluded(item, exclude)
                            })
                            .count()
                            as i64,
                        _ => 0,
                    }),
                }
            }
            Self::Not(expr) => Value::Bool(!expr.matches(values)),
            Self::Binary(op, lhs, rhs) => Value::Bool(match op {
                Op::And => lhs.matches(values) && rhs.matches(values),
                Op::Or => lhs.matches(values) || rhs.matches(values),
                Op::Eq => lhs.evaluate(values) == rhs.evaluate(values),
                Op::Ne => lhs.evaluate(values) != rhs.evaluate(values),
                comparison => {
                    let (Value::Int(lhs), Value::Int(rhs)) =
                        (lhs.evaluate(values), rhs.evaluate(values))
                    else {
                        return Value::Bool(false);
                    };
                    match comparison {
                        Op::Lt => lhs < rhs,
                        Op::Le => lhs <= rhs,
                        Op::Gt => lhs > rhs,
                        Op::Ge => lhs >= rhs,
                        _ => unreachable!(),
                    }
                }
            }),
        }
    }
}

struct Parser<'a> {
    rest: &'a str,
    fields: &'a [FieldSpec],
    budget: usize,
}

impl Parser<'_> {
    fn take(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        let Some(rest) = self.rest.strip_prefix(token) else {
            return false;
        };
        self.rest = rest;
        true
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        self.take(token)
            .then_some(())
            .ok_or_else(|| format!("expected `{token}`"))
    }

    fn spend(&mut self) -> Result<(), String> {
        self.budget = self
            .budget
            .checked_sub(1)
            .ok_or("expression exceeds 128 nodes")?;
        Ok(())
    }

    fn expression(&mut self, minimum: u8, depth: u8) -> Result<(Expr, Type), String> {
        if depth == 24 {
            return Err("expression nesting exceeds 24 levels".into());
        }
        self.spend()?;
        let (mut lhs, mut ty) = self.atom(depth)?;
        let mut comparison = false;
        while let Some((token, op, precedence)) = [
            ("||", Op::Or, 1),
            ("&&", Op::And, 2),
            ("==", Op::Eq, 3),
            ("!=", Op::Ne, 3),
            ("<=", Op::Le, 4),
            (">=", Op::Ge, 4),
            ("<", Op::Lt, 4),
            (">", Op::Gt, 4),
        ]
        .into_iter()
        .find(|(token, _, _)| self.rest.trim_start().starts_with(token))
        {
            if precedence < minimum {
                break;
            }
            if precedence >= 3 && comparison {
                return Err("chained comparisons require parentheses".into());
            }
            comparison = precedence >= 3;
            self.take(token);
            self.spend()?;
            let next = if comparison { 5 } else { precedence + 1 };
            let (rhs, right) = self.expression(next, depth + 1)?;
            let compatible = match op {
                Op::And | Op::Or => ty == Type::Bool && right == Type::Bool,
                Op::Eq | Op::Ne => {
                    ty.base() == right.base() || ty == Type::Null || right == Type::Null
                }
                _ => ty.base() == Type::Int && right.base() == Type::Int,
            };
            if !compatible {
                return Err(format!("incompatible operands for `{token}`"));
            }
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
            ty = Type::Bool;
        }
        Ok((lhs, ty))
    }

    fn atom(&mut self, depth: u8) -> Result<(Expr, Type), String> {
        if self.take("(") {
            let expression = self.expression(0, depth + 1)?;
            self.expect(")")?;
            return Ok(expression);
        }
        if self.take("!") {
            let (expr, ty) = self.expression(5, depth + 1)?;
            if ty != Type::Bool {
                return Err("`!` requires a boolean".into());
            }
            return Ok((Expr::Not(Box::new(expr)), Type::Bool));
        }
        if self.rest.starts_with('"') {
            return Ok((Expr::Text(self.string()?), Type::Text));
        }
        let length = self
            .rest
            .bytes()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
            .count();
        let (word, rest) = self.rest.split_at(length);
        self.rest = rest;
        match word {
            "true" => Ok((Expr::Bool(true), Type::Bool)),
            "false" => Ok((Expr::Bool(false), Type::Bool)),
            "null" => Ok((Expr::Null, Type::Null)),
            "value" | "checked" | "empty" | "count" => self.read(word),
            _ => word
                .parse::<i64>()
                .map(|number| (Expr::Int(number), Type::Int))
                .map_err(|_| format!("expected a literal or field helper, got `{word}`")),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect("\"")?;
        let mut result = String::new();
        let mut chars = self.rest.char_indices();
        while let Some((index, ch)) = chars.next() {
            match ch {
                '"' => {
                    self.rest = &self.rest[index + 1..];
                    return Ok(result);
                }
                '\\' => match chars.next() {
                    Some((_, escaped @ ('\\' | '"'))) => result.push(escaped),
                    _ => return Err("unsupported string escape".into()),
                },
                other => result.push(other),
            }
        }
        Err("unterminated string".into())
    }

    fn read(&mut self, helper: &str) -> Result<(Expr, Type), String> {
        self.expect("(")?;
        let id = self.string()?;
        self.expect(")")?;
        let (index, field) = self
            .fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.id == id)
            .ok_or_else(|| format!("unknown field `{id}`"))?;
        let (read, ty) = match (helper, field.field_type) {
            ("empty", _) => (Read::Empty, Type::Bool),
            ("checked", FieldType::Bool) => (Read::Checked, Type::Bool),
            ("count", FieldType::List | FieldType::Paths) => (Read::Count, Type::Int),
            ("value", FieldType::Bool) => (Read::Value, Type::OptionalBool),
            ("value", FieldType::Int) => (Read::Value, Type::OptionalInt),
            ("value", FieldType::List | FieldType::Paths) => {
                return Err(format!("use `empty` or `count` for list field `{id}`"));
            }
            ("value", _) => (Read::Value, Type::OptionalText),
            _ => return Err(format!("`{helper}` cannot read field `{id}` of this type")),
        };
        Ok((Expr::Read(read, index), ty))
    }
}
