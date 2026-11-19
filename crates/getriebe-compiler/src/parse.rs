//! The reader of the text notation: line based, with indented blocks for sub-processes; only expressions are parsed
//! by recursive descent (in `expr`). It reads the whole grammar of `docs/spec/notation.md` and produces the process
//! graph; whether a construct is supported is for the checks to say (LANG-011). A line with a syntax error is
//! reported and skipped, together with the lines indented below it, so that one run reports every syntax error of a
//! file; a file with a syntax error yields no graph.

use crate::diag::{Code, Diagnostic};
use crate::expr;
use crate::graph::{Attr, Block, Cond, DataDecl, Edge, Event, Kind, Node, Process, Type, Value};

type Fail = (String, String);

fn fail<T>(message: impl Into<String>, hint: impl Into<String>) -> Result<T, Fail> {
    Err((message.into(), hint.into()))
}

/// Identifiers of processes, nodes and variables: `snake_case`.
pub fn is_id(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The text of a line before a `//` comment that is not inside quotes.
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    let bytes = line.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            b'/' if !quoted && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

struct Cursor<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.pos..]
    }

    fn space(&mut self) {
        self.pos = self.s.len() - self.rest().trim_start().len();
    }

    fn done(&mut self) -> bool {
        self.space();
        self.rest().is_empty()
    }

    /// Consumes `t` after optional spaces.
    fn eat(&mut self, t: &str) -> bool {
        self.space();
        self.eat_here(t)
    }

    /// Consumes `t` right here, without spaces before it.
    fn eat_here(&mut self, t: &str) -> bool {
        let found = self.rest().starts_with(t);
        if found {
            self.pos += t.len();
        }
        found
    }

    /// A word: letters, digits and `_`, with `.` and `-` inside (as in `billing.write`), or an integer with a sign.
    fn word(&mut self) -> Option<&'a str> {
        self.space();
        let b = self.rest().as_bytes();
        let alnum = |i: usize| {
            b.get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        };
        let mut end =
            usize::from(b.first() == Some(&b'-') && b.get(1).is_some_and(u8::is_ascii_digit));
        while alnum(end) || (end > 0 && matches!(b.get(end), Some(b'.' | b'-')) && alnum(end + 1)) {
            end += 1;
        }
        (end > 0).then(|| {
            let w = &self.rest()[..end];
            self.pos += end;
            w
        })
    }

    /// The next word if it is `keyword`.
    fn keyword(&mut self, keyword: &str) -> bool {
        let at = self.pos;
        if self.word() == Some(keyword) {
            return true;
        }
        self.pos = at;
        false
    }

    fn id(&mut self, what: &str) -> Result<String, Fail> {
        match self.word() {
            Some(w) if is_id(w) => Ok(w.to_string()),
            Some(w) => fail(
                format!("`{w}` is not a valid {what}."),
                "Ids are snake_case: lower-case letters, digits and `_`, starting with a letter or `_`.",
            ),
            None => fail(
                format!("A {what} is missing here."),
                "Write the id as a snake_case word.",
            ),
        }
    }

    /// A text in quotes, if one follows.
    fn text(&mut self) -> Result<Option<String>, Fail> {
        self.space();
        if !self.eat_here("\"") {
            return Ok(None);
        }
        match self.rest().find('"') {
            Some(end) => {
                let t = self.rest()[..end].to_string();
                self.pos += end + 1;
                Ok(Some(t))
            }
            None => fail(
                "A text in quotes is not closed.",
                "Close the text with `\"`; a text cannot contain `\"`.",
            ),
        }
    }

    /// The text up to `end` outside quotes, consuming `end`.
    fn until(&mut self, end: &str) -> Option<&'a str> {
        let rest = self.rest();
        let mut quoted = false;
        for (i, c) in rest.char_indices() {
            if c == '"' {
                quoted = !quoted;
            } else if !quoted && rest[i..].starts_with(end) {
                self.pos += i + end.len();
                return Some(&rest[..i]);
            }
        }
        None
    }

    /// The inside of parentheses whose `(` was just consumed, consuming the matching `)`.
    fn parenthesized(&mut self) -> Result<&'a str, Fail> {
        let rest = self.rest();
        let (mut depth, mut quoted) = (1, false);
        for (i, c) in rest.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '(' if !quoted => depth += 1,
                ')' if !quoted => {
                    depth -= 1;
                    if depth == 0 {
                        self.pos += i + 1;
                        return Ok(&rest[..i]);
                    }
                }
                _ => {}
            }
        }
        fail("A `(` is not closed.", "Close the expression with `)`.")
    }

    /// A word of an attribute value: everything up to a space, `,` or `]`.
    fn value_word(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        let end = rest
            .find(|c: char| c.is_whitespace() || ",[]()=\"".contains(c))
            .unwrap_or(rest.len());
        (end > 0).then(|| {
            self.pos += end;
            &rest[..end]
        })
    }

    fn at_edge(&mut self) -> bool {
        self.space();
        ["->", "-[", "==>"]
            .iter()
            .any(|op| self.rest().starts_with(op))
    }
}

