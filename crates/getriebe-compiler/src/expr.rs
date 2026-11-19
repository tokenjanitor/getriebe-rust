//! Expressions (DATA-006): literals, variables, comparisons, `and`, `or`, `not` and parentheses; no arithmetic, no
//! call, no loop. This module parses them by recursive descent, writes them back, checks their types (LANG-002) and
//! evaluates them on control data, which the check of exhaustiveness needs (LANG-005).
//!
//! A name is a variable if the process declares it. Otherwise it may only stand next to an `enum` variable in a
//! comparison, as one of the values of that enum.

use std::fmt;

use crate::diag::Code;
use crate::graph::{DataDecl, Type};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Bool(bool),
    Int(i64),
    Text(String),
    Name(String),
    Not(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl Op {
    fn symbol(self) -> &'static str {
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

    fn is_order(self) -> bool {
        matches!(self, Op::Lt | Op::Le | Op::Gt | Op::Ge)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Bool(bool),
    Int(i64),
    Text(String),
    Name(String),
    Op(Op),
    Not,
    Open,
    Close,
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let mut toks = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|&(_, n)| n);
        let tok = match c {
            ' ' | '\t' => continue,
            '(' => Tok::Open,
            ')' => Tok::Close,
            '=' => Tok::Op(Op::Eq),
            '!' if next == Some('=') => {
                chars.next();
                Tok::Op(Op::Ne)
            }
            '<' | '>' => {
                let eq = next == Some('=');
                if eq {
                    chars.next();
                }
                Tok::Op(match (c, eq) {
                    ('<', false) => Op::Lt,
                    ('<', true) => Op::Le,
                    (_, false) => Op::Gt,
                    (_, true) => Op::Ge,
                })
            }
            '"' => {
                let rest = &s[i + 1..];
                let end = rest.find('"').ok_or("a text in quotes is not closed")?;
                for _ in 0..rest[..=end].chars().count() {
                    chars.next();
                }
                Tok::Text(rest[..end].to_string())
            }
            c if c.is_ascii_digit() || (c == '-' && next.is_some_and(|n| n.is_ascii_digit())) => {
                let mut end = i + c.len_utf8();
                while let Some(&(j, d)) = chars.peek() {
                    if !d.is_ascii_digit() {
                        break;
                    }
                    end = j + 1;
                    chars.next();
                }
                Tok::Int(
                    s[i..end]
                        .parse()
                        .map_err(|_| format!("`{}` is not a 64-bit integer", &s[i..end]))?,
                )
            }
            // `name <- id ("." (id / [0-9]+))*`: dotted parts name the variables of copies (DATA-008).
            c if c.is_ascii_lowercase() || c == '_' => {
                let mut end = i + 1;
                while let Some(&(j, d)) = chars.peek() {
                    let dot = d == '.'
                        && s[j + 1..].chars().next().is_some_and(|n| {
                            n.is_ascii_lowercase() || n.is_ascii_digit() || n == '_'
                        });
                    if !(d.is_ascii_lowercase() || d.is_ascii_digit() || d == '_' || dot) {
                        break;
                    }
                    end = j + 1;
                    chars.next();
                }
                let word = &s[i..end];
                if word.split('.').skip(1).any(|part| {
                    part.starts_with(|c: char| c.is_ascii_digit())
                        && !part.bytes().all(|b| b.is_ascii_digit())
                }) {
                    return Err(format!(
                        "`{word}` is no name: a dotted part is a name or a number"
                    ));
                }
                match word {
                    "true" => Tok::Bool(true),
                    "false" => Tok::Bool(false),
                    "and" => Tok::Op(Op::And),
                    "or" => Tok::Op(Op::Or),
                    "not" => Tok::Not,
                    w => Tok::Name(w.to_string()),
                }
            }
            c => return Err(format!("`{c}` is not allowed in an expression")),
        };
        toks.push(tok);
    }
    Ok(toks)
}

/// Parses an expression; the error is a plain sentence without a final stop.
pub fn parse(s: &str) -> Result<Expr, String> {
    let mut p = Parser {
        toks: lex(s)?,
        pos: 0,
        depth: 0,
    };
    let e = p.or()?;
    match p.toks.get(p.pos) {
        None => Ok(e),
        Some(t) => Err(format!(
            "unexpected {} after the end of the expression",
            describe(t)
        )),
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Bool(b) => format!("`{b}`"),
        Tok::Int(n) => format!("`{n}`"),
        Tok::Text(t) => format!("`\"{t}\"`"),
        Tok::Name(n) => format!("`{n}`"),
        Tok::Op(op) => format!("`{}`", op.symbol()),
        Tok::Not => "`not`".to_string(),
        Tok::Open => "`(`".to_string(),
        Tok::Close => "`)`".to_string(),
    }
}

/// The deepest nesting of `not` and parentheses that an expression may have.
pub const MAX_DEPTH: usize = 64;

