//! Diagrams of process graphs (LANG-003): a [Mermaid](https://mermaid.js.org) flowchart drawn from the graph alone
//! (LANG-010), not from the net it translates into. The output is Mermaid source text; rendering it is left to
//! whatever shows the document.
//!
//! The diagram reads left to right and follows BPMN where Mermaid has a fitting form:
//!
//! | Node | Form |
//! |---|---|
//! | task | rounded box, the kind after the label, for example `Check order (user)` |
//! | `call` | box with double sides, the called process after the label |
//! | `xor`, `and`, `or` | diamond with the marker `×`, `+` or `○` |
//! | `eventgw` | hexagon |
//! | `start` | circle |
//! | `end` | circle with a thick border |
//! | `catch`, `throw`, `boundary` | double circle with the event; a boundary event is tied to its host by a dotted line |
//! | `subprocess` | frame around its block; an event sub-process has a dashed frame |
//!
//! Events show their trigger after the label, for example `Paid (message payment)`. A boundary event that does not
//! interrupt, and the start of a non-interrupting event sub-process, have a dashed border. A conditional edge carries
//! its condition as text, a default edge is thick and says `default`. A loop adds `↻` to the label, a multi-instance
//! `|||` (parallel) or `≡` (sequential).
//!
//! The output uses only the classic flowchart syntax and renders the same with Mermaid 10 and 11.

use std::fmt::Write;

use crate::graph::{Block, Cond, Event, Kind, Node, Process, Value};

/// The Mermaid flowchart of a process, ending with a newline.
pub fn mermaid(process: &Process) -> String {
    let mut d = Drawing::default();
    d.out.push_str("flowchart LR\n");
    d.block(&process.body, 1);
    for (class, style) in [
        ("end_event", "stroke-width:4px"),
        ("nonint", "stroke-dasharray:5 5"),
    ] {
        let members: Vec<&str> = d
            .classes
            .iter()
            .filter(|(c, _)| *c == class)
            .map(|(_, id)| id.as_str())
            .collect();
        if !members.is_empty() {
            let _ = writeln!(d.out, "    classDef {class} {style}");
            let _ = writeln!(d.out, "    class {} {class}", members.join(","));
        }
    }
    d.out
}

#[derive(Default)]
struct Drawing {
    out: String,
    /// Nodes that take a class, as (class, Mermaid id), in drawing order.
    classes: Vec<(&'static str, String)>,
}

impl Drawing {
    fn block(&mut self, b: &Block, depth: usize) {
        let pad = "    ".repeat(depth);
        for n in &b.nodes {
            let id = mermaid_id(&n.id);
            if let Some(inner) = &n.block {
                let _ = writeln!(self.out, "{pad}subgraph {id} [\"{}\"]", subprocess_title(n));
                let _ = writeln!(self.out, "{pad}    direction LR");
                self.block(inner, depth + 1);
                let _ = writeln!(self.out, "{pad}end");
                if n.kind == Kind::EventSubprocess {
                    let _ = writeln!(self.out, "{pad}style {id} stroke-dasharray:5 5");
                }
                continue;
            }
            let (open, close) = shape(n.kind);
            let _ = writeln!(self.out, "{pad}{id}{open}\"{}\"{close}", node_label(n));
            match n.kind {
                Kind::End => self.classes.push(("end_event", id.clone())),
                Kind::Boundary => {
                    if let Some(host) = &n.host {
                        let _ = writeln!(self.out, "{pad}{} -.- {id}", mermaid_id(host));
                    }
                }
                _ => {}
            }
            if n.attr("nonint").is_some() {
                self.classes.push(("nonint", mermaid_id(&n.id)));
            }
        }
        for e in &b.edges {
            let (from, to) = (mermaid_id(&e.from), mermaid_id(&e.to));
            let _ = match &e.cond {
                Cond::Always => writeln!(self.out, "{pad}{from} --> {to}"),
                Cond::When(c) => writeln!(
                    self.out,
                    "{pad}{from} -->|\"{}\"| {to}",
                    escape(&c.to_string())
                ),
                Cond::Default => writeln!(self.out, "{pad}{from} ==>|\"default\"| {to}"),
            };
        }
    }
}

/// The brackets of a node's form.
fn shape(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Xor | Kind::And | Kind::Or => ("{", "}"),
        Kind::EventGw => ("{{", "}}"),
        Kind::Start | Kind::End => ("((", "))"),
        Kind::Catch | Kind::Throw | Kind::Boundary => ("(((", ")))"),
        Kind::Call => ("[[", "]]"),
        // Tasks; a sub-process is drawn as a frame and does not get here.
        _ => ("(", ")"),
    }
}