fn expression(s: &str) -> Result<expr::Expr, Fail> {
    expr::parse(s).map_err(|m| {
        (
            format!("The expression `{}` is not valid: {m}.", s.trim()),
            "See the expression language in DATA-006.".into(),
        )
    })
}

/// Attributes up to `]` (in brackets) or to the end of the line (`effects`).
fn attrs(c: &mut Cursor, line: u32, bracketed: bool) -> Result<Vec<Attr>, Fail> {
    let mut out = Vec::new();
    loop {
        if bracketed && c.eat("]") {
            return Ok(out);
        }
        if c.done() {
            return if bracketed {
                fail("The attributes are not closed.", "Close them with `]`.")
            } else {
                Ok(out)
            };
        }
        let key = c.id("attribute name")?;
        let value = if !c.eat_here("=") {
            Value::Flag
        } else if c.eat_here("(") {
            Value::Expr(expression(c.parenthesized()?)?)
        } else {
            let mut words = Vec::new();
            loop {
                match c.value_word() {
                    Some(w) => words.push(w.to_string()),
                    None => {
                        return fail(
                            format!("The value of `{key}` is missing."),
                            "Write `key=value`.",
                        );
                    }
                }
                if !c.eat_here(",") {
                    break;
                }
                c.space();
            }
            Value::Words(words)
        };
        out.push(Attr { key, value, line });
    }
}

fn data_type(c: &mut Cursor) -> Result<Type, Fail> {
    let bound = |c: &mut Cursor| -> Result<i64, Fail> {
        c.word().and_then(|w| w.parse().ok()).map_or_else(
            || {
                fail(
                    "A bound of the range is not an integer.",
                    "Write a range as `int[lo..hi]`.",
                )
            },
            Ok,
        )
    };
    Ok(match c.word() {
        Some("bool") => Type::Bool,
        Some("text") => Type::Text,
        Some("bytes") => Type::Bytes,
        Some("int") if c.eat_here("[") => {
            let lo = bound(c)?;
            if !c.eat("..") {
                return fail(
                    "A range needs `..` between its bounds.",
                    "Write a range as `int[lo..hi]`.",
                );
            }
            let hi = bound(c)?;
            if !c.eat("]") {
                return fail(
                    "The range is not closed.",
                    "Write a range as `int[lo..hi]`.",
                );
            }
            Type::Int(Some((lo, hi)))
        }
        Some("int") => Type::Int(None),
        Some("enum") if c.eat("(") => {
            let mut values = vec![c.id("enum value")?];
            while c.eat(",") {
                values.push(c.id("enum value")?);
            }
            if !c.eat(")") {
                return fail(
                    "The values of the enum are not closed.",
                    "Write an enum as `enum(a, b, c)`.",
                );
            }
            Type::Enum(values)
        }
        Some("list") if c.eat("(") => {
            let t = data_type(c)?;
            if !c.eat(")") {
                return fail(
                    "The list type is not closed.",
                    "Write a list as `list(type)`.",
                );
            }
            Type::List(Box::new(t))
        }
        _ => {
            return fail(
                "A type is missing or unknown here.",
                "Types are bool, int, int[lo..hi], text, bytes, enum(a, b) and list(type).",
            );
        }
    })
}

fn event(c: &mut Cursor) -> Result<Option<Event>, Fail> {
    let named = |c: &mut Cursor, what: &str| -> Result<String, Fail> {
        c.text()?.map_or_else(
            || {
                fail(
                    format!("The {what} in quotes is missing."),
                    "For example `timer \"P7D\"`.",
                )
            },
            Ok,
        )
    };
    Ok(if c.keyword("timer") {
        Some(Event::Timer(named(c, "duration")?))
    } else if c.keyword("message") {
        Some(Event::Message(named(c, "message name")?))
    } else if c.keyword("error") {
        Some(Event::Error(c.text()?))
    } else if c.keyword("terminate") {
        Some(Event::Terminate)
    } else {
        None
    })
}

