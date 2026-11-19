//! Expressions over instance data (DATA-006) and the data functions of transitions (DATA-003).
//!
//! An expression is a literal, a variable, a comparison, `and`, `or` or `not`; there is no arithmetic, no call and no
//! loop. Evaluation is pure and total over set variables: it fails only when it reads an unset variable, or on an
//! expression that is not well typed, which `type_of` rejects beforehand (the compiler checks types at compile time,
//! LANG-002). `and` and `or` evaluate both sides, so the outcome does not depend on the order of the operands.
//!
//! A data function is a list of assignments: set a variable to the value of an expression, copy another variable (a
//! copy of an unset variable unsets the target), or unset a variable. All expressions are evaluated on the data
//! before the firing, and the assignments apply in order, so a later assignment to the same variable wins.
//!
//! Guards and data functions are data, so a description of a net can be stored and produced by the compiler.

use crate::data::{Data, DataSchema, Type, Value, Writes};
use std::fmt;

/// An expression (DATA-006). The literals of the notation are `Value::Bool`, `Value::Int` and `Value::Text`; the values
/// of an `enum` are text. A `Value::Bytes` literal is not part of the language, and `type_of` rejects it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Lit(Value),
    Var(String),
    Not(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
}

/// The binary operators: comparisons and the two connectives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `=`, for every type except `bytes`.
    Eq,
    /// `!=`, for every type except `bytes`.
    Ne,
    /// `<`, for `int`.
    Lt,
    /// `<=`, for `int`.
    Le,
    /// `>`, for `int`.
    Gt,
    /// `>=`, for `int`.
    Ge,
    /// `and`, for `bool`; both sides are evaluated.
    And,
    /// `or`, for `bool`; both sides are evaluated.
    Or,
}

impl Op {
    pub fn symbol(self) -> &'static str {
        match self {
            Op::Eq => "=",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::And => "and",
            Op::Or => "or",
        }
    }
}

/// Why an expression or a data function cannot be evaluated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// The expression reads a variable that is unset (DATA-003, DATA-005).
    Unset(String),
    /// The expression is not well typed on the values it reads; `type_of` rejects such an expression.
    IllTyped,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::Unset(n) => write!(f, "variable {n:?} is unset"),
            EvalError::IllTyped => write!(f, "the expression is not well typed"),
        }
    }
}

impl std::error::Error for EvalError {}

impl fmt::Display for Expr {
    /// The expression in the syntax of the notation, fully parenthesized.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Lit(Value::Bool(b)) => write!(f, "{b}"),
            Expr::Lit(Value::Int(i)) => write!(f, "{i}"),
            Expr::Lit(Value::Text(t)) => write!(f, "{t:?}"),
            Expr::Lit(Value::Bytes(b)) => write!(f, "bytes{b:?}"),
            Expr::Var(n) => write!(f, "{n}"),
            Expr::Not(e) => write!(f, "not {e}"),
            Expr::Binary(op, l, r) => write!(f, "({l} {} {r})", op.symbol()),
        }
    }
}

impl Expr {
    /// The value of the expression on `data`, the values of the set variables. Fails with `Unset` for the first unset
    /// variable it reads, from left to right, and with `IllTyped` if an operator does not fit its operands.
    pub fn eval(&self, data: &Data) -> Result<Value, EvalError> {
        match self {
            Expr::Lit(v) => Ok(v.clone()),
            Expr::Var(n) => data
                .get(n)
                .cloned()
                .ok_or_else(|| EvalError::Unset(n.clone())),
            Expr::Not(e) => match e.eval(data)? {
                Value::Bool(b) => Ok(Value::Bool(!b)),
                _ => Err(EvalError::IllTyped),
            },
            Expr::Binary(op, l, r) => {
                // Both sides first: `and` and `or` do not short-circuit.
                let (l, r) = (l.eval(data)?, r.eval(data)?);
                let b = match (op, &l, &r) {
                    (Op::And, Value::Bool(a), Value::Bool(b)) => *a && *b,
                    (Op::Or, Value::Bool(a), Value::Bool(b)) => *a || *b,
                    (Op::Eq | Op::Ne, Value::Bytes(_), _) => return Err(EvalError::IllTyped),
                    (Op::Eq, l, r) if l.ty() == r.ty() => l == r,
                    (Op::Ne, l, r) if l.ty() == r.ty() => l != r,
                    (Op::Lt, Value::Int(a), Value::Int(b)) => a < b,
                    (Op::Le, Value::Int(a), Value::Int(b)) => a <= b,
                    (Op::Gt, Value::Int(a), Value::Int(b)) => a > b,
                    (Op::Ge, Value::Int(a), Value::Int(b)) => a >= b,
                    _ => return Err(EvalError::IllTyped),
                };
                Ok(Value::Bool(b))
            }
        }
    }