/// The text of a node, escaped: its label (for a task or call, the id if it has none) with the markers of a loop or
/// multi-instance, followed by its kind or event in parentheses. The text stays on one line: Mermaid 11 reads a
/// label with `<br/>` in another way, in which the escaping of `escape` no longer holds.
fn node_label(n: &Node) -> String {
    let label = n.label.as_deref().map(escape);
    let event = n.event.as_ref().map(event_text);
    let (main, detail) = match n.kind {
        Kind::Xor | Kind::And | Kind::Or => {
            // `+` at the start of a label would be a Markdown list item, see `escape`.
            let marker = match n.kind {
                Kind::Xor => "×",
                Kind::And => "#43;",
                _ => "○",
            };
            let wait = match n.attr("wait") {
                Some(Value::Words(w)) => Some(format!("wait {}", escape(&w.join(",")))),
                _ => None,
            };
            (
                Some(label.map_or_else(|| marker.to_string(), |l| format!("{marker} {l}"))),
                wait,
            )
        }
        Kind::Throw => (
            label,
            Some(event.map_or_else(|| "throw".to_string(), |e| format!("throw {e}"))),
        ),
        Kind::EventGw | Kind::Start | Kind::End | Kind::Catch | Kind::Boundary => (label, event),
        Kind::Call => (
            Some(label.unwrap_or_else(|| n.id.clone())),
            Some(match n.words("process") {
                [] => "call".to_string(),
                called => format!("call {}", escape(&called.join(","))),
            }),
        ),
        _ => (
            Some(label.unwrap_or_else(|| n.id.clone())),
            Some(match event {
                Some(e) => format!("{} {e}", n.kind.keyword()),
                None => n.kind.keyword().to_string(),
            }),
        ),
    };
    let main = match (main, markers(n)) {
        (Some(m), Some(k)) => Some(format!("{m} {k}")),
        (None, Some(k)) => Some(k.to_string()),
        (m, None) => m,
    };
    match (main, detail) {
        (Some(m), Some(d)) => format!("{m} ({d})"),
        (Some(m), None) => m,
        (None, Some(d)) => d,
        // An empty text would show the id; a blank keeps the circle of an unnamed event empty.
        (None, None) => " ".to_string(),
    }
}

fn subprocess_title(n: &Node) -> String {
    let mut title = n.label.as_deref().map_or_else(|| n.id.clone(), escape);
    if n.kind == Kind::EventSubprocess {
        title.push_str(" (event)");
    }
    if let Some(m) = markers(n) {
        title.push(' ');
        title.push_str(m);
    }
    title
}

/// The markers of a loop or a multi-instance, as BPMN draws them below a task.
fn markers(n: &Node) -> Option<&'static str> {
    if n.attr("loop").is_some() {
        return Some("↻");
    }
    match n.words("multi").first().map(String::as_str) {
        Some("parallel") => Some("|||"),
        Some("sequential") => Some("≡"),
        _ => None,
    }
}

fn event_text(e: &Event) -> String {
    escape(&match e {
        Event::Timer(d) => format!("timer {d}"),
        Event::Message(m) => format!("message {m}"),
        Event::Error(Some(c)) => format!("error {c}"),
        Event::Error(None) => "error".to_string(),
        Event::Terminate => "terminate".to_string(),
    })
}

/// Words that Mermaid reads as part of its syntax. A node with such an id gets the id with a capital first letter,
/// which no id of the notation has, so it cannot clash.
const MERMAID_WORDS: [&str; 11] = [
    "end",
    "subgraph",
    "graph",
    "flowchart",
    "direction",
    "style",
    "class",
    "classdef",
    "click",
    "linkstyle",
    "call",
];

fn mermaid_id(id: &str) -> String {
    if MERMAID_WORDS.contains(&id) {
        let mut chars = id.chars();
        chars
            .next()
            .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
            .unwrap_or_default()
    } else {
        id.to_string()
    }
}

/// Text inside a quoted Mermaid string. Mermaid reads such a string as Markdown and replaces its entity codes
/// (`#quot;`, `#35;`) only afterwards, so a character that would end the string, start HTML, or start Markdown
/// (emphasis, code, links, headings, quotes, lists) is written as an entity code. Each piece of a label is escaped on
/// its own and may start a line, so its first character is treated as the start of a line.
fn escape(text: &str) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    let digits = chars.iter().take_while(|c| c.is_ascii_digit()).count();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| chars[j]);
        let next = chars.get(i + 1).copied();
        let entity = match c {
            '"' => Some("quot"),
            '&' => Some("amp"),
            '<' => Some("lt"),
            '>' => Some("gt"),
            _ => None,
        };
        let numeric = match c {
            '#' | '*' | '`' | '~' | '[' | ']' | '\\' | '!' => true,
            // Within a word, `_` is not emphasis.
            '_' => {
                !(prev.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric))
            }
            // A list item, a heading underline.
            '+' | '-' | '=' => i == 0,
            // A numbered list item.
            '.' | ')' => i == digits && digits > 0,
            // A link.
            ':' => next == Some('/'),
            _ => false,
        };
        match entity {
            Some(name) => {
                let _ = write!(out, "#{name};");
            }
            None if numeric => {
                let _ = write!(out, "#{};", u32::from(c));
            }
            None => out.push(c),
        }
    }
    out
}