fn node(c: &mut Cursor, kind: Kind, line: u32) -> Result<Node, Fail> {
    let id = c.id("node id")?;
    let label = c.text()?;
    let event = event(c)?;
    let host = if c.keyword("on") {
        Some(c.id("node id")?)
    } else {
        None
    };
    let mut kind = kind;
    if c.keyword("event") {
        if kind != Kind::Subprocess {
            return fail(
                "Only a `subprocess` can be an `event` sub-process.",
                "Remove `event`.",
            );
        }
        kind = Kind::EventSubprocess;
    }
    let attrs = if c.eat("[") {
        attrs(c, line, true)?
    } else {
        Vec::new()
    };
    if !c.done() {
        return fail(
            format!("Unexpected `{}` after the node.", c.rest()),
            "A node is `kind id \"label\" event [attributes]`, with every part after the id optional.",
        );
    }
    let block = matches!(kind, Kind::Subprocess | Kind::EventSubprocess).then(Block::default);
    Ok(Node {
        id,
        kind,
        label,
        event,
        host,
        attrs,
        block,
        line,
    })
}

fn edges(c: &mut Cursor, first: &str, line: u32) -> Result<Vec<Edge>, Fail> {
    if !is_id(first) {
        return fail(
            format!("`{first}` is not a valid node id."),
            "Edges connect nodes by their snake_case ids.",
        );
    }
    let mut from = first.to_string();
    let mut out = Vec::new();
    while !c.done() {
        let cond = if c.eat_here("->") {
            Cond::Always
        } else if c.eat_here("==>") {
            Cond::Default
        } else if c.eat_here("-[") {
            match c.until("]->") {
                Some(e) => Cond::When(expression(e)?),
                None => {
                    return fail(
                        "A conditional edge is not closed.",
                        "Write it as `a -[condition]-> b`.",
                    );
                }
            }
        } else {
            return fail(
                format!("Expected an edge at `{}`.", c.rest()),
                "Edges are `a -> b`, `a -[condition]-> b` and `a ==> b` (default), and can be chained.",
            );
        };
        let to = c.id("node id")?;
        out.push(Edge {
            from: std::mem::replace(&mut from, to.clone()),
            to,
            cond,
            line,
        });
    }
    if out.is_empty() {
        return fail("An edge line needs at least one edge.", "Write `a -> b`.");
    }
    Ok(out)
}

struct Frame {
    indent: usize,
    block: Block,
    owner: Option<Node>,
}

struct Reader<'a> {
    file: &'a str,
    diagnostics: Vec<Diagnostic>,
    process: Option<(String, u32)>,
    data: Vec<DataDecl>,
    effects: Vec<Attr>,
    stack: Vec<Frame>,
    /// The last line was a sub-process, so the next line may open its block.
    opened: bool,
    /// Lines indented deeper than this belong to a line with a syntax error and are skipped.
    skip_below: Option<usize>,
    /// The current line is indented with a tab.
    tabbed: bool,
}