    /// The value of a guard on `data`: the expression must be a `bool`.
    pub fn holds(&self, data: &Data) -> Result<bool, EvalError> {
        match self.eval(data)? {
            Value::Bool(b) => Ok(b),
            _ => Err(EvalError::IllTyped),
        }
    }

    /// The type of the expression under `schema`, or why it is not well typed (DATA-006): every variable is declared,
    /// `not`, `and` and `or` take `bool`, `=` and `!=` two operands of the same type other than `bytes`, `<` to `>=`
    /// two `int`, and there is no `bytes` literal.
    pub fn type_of(&self, schema: &DataSchema) -> Result<Type, String> {
        match self {
            Expr::Lit(Value::Bytes(_)) => Err("a bytes literal is not an expression".to_string()),
            Expr::Lit(v) => Ok(v.ty()),
            Expr::Var(n) => schema
                .type_of(n)
                .ok_or_else(|| format!("variable {n:?} is not declared")),
            Expr::Not(e) => match e.type_of(schema)? {
                Type::Bool => Ok(Type::Bool),
                t => Err(format!("`not` of {t:?} in {self}")),
            },
            Expr::Binary(op, l, r) => {
                let (lt, rt) = (l.type_of(schema)?, r.type_of(schema)?);
                let fits = match op {
                    Op::And | Op::Or => lt == Type::Bool && rt == Type::Bool,
                    Op::Eq | Op::Ne => lt == rt && lt != Type::Bytes,
                    Op::Lt | Op::Le | Op::Gt | Op::Ge => lt == Type::Int && rt == Type::Int,
                };
                if fits {
                    Ok(Type::Bool)
                } else {
                    Err(format!("`{}` of {lt:?} and {rt:?} in {self}", op.symbol()))
                }
            }
        }
    }

    /// The variables the expression reads, in order of their first occurrence.
    pub fn variables(&self) -> Vec<&str> {
        fn walk<'a>(e: &'a Expr, out: &mut Vec<&'a str>) {
            match e {
                Expr::Lit(_) => {}
                Expr::Var(n) => {
                    if !out.contains(&n.as_str()) {
                        out.push(n);
                    }
                }
                Expr::Not(e) => walk(e, out),
                Expr::Binary(_, l, r) => {
                    walk(l, out);
                    walk(r, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, &mut out);
        out
    }
}

/// The variable `name`.
pub fn var(name: &str) -> Expr {
    Expr::Var(name.to_string())
}

/// The literal `b`.
pub fn boolean(b: bool) -> Expr {
    Expr::Lit(Value::Bool(b))
}

/// The literal `i`.
pub fn int(i: i64) -> Expr {
    Expr::Lit(Value::Int(i))
}

/// The literal `t`, also a value of an `enum`.
pub fn text(t: &str) -> Expr {
    Expr::Lit(Value::Text(t.to_string()))
}

pub fn not(e: Expr) -> Expr {
    Expr::Not(Box::new(e))
}

fn binary(op: Op, l: Expr, r: Expr) -> Expr {
    Expr::Binary(op, Box::new(l), Box::new(r))
}

pub fn eq(l: Expr, r: Expr) -> Expr {
    binary(Op::Eq, l, r)
}

pub fn ne(l: Expr, r: Expr) -> Expr {
    binary(Op::Ne, l, r)
}

pub fn lt(l: Expr, r: Expr) -> Expr {
    binary(Op::Lt, l, r)
}

pub fn le(l: Expr, r: Expr) -> Expr {
    binary(Op::Le, l, r)
}

pub fn gt(l: Expr, r: Expr) -> Expr {
    binary(Op::Gt, l, r)
}

pub fn ge(l: Expr, r: Expr) -> Expr {
    binary(Op::Ge, l, r)
}

pub fn and(l: Expr, r: Expr) -> Expr {
    binary(Op::And, l, r)
}

pub fn or(l: Expr, r: Expr) -> Expr {
    binary(Op::Or, l, r)
}

/// An assignment of a data function (DATA-003).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Assignment {
    /// Sets `target` to the value of `value`.
    Set { target: String, value: Expr },
    /// Copies `source` to `target`; a copy of an unset variable unsets `target`.
    Copy { target: String, source: String },
    /// Unsets `target`.
    Unset { target: String },
}

impl Assignment {
    pub fn set(target: &str, value: Expr) -> Assignment {
        Assignment::Set {
            target: target.to_string(),
            value,
        }
    }