/// The reserved words of expressions, which cannot name a variable.
pub const RESERVED: [&str; 5] = ["true", "false", "and", "or", "not"];

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn eat(&mut self, t: &Tok) -> bool {
        let found = self.toks.get(self.pos) == Some(t);
        if found {
            self.pos += 1;
        }
        found
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.eat(&Tok::Op(Op::Or)) {
            left = Expr::Binary(Op::Or, Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.not()?;
        while self.eat(&Tok::Op(Op::And)) {
            left = Expr::Binary(Op::And, Box::new(left), Box::new(self.not()?));
        }
        Ok(left)
    }

    /// Counts one level of nesting, so that a deep expression is an error, not a stack overflow.
    fn nest(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(format!("it is nested deeper than {MAX_DEPTH} levels"));
        }
        Ok(())
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.eat(&Tok::Not) {
            self.nest()?;
            let e = self.not()?;
            self.depth -= 1;
            Ok(Expr::Not(Box::new(e)))
        } else {
            self.comparison()
        }
    }

    fn comparison(&mut self) -> Result<Expr, String> {
        let left = self.atom()?;
        match self.toks.get(self.pos) {
            Some(&Tok::Op(op)) if !matches!(op, Op::And | Op::Or) => {
                self.pos += 1;
                Ok(Expr::Binary(op, Box::new(left), Box::new(self.atom()?)))
            }
            _ => Ok(left),
        }
    }

    fn atom(&mut self) -> Result<Expr, String> {
        let Some(t) = self.toks.get(self.pos).cloned() else {
            return Err("the expression ends too early".to_string());
        };
        self.pos += 1;
        match t {
            Tok::Bool(b) => Ok(Expr::Bool(b)),
            Tok::Int(n) => Ok(Expr::Int(n)),
            Tok::Text(s) => Ok(Expr::Text(s)),
            Tok::Name(n) => Ok(Expr::Name(n)),
            Tok::Open => {
                self.nest()?;
                let e = self.or()?;
                self.depth -= 1;
                if self.eat(&Tok::Close) {
                    Ok(e)
                } else {
                    Err("a `(` is not closed".to_string())
                }
            }
            t => Err(format!(
                "expected a value or a variable, found {}",
                describe(&t)
            )),
        }
    }
}

/// Writes a child expression, in parentheses unless it is a single value.
struct Child<'a>(&'a Expr);

impl fmt::Display for Child<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            e @ (Expr::Not(_) | Expr::Binary(..)) => write!(f, "({e})"),
            e => write!(f, "{e}"),
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Bool(b) => write!(f, "{b}"),
            Expr::Int(n) => write!(f, "{n}"),
            Expr::Text(t) => write!(f, "\"{t}\""),
            Expr::Name(n) => write!(f, "{n}"),
            Expr::Not(e) => write!(f, "not {}", Child(e)),
            Expr::Binary(op, l, r) => write!(f, "{} {} {}", Child(l), op.symbol(), Child(r)),
        }
    }
}

/// A type error: the code (`E-EXPR-TYPE` or `E-DATA-UNKNOWN`), a sentence and a hint.
#[derive(Debug)]
pub struct TypeError {
    pub code: Code,
    pub message: String,
    pub hint: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Ty<'a> {
    Bool,
    Int,
    Text,
    Bytes,
    Enum(&'a [String]),
    List,
    /// A name that is not a declared variable: allowed only as the value of an enum.
    Literal(&'a str),
}

impl fmt::Display for Ty<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Bool => write!(f, "bool"),
            Ty::Int => write!(f, "int"),
            Ty::Text => write!(f, "text"),
            Ty::Bytes => write!(f, "bytes"),
            Ty::Enum(v) => write!(f, "enum({})", v.join(", ")),
            Ty::List => write!(f, "list"),
            Ty::Literal(n) => write!(f, "`{n}`"),
        }
    }
}

fn type_error(message: String, hint: &str) -> TypeError {
    TypeError {
        code: Code::ExprType,
        message,
        hint: hint.to_string(),
    }
}

