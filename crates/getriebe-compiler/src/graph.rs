//! The process graph (LANG-010): the form of a process model that every check, the translation and the diagrams work
//! on. It does not depend on the text notation; another input format needs only a reader that produces it. Values
//! stay as they were written (attribute words, durations as text), so that the checks, not the reader, judge them.
//!
//! [`Process`] implements `Display`, which writes the graph in the text notation; parsing that text gives the same
//! graph again, apart from the source lines.

use std::fmt;

use crate::expr::Expr;

/// One process model, read from one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub id: String,
    pub file: String,
    pub line: u32,
    pub data: Vec<DataDecl>,
    /// The defaults for the effects of this process (`effects attempts=… lease=…`).
    pub effects: Vec<Attr>,
    pub body: Block,
}

/// A declared variable of the instance data (DATA-001).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDecl {
    pub name: String,
    pub ty: Type,
    pub control: bool,
    /// The correlation variable of the process (LANG-016): its value picks the instance for messages.
    pub correlation: bool,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Bool,
    /// A 64-bit integer, optionally with a range whose bounds are both included.
    Int(Option<(i64, i64)>),
    Text,
    Bytes,
    Enum(Vec<String>),
    List(Box<Type>),
}

/// The nodes and edges of a process or of a sub-process, in file order. Edges connect nodes of the same block
/// (LANG-006).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    pub label: Option<String>,
    pub event: Option<Event>,
    /// The node a boundary event is attached to.
    pub host: Option<String>,
    pub attrs: Vec<Attr>,
    /// The block of a sub-process or an event sub-process; `None` for every other kind.
    pub block: Option<Block>,
    pub line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    User,
    Service,
    Script,
    Send,
    Receive,
    Manual,
    Rule,
    Xor,
    And,
    Or,
    EventGw,
    Start,
    End,
    Subprocess,
    EventSubprocess,
    Call,
    Catch,
    Throw,
    Boundary,
}

const KINDS: [(Kind, &str); 18] = [
    (Kind::User, "user"),
    (Kind::Service, "service"),
    (Kind::Script, "script"),
    (Kind::Send, "send"),
    (Kind::Receive, "receive"),
    (Kind::Manual, "manual"),
    (Kind::Rule, "rule"),
    (Kind::Xor, "xor"),
    (Kind::And, "and"),
    (Kind::Or, "or"),
    (Kind::EventGw, "eventgw"),
    (Kind::Start, "start"),
    (Kind::End, "end"),
    (Kind::Subprocess, "subprocess"),
    (Kind::Call, "call"),
    (Kind::Catch, "catch"),
    (Kind::Throw, "throw"),
    (Kind::Boundary, "boundary"),
];

impl Kind {
    /// The keyword of the kind; an event sub-process is a `subprocess` with the word `event`.
    pub fn keyword(self) -> &'static str {
        match self {
            Kind::EventSubprocess => "subprocess",
            k => KINDS
                .iter()
                .find(|(kind, _)| *kind == k)
                .map_or("", |(_, w)| w),
        }
    }

    pub fn from_keyword(word: &str) -> Option<Kind> {
        KINDS.iter().find(|(_, w)| *w == word).map(|(k, _)| *k)
    }

    /// A task carried out by a handler (TRANS-009); a `receive` task waits for a message instead.
    pub fn is_handler_task(self) -> bool {
        matches!(
            self,
            Kind::User | Kind::Service | Kind::Script | Kind::Send | Kind::Manual | Kind::Rule
        )
    }

    pub fn is_gateway(self) -> bool {
        matches!(self, Kind::Xor | Kind::And | Kind::Or | Kind::EventGw)
    }
}

/// The event of a node: what a catch waits for, what starts or ends, what a boundary event reacts to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A duration as written; [`duration_seconds`] reads it.
    Timer(String),
    Message(String),
    Error(Option<String>),
    Terminate,
}

/// An attribute `key=value` or a flag `key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attr {
    pub key: String,
    pub value: Value,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Flag,
    /// One word or a comma-separated list of words, as written.
    Words(Vec<String>),
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub cond: Cond,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cond {
    Always,
    When(Expr),
    Default,
}

impl Node {
    pub fn attr(&self, key: &str) -> Option<&Value> {
        self.attrs.iter().find(|a| a.key == key).map(|a| &a.value)
    }

    /// The words of an attribute, empty if it is missing or not a list of words.
    pub fn words(&self, key: &str) -> &[String] {
        match self.attr(key) {
            Some(Value::Words(w)) => w,
            _ => &[],
        }
    }
}