    pub fn copy(target: &str, source: &str) -> Assignment {
        Assignment::Copy {
            target: target.to_string(),
            source: source.to_string(),
        }
    }

    pub fn unset(target: &str) -> Assignment {
        Assignment::Unset {
            target: target.to_string(),
        }
    }

    /// The variable the assignment writes.
    pub fn target(&self) -> &str {
        match self {
            Assignment::Set { target, .. }
            | Assignment::Copy { target, .. }
            | Assignment::Unset { target } => target,
        }
    }

    /// Checks the assignment against `schema`: the target is declared, a copied variable is declared with the same
    /// type, and an expression is well typed with the type of the target.
    pub fn check(&self, schema: &DataSchema) -> Result<(), String> {
        let target = schema
            .type_of(self.target())
            .ok_or_else(|| format!("variable {:?} is not declared", self.target()))?;
        let ty = match self {
            Assignment::Set { value, .. } => value.type_of(schema)?,
            Assignment::Copy { source, .. } => schema
                .type_of(source)
                .ok_or_else(|| format!("variable {source:?} is not declared"))?,
            Assignment::Unset { .. } => target,
        };
        if ty == target {
            Ok(())
        } else {
            Err(format!(
                "{:?} of type {target:?} is assigned a {ty:?}",
                self.target()
            ))
        }
    }
}

/// The writes of the data function `assignments` on `data` (DATA-003): every expression is evaluated on `data`, and
/// the assignments apply in order, so a later write of a variable replaces an earlier one. The writes are not checked
/// against a schema here; the store checks them (DATA-002).
pub fn writes(assignments: &[Assignment], data: &Data) -> Result<Writes, EvalError> {
    let mut out = Writes::new();
    for a in assignments {
        let value = match a {
            Assignment::Set { value, .. } => Some(value.eval(data)?),
            Assignment::Copy { source, .. } => data.get(source).cloned(),
            Assignment::Unset { .. } => None,
        };
        out.insert(a.target().to_string(), value);
    }
    Ok(out)
}

/// The stored form of an expression, as the store keeps guards and assigned values: prefix notation in parentheses.
/// A literal is `true`, `false`, a decimal integer (`-` for a negative one), a text in double quotes with `\` before
/// every `"` and `\` inside, or bytes as `#` and two lower-case hexadecimal digits per byte. A variable is
/// `(var "name")`, a negation `(not e)`, a binary operation `(op l r)` with the symbol of the operator. Tokens are
/// separated by one space. Every expression has exactly one stored form, and [`decode`] reads it back.
pub fn encode(e: &Expr) -> String {
    let mut out = String::new();
    encode_into(e, &mut out);
    out
}

fn encode_into(e: &Expr, out: &mut String) {
    match e {
        Expr::Lit(Value::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
        Expr::Lit(Value::Int(i)) => out.push_str(&i.to_string()),
        Expr::Lit(Value::Text(t)) => quote(t, out),
        Expr::Lit(Value::Bytes(b)) => {
            out.push('#');
            for byte in b {
                out.push_str(&format!("{byte:02x}"));
            }
        }
        Expr::Var(name) => {
            out.push_str("(var ");
            quote(name, out);
            out.push(')');
        }
        Expr::Not(e) => {
            out.push_str("(not ");
            encode_into(e, out);
            out.push(')');
        }
        Expr::Binary(op, l, r) => {
            out.push('(');
            out.push_str(op.symbol());
            out.push(' ');
            encode_into(l, out);
            out.push(' ');
            encode_into(r, out);
            out.push(')');
        }
    }
}

fn quote(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
}

/// The expression of a stored form (see [`encode`]). Only the one stored form of an expression is accepted.
pub fn decode(text: &str) -> Result<Expr, String> {
    let mut reader = Decoder { text, at: 0 };
    let e = reader.expr()?;
    if reader.at != text.len() || encode(&e) != text {
        return Err(format!("{text:?} is not the stored form of an expression"));
    }
    Ok(e)
}

struct Decoder<'a> {
    text: &'a str,
    at: usize,
}

impl Decoder<'_> {
    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn fail<T>(&self) -> Result<T, String> {
        Err(format!(
            "{:?} is not the stored form of an expression (at byte {})",
            self.text, self.at
        ))
    }