impl Reader<'_> {
    fn report(&mut self, line: u32, (message, hint): Fail) {
        let file = self.file.to_string();
        self.diagnostics.push(Diagnostic {
            code: Code::Syntax,
            file,
            line,
            message,
            hint,
        });
    }

    /// Closes the innermost block and adds its sub-process to the enclosing block.
    fn close(&mut self) {
        let frame = self.stack.pop().expect("an open block");
        let mut owner = frame
            .owner
            .expect("a block below the top level has an owner");
        owner.block = Some(frame.block);
        self.stack
            .last_mut()
            .expect("the top level")
            .block
            .nodes
            .push(owner);
    }

    fn line(&mut self, line: u32, raw: &str) {
        let content = strip_comment(raw).trim_end();
        let body = content.trim_start_matches([' ', '\t']);
        if body.is_empty() {
            return;
        }
        let indent = content.len() - body.len();
        if self.process.is_none() && !self.diagnostics.is_empty() {
            return; // without its first line, the rest of the file cannot be read
        }
        if let Some(depth) = self.skip_below {
            if indent > depth {
                return;
            }
            self.skip_below = None;
        }
        self.tabbed = content[..indent].contains('\t');
        if let Err(f) = self.statement(line, indent, body) {
            self.report(line, f);
            self.opened = false;
            self.skip_below = Some(indent);
        }
    }

    fn statement(&mut self, line: u32, indent: usize, body: &str) -> Result<(), Fail> {
        let mut c = Cursor { s: body, pos: 0 };
        if self.process.is_none() {
            if indent > 0 || !c.keyword("process") {
                return fail(
                    "A file starts with `process <id>`.",
                    "Name the process on the first line.",
                );
            }
            let id = c.id("process id")?;
            if !c.done() {
                return fail(
                    "Unexpected text after the process id.",
                    "Write `process <id>`.",
                );
            }
            self.process = Some((id, line));
            self.stack.push(Frame {
                indent: 0,
                block: Block::default(),
                owner: None,
            });
            return Ok(());
        }
        let top = self.stack.last().map_or(0, |f| f.indent);
        if std::mem::take(&mut self.opened) && indent > top {
            let frame = self.stack.last_mut().expect("the top level");
            let owner = frame.block.nodes.pop();
            self.stack.push(Frame {
                indent,
                block: Block::default(),
                owner,
            });
        }
        while self.stack.len() > 1 && indent < self.stack.last().map_or(0, |f| f.indent) {
            self.close();
        }
        if indent != self.stack.last().map_or(0, |f| f.indent) {
            return fail(
                "The indentation of this line matches no open block.",
                "Indent the lines of a sub-process block below its `subprocess` line, all by the same amount.",
            );
        }
        if self.tabbed {
            return fail(
                "The line is indented with a tab.",
                "Indent blocks with spaces.",
            );
        }
        let top_level = self.stack.len() == 1;
        let Some(first) = c.word() else {
            return fail(
                "A line starts with a keyword or a node id.",
                "See the grammar in the notation.",
            );
        };
        if c.at_edge() {
            let edges = edges(&mut c, first, line)?;
            self.stack
                .last_mut()
                .expect("the top level")
                .block
                .edges
                .extend(edges);
            return Ok(());
        }
        match first {
            "process" => fail(
                "A file describes one process; this is a second `process` line.",
                "Put every process in a file of its own.",
            ),
            "data" | "effects" if !top_level => fail(
                format!(
                    "`{first}` belongs to the top level of the process, not to a sub-process block."
                ),
                "Move the line to the top level; a sub-process sees the data of its process.",
            ),
            "data" => {
                let name = c.id("variable name")?;
                if crate::expr::RESERVED.contains(&name.as_str()) {
                    return fail(
                        format!(
                            "`{name}` is a reserved word of expressions and cannot name a variable."
                        ),
                        "Choose another name.",
                    );
                }
                if !c.eat(":") {
                    return fail(
                        "A `:` is missing after the variable name.",
                        "Write `data name: type`.",
                    );
                }
                let ty = data_type(&mut c)?;
                let control = c.keyword("control");
                let correlation = !control && c.keyword("correlation");
                if !c.done() {
                    return fail(
                        format!("Unexpected `{}` after the type.", c.rest()),
                        "Write `data name: type control` or `data name: type correlation`.",
                    );
                }
                self.data.push(DataDecl {
                    name,
                    ty,
                    control,
                    correlation,
                    line,
                });
                Ok(())
            }
            "effects" => {
                let attrs = attrs(&mut c, line, false)?;
                self.effects.extend(attrs);
                Ok(())
            }
            word => match Kind::from_keyword(word) {
                Some(kind) => {
                    let node = node(&mut c, kind, line)?;
                    self.opened = node.block.is_some();
                    self.stack
                        .last_mut()
                        .expect("the top level")
                        .block
                        .nodes
                        .push(node);
                    Ok(())
                }
                None => fail(
                    format!("`{word}` is not a keyword, and no edge follows it."),
                    "A line is a node (`kind id ...`), edges (`a -> b`), `data` or `effects`.",
                ),
            },
        }
    }
}

/// Reads one file into a process graph, or returns its syntax errors.
pub fn parse(file: &str, text: &str) -> Result<Process, Vec<Diagnostic>> {
    let mut r = Reader {
        file,
        diagnostics: Vec::new(),
        process: None,
        data: Vec::new(),
        effects: Vec::new(),
        stack: Vec::new(),
        opened: false,
        skip_below: None,
        tabbed: false,
    };
    for (i, raw) in text.lines().enumerate() {
        r.line(u32::try_from(i + 1).unwrap_or(u32::MAX), raw);
    }
    let Some((id, line)) = r.process.take() else {
        if r.diagnostics.is_empty() {
            r.report(
                1,
                (
                    "The file holds no process.".into(),
                    "Name the process on the first line.".into(),
                ),
            );
        }
        return Err(r.diagnostics);
    };
    if !r.diagnostics.is_empty() {
        return Err(r.diagnostics);
    }
    while r.stack.len() > 1 {
        r.close();
    }
    let body = r.stack.pop().map(|f| f.block).unwrap_or_default();
    Ok(Process {
        id,
        file: file.to_string(),
        line,
        data: r.data,
        effects: r.effects,
        body,
    })
}