/// The length of a duration in seconds, or `None` if it is outside the subset of ISO 8601 that the notation allows:
/// `PnW`, or `PnDTnHnMnS` with any of the parts left out, in whole numbers.
pub fn duration_seconds(text: &str) -> Option<u64> {
    fn number(s: &str) -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }
    let rest = text.strip_prefix('P')?;
    if let Some(weeks) = rest.strip_suffix('W') {
        return number(weeks)?.checked_mul(7 * 86_400);
    }
    let (date, time) = match rest.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (rest, None),
    };
    let mut total: u64 = 0;
    let mut any = false;
    if !date.is_empty() {
        total = number(date.strip_suffix('D')?)?.checked_mul(86_400)?;
        any = true;
    }
    if let Some(mut time) = time {
        if time.is_empty() {
            return None;
        }
        for (unit, seconds) in [('H', 3_600), ('M', 60), ('S', 1)] {
            if let Some(i) = time.find(unit) {
                total = total.checked_add(number(&time[..i])?.checked_mul(seconds)?)?;
                time = &time[i + 1..];
                any = true;
            }
        }
        if !time.is_empty() {
            return None;
        }
    }
    any.then_some(total)
}

/// The length of a duration in milliseconds, the unit of timers and leases, or `None` if it is outside the allowed
/// subset of ISO 8601 or above the range of the store (`i64::MAX` milliseconds).
pub fn duration_millis(text: &str) -> Option<u64> {
    duration_seconds(text)?
        .checked_mul(1000)
        .filter(|&ms| ms <= i64::MAX as u64)
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Bool => write!(f, "bool"),
            Type::Int(None) => write!(f, "int"),
            Type::Int(Some((lo, hi))) => write!(f, "int[{lo}..{hi}]"),
            Type::Text => write!(f, "text"),
            Type::Bytes => write!(f, "bytes"),
            Type::Enum(values) => write!(f, "enum({})", values.join(", ")),
            Type::List(t) => write!(f, "list({t})"),
        }
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Event::Timer(d) => write!(f, "timer \"{d}\""),
            Event::Message(m) => write!(f, "message \"{m}\""),
            Event::Error(Some(c)) => write!(f, "error \"{c}\""),
            Event::Error(None) => write!(f, "error"),
            Event::Terminate => write!(f, "terminate"),
        }
    }
}

impl fmt::Display for Attr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.value {
            Value::Flag => write!(f, "{}", self.key),
            Value::Words(w) => write!(f, "{}={}", self.key, w.join(",")),
            Value::Expr(e) => write!(f, "{}=({e})", self.key),
        }
    }
}

fn attrs(f: &mut fmt::Formatter<'_>, attrs: &[Attr]) -> fmt::Result {
    for (i, a) in attrs.iter().enumerate() {
        write!(f, "{}{a}", if i == 0 { "" } else { " " })?;
    }
    Ok(())
}

fn block(f: &mut fmt::Formatter<'_>, b: &Block, depth: usize) -> fmt::Result {
    let pad = "  ".repeat(depth);
    for n in &b.nodes {
        write!(f, "{pad}{} {}", n.kind.keyword(), n.id)?;
        if let Some(label) = &n.label {
            write!(f, " \"{label}\"")?;
        }
        if let Some(event) = &n.event {
            write!(f, " {event}")?;
        }
        if let Some(host) = &n.host {
            write!(f, " on {host}")?;
        }
        if n.kind == Kind::EventSubprocess {
            write!(f, " event")?;
        }
        if !n.attrs.is_empty() {
            write!(f, " [")?;
            attrs(f, &n.attrs)?;
            write!(f, "]")?;
        }
        writeln!(f)?;
        if let Some(inner) = &n.block {
            block(f, inner, depth + 1)?;
        }
    }
    if depth == 0 && !b.nodes.is_empty() && !b.edges.is_empty() {
        writeln!(f)?;
    }
    for e in &b.edges {
        match &e.cond {
            Cond::Always => writeln!(f, "{pad}{} -> {}", e.from, e.to)?,
            Cond::When(c) => writeln!(f, "{pad}{} -[{c}]-> {}", e.from, e.to)?,
            Cond::Default => writeln!(f, "{pad}{} ==> {}", e.from, e.to)?,
        }
    }
    Ok(())
}

impl fmt::Display for Process {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "process {}", self.id)?;
        if !self.data.is_empty() || !self.effects.is_empty() {
            writeln!(f)?;
        }
        for d in &self.data {
            writeln!(
                f,
                "data {}: {}{}",
                d.name,
                d.ty,
                if d.control {
                    " control"
                } else if d.correlation {
                    " correlation"
                } else {
                    ""
                }
            )?;
        }
        if !self.effects.is_empty() {
            write!(f, "effects ")?;
            attrs(f, &self.effects)?;
            writeln!(f)?;
        }
        writeln!(f)?;
        block(f, &self.body, 0)
    }
}