    fn eat(&mut self, s: &str) -> Result<(), String> {
        if self.rest().starts_with(s) {
            self.at += s.len();
            Ok(())
        } else {
            self.fail()
        }
    }

    /// The token up to the next space or closing parenthesis.
    fn token(&mut self) -> &str {
        let len = self.rest().find([' ', ')']).unwrap_or(self.rest().len());
        let token = &self.text[self.at..self.at + len];
        self.at += len;
        token
    }

    fn expr(&mut self) -> Result<Expr, String> {
        if self.rest().starts_with('"') {
            return Ok(Expr::Lit(Value::Text(self.quoted()?)));
        }
        if self.rest().starts_with('(') {
            self.at += 1;
            let head = self.token().to_string();
            self.eat(" ")?;
            let e = match head.as_str() {
                "var" => Expr::Var(self.quoted()?),
                "not" => Expr::Not(Box::new(self.expr()?)),
                symbol => {
                    let Some(op) = OPS.iter().copied().find(|op| op.symbol() == symbol) else {
                        return self.fail();
                    };
                    let l = self.expr()?;
                    self.eat(" ")?;
                    Expr::Binary(op, Box::new(l), Box::new(self.expr()?))
                }
            };
            self.eat(")")?;
            return Ok(e);
        }
        let token = self.token();
        let value = match token {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            t if t.starts_with('#') => {
                let hex = &t[1..];
                // Only ASCII hex digits, so that the slices below fall on character boundaries.
                if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return self.fail();
                }
                let bytes: Option<Vec<u8>> = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
                    .collect();
                match bytes {
                    Some(b) => Value::Bytes(b),
                    None => return self.fail(),
                }
            }
            t => match t.parse::<i64>() {
                Ok(i) => Value::Int(i),
                Err(_) => return self.fail(),
            },
        };
        Ok(Expr::Lit(value))
    }

    fn quoted(&mut self) -> Result<String, String> {
        self.eat("\"")?;
        let mut out = String::new();
        let mut chars = self.rest().char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.at += i + 1;
                    return Ok(out);
                }
                '\\' => match chars.next() {
                    Some((_, c @ ('"' | '\\'))) => out.push(c),
                    _ => return self.fail(),
                },
                c => out.push(c),
            }
        }
        self.fail()
    }
}