fn known(t: Ty<'_>) -> Result<Ty<'_>, TypeError> {
    match t {
        Ty::Literal(n) => Err(TypeError {
            code: Code::DataUnknown,
            message: format!("`{n}` is not a declared variable."),
            hint: format!("Declare it with `data {n}: <type>`, or check the spelling."),
        }),
        t => Ok(t),
    }
}

fn type_of<'a>(e: &'a Expr, data: &'a [DataDecl]) -> Result<Ty<'a>, TypeError> {
    match e {
        Expr::Bool(_) => Ok(Ty::Bool),
        Expr::Int(_) => Ok(Ty::Int),
        Expr::Text(_) => Ok(Ty::Text),
        Expr::Name(n) => Ok(match data.iter().find(|d| d.name == *n).map(|d| &d.ty) {
            None => Ty::Literal(n),
            Some(Type::Bool) => Ty::Bool,
            Some(Type::Int(_)) => Ty::Int,
            Some(Type::Text) => Ty::Text,
            Some(Type::Bytes) => Ty::Bytes,
            Some(Type::Enum(v)) => Ty::Enum(v),
            Some(Type::List(_)) => Ty::List,
        }),
        Expr::Not(x) => {
            expect_bool(x, data, "`not`")?;
            Ok(Ty::Bool)
        }
        Expr::Binary(op @ (Op::And | Op::Or), l, r) => {
            let what = format!("`{}`", op.symbol());
            expect_bool(l, data, &what)?;
            expect_bool(r, data, &what)?;
            Ok(Ty::Bool)
        }
        Expr::Binary(op, l, r) => {
            let (a, b) = (type_of(l, data)?, type_of(r, data)?);
            match (&a, &b) {
                (Ty::Enum(values), Ty::Literal(n)) | (Ty::Literal(n), Ty::Enum(values)) => {
                    if op.is_order() {
                        return Err(type_error(
                            format!(
                                "`{}` compares values of an enum, which have no order.",
                                op.symbol()
                            ),
                            "Compare an enum with `=` or `!=`.",
                        ));
                    }
                    if !values.iter().any(|v| v == n) {
                        return Err(type_error(
                            format!("`{n}` is not a value of {}.", Ty::Enum(values)),
                            "Use one of the values of the enum, or declare the variable.",
                        ));
                    }
                }
                _ => {
                    let (a, b) = (known(a)?, known(b)?);
                    if op.is_order() && (a != Ty::Int || b != Ty::Int) {
                        return Err(type_error(
                            format!(
                                "`{}` compares {a} with {b}; only int values have an order.",
                                op.symbol()
                            ),
                            "Use `=` or `!=`, or compare int values.",
                        ));
                    }
                    if a != b {
                        return Err(type_error(
                            format!("`{}` compares {a} with {b}.", op.symbol()),
                            "Compare values of the same type.",
                        ));
                    }
                    if matches!(a, Ty::Bytes | Ty::List) {
                        return Err(type_error(
                            format!("Values of type {a} cannot be compared."),
                            "Conditions read bool, int, text and enum variables.",
                        ));
                    }
                }
            }
            Ok(Ty::Bool)
        }
    }
}

fn expect_bool(e: &Expr, data: &[DataDecl], what: &str) -> Result<(), TypeError> {
    match known(type_of(e, data)?)? {
        Ty::Bool => Ok(()),
        t => Err(type_error(
            format!("{what} needs a bool, but `{e}` is {t}."),
            "Compare the value, for example `x = 1`, to get a bool.",
        )),
    }
}

/// Checks that a condition is a well-typed expression of type `bool` over the declared data (LANG-002).
pub fn check_condition(e: &Expr, data: &[DataDecl]) -> Result<(), TypeError> {
    expect_bool(e, data, "A condition")
}

/// The declared variables that an expression reads, each once, in order of appearance.
pub fn variables<'a>(e: &'a Expr, data: &[DataDecl]) -> Vec<&'a str> {
    fn walk<'a>(e: &'a Expr, data: &[DataDecl], out: &mut Vec<&'a str>) {
        match e {
            Expr::Name(n) if data.iter().any(|d| d.name == *n) && !out.contains(&n.as_str()) => {
                out.push(n)
            }
            Expr::Not(x) => walk(x, data, out),
            Expr::Binary(_, l, r) => {
                walk(l, data, out);
                walk(r, data, out);
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(e, data, &mut out);
    out
}

/// A value of control data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    Bool(bool),
    Int(i64),
    Text(String),
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Val::Bool(b) => write!(f, "{b}"),
            Val::Int(n) => write!(f, "{n}"),
            Val::Text(t) => write!(f, "{t}"),
        }
    }
}

/// Evaluates a well-typed expression. `env` gives the value of every variable it reads; any other name is the value of
/// an enum.
pub fn eval(e: &Expr, env: &[(&str, Val)]) -> Val {
    match e {
        Expr::Bool(b) => Val::Bool(*b),
        Expr::Int(n) => Val::Int(*n),
        Expr::Text(t) => Val::Text(t.clone()),
        Expr::Name(n) => env
            .iter()
            .find(|(v, _)| v == n)
            .map_or_else(|| Val::Text(n.clone()), |(_, x)| x.clone()),
        Expr::Not(x) => Val::Bool(eval(x, env) != Val::Bool(true)),
        Expr::Binary(op, l, r) => {
            let (a, b) = (eval(l, env), eval(r, env));
            Val::Bool(match (op, &a, &b) {
                (Op::And, _, _) => a == Val::Bool(true) && b == Val::Bool(true),
                (Op::Or, _, _) => a == Val::Bool(true) || b == Val::Bool(true),
                (Op::Eq, _, _) => a == b,
                (Op::Ne, _, _) => a != b,
                (Op::Lt, Val::Int(x), Val::Int(y)) => x < y,
                (Op::Le, Val::Int(x), Val::Int(y)) => x <= y,
                (Op::Gt, Val::Int(x), Val::Int(y)) => x > y,
                (Op::Ge, Val::Int(x), Val::Int(y)) => x >= y,
                _ => false,
            })
        }
    }
}