const OPS: [Op; 8] = [
    Op::Eq,
    Op::Ne,
    Op::Lt,
    Op::Le,
    Op::Gt,
    Op::Ge,
    Op::And,
    Op::Or,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{Type, Variable};

    fn data(values: &[(&str, Value)]) -> Data {
        values
            .iter()
            .map(|(n, v)| (n.to_string(), v.clone()))
            .collect()
    }

    fn sample() -> Data {
        data(&[
            ("b", Value::Bool(true)),
            ("f", Value::Bool(false)),
            ("i", Value::Int(3)),
            ("t", Value::Text("open".to_string())),
            ("y", Value::Bytes(vec![1, 2])),
        ])
    }

    fn schema() -> DataSchema {
        DataSchema::new([
            ("b".to_string(), Variable::new(Type::Bool)),
            ("f".to_string(), Variable::new(Type::Bool)),
            ("i".to_string(), Variable::range(0, 10)),
            ("t".to_string(), Variable::values(["open", "done"])),
            ("y".to_string(), Variable::new(Type::Bytes)),
            ("u".to_string(), Variable::new(Type::Int)),
            ("w".to_string(), Variable::new(Type::Text)),
        ])
    }

    // DATA-006: every operator, as a table of operands and results.
    #[test]
    fn every_operator_evaluates_as_its_table_says() {
        let d = sample();
        let cases: Vec<(Expr, bool)> = vec![
            (boolean(true), true),
            (var("b"), true),
            (not(var("b")), false),
            (not(var("f")), true),
            (and(var("b"), var("b")), true),
            (and(var("b"), var("f")), false),
            (and(var("f"), var("b")), false),
            (and(var("f"), var("f")), false),
            (or(var("b"), var("b")), true),
            (or(var("b"), var("f")), true),
            (or(var("f"), var("b")), true),
            (or(var("f"), var("f")), false),
            (eq(var("i"), int(3)), true),
            (eq(var("i"), int(4)), false),
            (ne(var("i"), int(3)), false),
            (ne(var("i"), int(4)), true),
            (eq(var("t"), text("open")), true),
            (eq(var("t"), text("done")), false),
            (ne(var("t"), text("done")), true),
            (eq(var("b"), boolean(true)), true),
            (ne(var("b"), var("f")), true),
            (lt(var("i"), int(3)), false),
            (lt(var("i"), int(4)), true),
            (le(var("i"), int(3)), true),
            (le(var("i"), int(2)), false),
            (gt(var("i"), int(2)), true),
            (gt(var("i"), int(3)), false),
            (ge(var("i"), int(3)), true),
            (ge(var("i"), int(4)), false),
            (lt(int(i64::MIN), int(i64::MAX)), true),
            (
                or(
                    and(eq(var("t"), text("open")), lt(var("i"), int(5))),
                    var("f"),
                ),
                true,
            ),
        ];
        for (e, expected) in cases {
            assert_eq!(e.holds(&d), Ok(expected), "{e}");
            assert_eq!(e.type_of(&schema()), Ok(Type::Bool), "{e}");
        }
        assert_eq!(var("i").eval(&d), Ok(Value::Int(3)));
        assert_eq!(text("x").eval(&d), Ok(Value::Text("x".to_string())));
    }

    // DATA-005, DATA-006: reading an unset variable fails, on either side of `and` and `or`, whatever the other side
    // is: both sides are evaluated.
    #[test]
    fn an_unset_variable_fails_the_evaluation_on_either_side() {
        let d = sample();
        let unset = || Err(EvalError::Unset("u".to_string()));
        for e in [
            var("u"),
            not(eq(var("u"), int(1))),
            eq(var("u"), int(1)),
            lt(int(1), var("u")),
            and(boolean(false), eq(var("u"), int(1))),
            and(eq(var("u"), int(1)), boolean(false)),
            or(boolean(true), eq(var("u"), int(1))),
            or(eq(var("u"), int(1)), boolean(true)),
        ] {
            assert_eq!(e.eval(&d).map(|_| ()), unset(), "{e}");
        }
        // The first unset variable from the left is named.
        assert_eq!(
            and(eq(var("v"), int(1)), eq(var("u"), int(1))).eval(&d),
            Err(EvalError::Unset("v".to_string()))
        );
    }

    // DATA-006: the type rules; an expression that breaks them does not evaluate either.
    #[test]
    fn ill_typed_expressions_are_rejected() {
        let s = schema();
        let d = sample();
        for e in [
            not(var("i")),
            and(var("b"), var("i")),
            or(var("t"), var("b")),
            eq(var("y"), var("y")),
            ne(var("y"), var("y")),
            eq(var("i"), text("3")),
            lt(var("t"), text("z")),
            ge(var("b"), var("f")),
            Expr::Lit(Value::Bytes(vec![])),
        ] {
            assert!(e.type_of(&s).is_err(), "{e}");
            if !matches!(e, Expr::Lit(_)) {
                assert_eq!(e.eval(&d), Err(EvalError::IllTyped), "{e}");
            }
        }
        assert!(var("x").type_of(&s).is_err());
        assert_eq!(var("i").type_of(&s), Ok(Type::Int));
        assert_eq!(var("i").holds(&d), Err(EvalError::IllTyped));
    }

    // DATA-003: assignments evaluate on the data before the firing and apply in order; a copy of an unset variable
    // unsets the target.
    #[test]
    fn data_functions_read_the_data_before_and_apply_in_order() {
        let d = sample();
        let f = [
            Assignment::set("i", int(7)),
            Assignment::set("b", eq(var("i"), int(3))),
            Assignment::copy("t", "w"),
            Assignment::copy("u", "i"),
            Assignment::unset("y"),
            Assignment::set("f", boolean(true)),
            Assignment::unset("f"),
        ];
        let expected: Writes = [
            ("b", Some(Value::Bool(true))),
            ("f", None),
            ("i", Some(Value::Int(7))),
            ("t", None),
            ("u", Some(Value::Int(3))),
            ("y", None),
        ]
        .into_iter()
        .map(|(n, v)| (n.to_string(), v))
        .collect();
        assert_eq!(writes(&f, &d), Ok(expected));
        assert_eq!(
            writes(&[Assignment::set("i", var("u"))], &d),
            Err(EvalError::Unset("u".to_string()))
        );
        for a in &f {
            assert_eq!(a.check(&schema()), Ok(()), "{a:?}");
        }
        for a in [
            Assignment::set("x", int(1)),
            Assignment::set("i", boolean(true)),
            Assignment::copy("i", "t"),
            Assignment::copy("i", "x"),
            Assignment::unset("x"),
        ] {
            assert!(a.check(&schema()).is_err(), "{a:?}");
        }
    }

    // The stored form of an expression reads back as the same expression, and only the one stored form is accepted.
    #[test]
    fn stored_forms_round_trip() {
        let cases = [
            (boolean(true), "true"),
            (int(-9_223_372_036_854_775_808), "-9223372036854775808"),
            (text("a \"b\" \\ c"), "\"a \\\"b\\\" \\\\ c\""),
            (Expr::Lit(Value::Bytes(vec![0, 171, 255])), "#00abff"),
            (Expr::Lit(Value::Bytes(vec![])), "#"),
            (var("x y"), "(var \"x y\")"),
            (
                and(
                    not(eq(var("a"), text(""))),
                    or(lt(int(1), var("n")), ge(int(2), int(3))),
                ),
                "(and (not (= (var \"a\") \"\")) (or (< 1 (var \"n\")) (>= 2 3)))",
            ),
            (
                ne(le(int(0), int(0)), gt(int(0), int(0))),
                "(!= (<= 0 0) (> 0 0))",
            ),
        ];
        for (e, stored) in cases {
            assert_eq!(encode(&e), stored);
            assert_eq!(decode(stored), Ok(e));
        }
        for text in [
            "",
            " ",
            "true ",
            "+1",
            "-0",
            "01",
            "#0",
            "#AB",
            "#zz",
            "\"a",
            "\"\\x\"",
            "(var x)",
            "(var  \"x\")",
            "(not true",
            "#a\u{e9}a",
            "#\u{e9}",
            "(not true))",
            "(= 1)",
            "(= 1 2 3)",
            "(xor true false)",
            "(and true  false)",
            "TRUE",
            "9223372036854775808",
        ] {
            assert!(decode(text).is_err(), "{text:?}");
        }
    }
}
