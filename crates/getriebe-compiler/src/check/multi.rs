//! Multi-instance nodes (LANG-019, DATA-008): what the checks and the translation share about them, the body
//! variables and the variables of the copies, and the checks of the nodes. A list (`over`) is not translated yet
//! (`E-NOT-YET`).
//!
//! The checks: the body is a task with a handler, a call activity or a sub-process, `multi` and `count` go together and
//! not with `loop` (`E-ATTR`), the count is a number or a declared `int` with a range marked `control`
//! (`E-DATA-UNKNOWN`, `E-MULTI-UNBOUNDED`), *K* (the number, or the upper bound of the range) is from 1 to
//! [`MAX_COPIES`] (`E-MULTI-SIZE`), the body waits for no message
//! (`E-NOT-YET`), `index` and `count` are read and not written inside it (`E-ATTR`), a called process that is the body
//! declares them as `int` if at all (`E-CALL-DATA`), and no plain read outside a body relies on a variable that only
//! the copies write (`E-MULTI-OUT`). One outgoing edge (`E-LOOP-OUT`) is checked with the edges, and the host of a
//! boundary event (`E-BOUNDARY-HOST`) with the boundary events.

use std::collections::{BTreeSet, HashSet};

use super::{Checker, declared};
use crate::diag::Code;
use crate::expr;
use crate::graph::{Block, Cond, DataDecl, Event, Kind, Node, Process, Type, Value};

/// The largest number of copies of a multi-instance node (`E-MULTI-SIZE`, TRANS-028).
pub(crate) const MAX_COPIES: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Order {
    Parallel,
    Sequential,
}

/// A multi-instance node (LANG-019): its order, its number of copies *K*, the lower bound *lo* of the number *n* of
/// copies that run (*K* for a fixed count, else the lower bound of the range of the count variable, 0 if negative),
/// and the count variable, if the count is one.
#[derive(Clone, Debug)]
pub(crate) struct Multi {
    pub order: Order,
    pub copies: u32,
    pub lo: u32,
    pub var: Option<DataDecl>,
}

impl Multi {
    /// The values that `count` takes while some copy runs: *n* from the larger of 1 and *lo* to *K* (TRANS-030).
    pub(crate) fn running(&self) -> (i64, i64) {
        (i64::from(self.lo.max(1)), i64::from(self.copies))
    }
}

/// The multi-instance node that `n` is, if it has `multi` and a count that is a number from 1 to [`MAX_COPIES`], or
/// a variable of `data` that is an `int` with a range marked `control` whose upper bound lies from 1 to
/// [`MAX_COPIES`] (LANG-019). `data` is the data that the node sees outside its own body; a node in the body of
/// another one takes no `index` or `count` as its count (`E-MULTI-UNBOUNDED`), so that is the declared data of the
/// process.
pub(crate) fn multi(n: &Node, data: &[DataDecl]) -> Option<Multi> {
    let order = match n.words("multi") {
        [w] if w == "parallel" => Order::Parallel,
        [w] if w == "sequential" => Order::Sequential,
        _ => return None,
    };
    let [count] = n.words("count") else {
        return None;
    };
    let (copies, lo, var) = if count.bytes().all(|b| b.is_ascii_digit()) {
        let k: u32 = count.parse().ok()?;
        (k, k, None)
    } else {
        let d = declared_in(data, count)?;
        let (Type::Int(Some((lo, hi))), true) = (&d.ty, d.control) else {
            return None;
        };
        if lo > hi {
            return None;
        }
        let k = u32::try_from(*hi).ok()?;
        let lo = u32::try_from((*lo).max(0)).ok()?;
        (k, lo, Some(d.clone()))
    };
    (1..=MAX_COPIES).contains(&copies).then_some(Multi {
        order,
        copies,
        lo,
        var,
    })
}

/// The body variables of a multi-instance node `n` (DATA-008): the `out` variables of a task or a call activity, and
/// for a sub-process those named in the `out` lists of the nodes of its block at any depth, except inside a nested
/// multi-instance node, whose copies write their own. `index` and `count` are left out; inside the body they name the
/// copy (LANG-019).
pub(crate) fn body_vars(n: &Node) -> BTreeSet<String> {
    fn walk(n: &Node, out: &mut BTreeSet<String>) {
        out.extend(n.words("out").iter().cloned());
        if let Some(b) = &n.block {
            for m in b.nodes.iter().filter(|m| m.attr("multi").is_none()) {
                walk(m, out);
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(n, &mut out);
    out.remove("index");
    out.remove("count");
    out
}

/// The variables of the copies of the multi-instance nodes of process `p`, nested ones too, with their declarations
/// (DATA-008): `m.count`, an `int` with the range *K*..*K* that is control data, and for every copy *k* `m.k.index`,
/// an `int` with the range *k*..*k*, and `m.k.v` like `v` for every declared body variable `v`. The variables of a
/// node in the body of a sub-process are named under its copy (`m.2.n.3.v`).
pub(crate) fn copy_vars(p: &Process) -> Vec<DataDecl> {
    let mut out = Vec::new();
    block_copy_vars(&p.body, &p.data, "", &mut out);
    out
}

fn block_copy_vars(b: &Block, data: &[DataDecl], prefix: &str, out: &mut Vec<DataDecl>) {
    for n in &b.nodes {
        node_copy_vars(n, data, prefix, out);
    }
}

/// The variables of the copies of node `n` and of the nodes inside it, named under `prefix`.
pub(crate) fn node_copy_vars(n: &Node, data: &[DataDecl], prefix: &str, out: &mut Vec<DataDecl>) {
    let Some(m) = multi(n, data) else {
        if let Some(b) = &n.block {
            block_copy_vars(b, data, prefix, out);
        }
        return;
    };
    let decl = |name: String, ty: Type, control: bool| DataDecl {
        name,
        ty,
        control,
        correlation: false,
        line: n.line,
    };
    let k_max = i64::from(m.copies);
    // `m.count` has the type and range of the count variable, *K*..*K* for a number, and is control data.
    let count = m
        .var
        .as_ref()
        .map_or(Type::Int(Some((k_max, k_max))), |v| v.ty.clone());
    out.push(decl(format!("{prefix}{}.count", n.id), count, true));
    let body = body_vars(n);
    for k in 1..=m.copies {
        let copy = format!("{prefix}{}.{k}.", n.id);
        let k = i64::from(k);
        out.push(decl(format!("{copy}index"), Type::Int(Some((k, k))), false));
        for v in &body {
            if let Some(d) = declared_in(data, v) {
                out.push(decl(format!("{copy}{v}"), d.ty.clone(), d.control));
            }
        }
        if let Some(b) = &n.block {
            block_copy_vars(b, data, &copy, out);
        }
    }
}

fn declared_in<'d>(data: &'d [DataDecl], name: &str) -> Option<&'d DataDecl> {
    data.iter().find(|d| d.name == name)
}

/// The data that conditions and variable lists see in a block: inside the body of multi-instance node `inner` (the
/// innermost one, if any), `index` and `count` of its copy and the variables of copies nested in it under their names
/// relative to the copy; then the declared data of `p`, and the variables of all copies under their full names.
pub(crate) fn view(p: &Process, inner: Option<&Node>) -> Vec<DataDecl> {
    let mut out = inner.map(|m| implicit(p, m)).unwrap_or_default();
    out.extend(p.data.iter().cloned());
    out.extend(copy_vars(p));
    out
}

/// What the body of multi-instance node `m` of process `p` sees besides the data of the process: `index` and `count`
/// first, then the variables of the copies nested in the body under their names relative to the copy.
pub(crate) fn implicit(p: &Process, m: &Node) -> Vec<DataDecl> {
    let mut out = Vec::new();
    let implicit = |name: &str, ty: Type, control: bool| DataDecl {
        name: name.to_string(),
        ty,
        control,
        correlation: false,
        line: m.line,
    };
    // `count` takes the values of *n* for which some copy runs; without a count of a form LANG-019 allows (reported by
    // the checks of the node), `index` and `count` are plain ints.
    let (index, count) = match multi(m, &p.data) {
        Some(spec) => (
            Type::Int(Some((1, i64::from(spec.copies)))),
            Type::Int(Some(spec.running())),
        ),
        None => (Type::Int(None), Type::Int(None)),
    };
    let fixed = matches!(count, Type::Int(Some(_)));
    out.push(implicit("index", index, false));
    out.push(implicit("count", count, fixed));
    if let Some(b) = &m.block {
        block_copy_vars(b, &p.data, "", &mut out);
    }
    out
}

/// Every node of process `p` that lies in the body of a multi-instance node, with the innermost such node; the node
/// itself counts as its own body.
pub(crate) fn bodies(p: &Process) -> Vec<(&Node, &Node)> {
    fn walk<'p>(b: &'p Block, inner: Option<&'p Node>, out: &mut Vec<(&'p Node, &'p Node)>) {
        for n in &b.nodes {
            let here = if n.attr("multi").is_some() {
                Some(n)
            } else {
                inner
            };
            if let Some(m) = here {
                out.push((n, m));
            }
            if let Some(inner) = &n.block {
                walk(inner, here, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&p.body, None, &mut out);
    out
}

/// Every node of process `p` with the innermost multi-instance node whose body it lies in, other than itself.
pub(crate) fn enclosing(p: &Process) -> Vec<(&Node, Option<&Node>)> {
    fn walk<'p>(
        b: &'p Block,
        inner: Option<&'p Node>,
        out: &mut Vec<(&'p Node, Option<&'p Node>)>,
    ) {
        for n in &b.nodes {
            out.push((n, inner));
            if let Some(block) = &n.block {
                let here = if n.attr("multi").is_some() {
                    Some(n)
                } else {
                    inner
                };
                walk(block, here, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&p.body, None, &mut out);
    out
}

/// Whether node `n` waits for a message: a message catch, a `receive` task, a message boundary event or the message
/// start of an event sub-process.
fn waits_for_message(n: &Node) -> bool {
    let message = matches!(n.event, Some(Event::Message(_)));
    match n.kind {
        Kind::Catch | Kind::Receive | Kind::Boundary => message,
        Kind::EventSubprocess => n.block.as_ref().is_some_and(|b| {
            b.nodes
                .iter()
                .any(|s| s.kind == Kind::Start && matches!(s.event, Some(Event::Message(_))))
        }),
        _ => false,
    }
}

impl Checker<'_> {
    /// The attributes of a multi-instance node `n` (LANG-019); nothing for a node without `multi`, `count` and `over`.
    pub(super) fn multi_node(&mut self, p: &Process, n: &Node) {
        if n.attr("over").is_some() {
            self.not_yet(p, n.line, "Multi-instance over a list (`over`)");
            return;
        }
        let (has_multi, has_count) = (n.attr("multi").is_some(), n.attr("count").is_some());
        if !has_multi && !has_count {
            return;
        }
        if has_multi != has_count {
            let hint = "Write for example `[multi=parallel count=3]`.";
            self.report(
                p,
                n.line,
                Code::Attr,
                "The attributes `multi` and `count` go together.",
                hint,
            );
        }
        let body = (n.kind.is_handler_task()
            && !(n.kind == Kind::Send && matches!(n.event, Some(Event::Message(_)))))
            || matches!(n.kind, Kind::Call | Kind::Subprocess);
        // A kind that takes no `multi` at all is reported with the attributes.
        if !body && super::allowed(n.kind, &n.event).contains(&"multi") {
            let message = format!(
                "A `{}` node cannot be the body of a multi-instance node.",
                n.kind.keyword()
            );
            let hint = "Run a task with a handler, a call activity or a sub-process once per copy.";
            self.report(p, n.line, Code::Attr, message, hint);
        }
        if n.attr("loop").is_some() {
            let hint = "Use either `loop` or `multi`; a sub-process can hold a loop inside a multi-instance node.";
            self.report(
                p,
                n.line,
                Code::Attr,
                "A node cannot have both `loop` and `multi`.",
                hint,
            );
        }
        if let Some(Value::Words(w)) = n.attr("count")
            && let [count] = w.as_slice()
        {
            if count.bytes().all(|b| b.is_ascii_digit()) {
                if count.parse::<u32>().is_ok_and(|k| k > MAX_COPIES) {
                    let message = format!(
                        "`{}` has {count} copies, more than the {MAX_COPIES} that the translation builds.",
                        n.id
                    );
                    let hint =
                        "Use at most 16 copies; a larger number needs instances of their own.";
                    self.report(p, n.line, Code::MultiSize, message, hint);
                }
            } else if crate::parse::is_id(count) {
                self.count_variable(p, n, count);
            }
        }
        if body && has_multi && self.holds(n, &waits_for_message, &mut HashSet::new()) {
            self.not_yet(p, n.line, "A multi-instance body that waits for a message");
        }
    }

    /// The count variable `v` of multi-instance node `n` (LANG-019): a declared `int` with a range marked `control`
    /// (`E-DATA-UNKNOWN`, `E-MULTI-UNBOUNDED`), whose upper bound *K* lies from 1 to [`MAX_COPIES`] (`E-MULTI-SIZE`).
    /// In the body of another multi-instance node, `index` and `count` are those of its copy and no count: `index`
    /// differs from copy to copy, and the translation would build the inner node from a range it does not know.
    fn count_variable(&mut self, p: &Process, n: &Node, v: &str) {
        if (v == "index" || v == "count") && self.inner_of(p, n).is_some() {
            let message = format!(
                "`count={v}` of `{}` names the {} of the copy around it, not a declared variable.",
                n.id,
                if v == "index" { "number" } else { "count" }
            );
            let hint = "Give the count as a whole number, or as a declared `control` variable with a range.";
            self.report(p, n.line, Code::MultiUnbounded, message, hint);
            return;
        }
        let Some(d) = declared(p, v) else {
            let message = format!(
                "`{v}` in `count=` of `{}` is not a declared variable.",
                n.id
            );
            let hint = format!("Declare it with `data {v}: int[lo..hi] control`.");
            self.report(p, n.line, Code::DataUnknown, message, hint);
            return;
        };
        match (&d.ty, d.control) {
            (Type::Int(Some((lo, hi))), true) => {
                if lo <= hi && !(1..=i64::from(MAX_COPIES)).contains(hi) {
                    let message = format!(
                        "`{}` builds as many copies as the upper bound {hi} of `{v}`, which is not from 1 to \
                         {MAX_COPIES}.",
                        n.id
                    );
                    let hint = format!(
                        "Give the count variable a range whose upper bound is from 1 to {MAX_COPIES}."
                    );
                    self.report(p, n.line, Code::MultiSize, message, hint);
                }
            }
            (ty, control) => {
                let message = match ty {
                    Type::Int(Some(_)) if !control => format!(
                        "The count `{v}` of `{}` is not marked `control`, so the model check could not follow \
                         the number of copies.",
                        n.id
                    ),
                    _ => format!(
                        "The count `{v}` of `{}` is {ty}, not an int with a range, so the number of copies has \
                         no bound.",
                        n.id
                    ),
                };
                let hint = format!(
                    "Declare the count as an int with a range marked control, for example `data {v}: int[1..5] \
                     control`; the upper bound is the number of copies the translation builds."
                );
                self.report(p, n.line, Code::MultiUnbounded, message, hint);
            }
        }
    }

    /// The multi-instance nodes of process `q`, the body of the copies of node `body`, whose count is `index` or `count`
    /// shared with the copy (LANG-019, `E-MULTI-UNBOUNDED`); those in a body of `q` itself are reported by
    /// [`Checker::count_variable`]. A process that is the body of several nodes is reported once.
    fn shared_counts(&mut self, q: &Process, body: &str) {
        for (k, around) in enclosing(q) {
            let ([v], None) = (k.words("count"), around) else {
                continue;
            };
            if k.attr("multi").is_none() || (v != "index" && v != "count") {
                continue;
            }
            let message = format!(
                "`count={v}` of `{}` names the {} of a copy of `{body}`, which process `{}` is the body of.",
                k.id,
                if v == "index" { "number" } else { "count" },
                q.id
            );
            let hint = "Give the count as a whole number, or as a declared `control` variable with a range.";
            let d = crate::diag::Diagnostic {
                code: Code::MultiUnbounded,
                file: q.file.clone(),
                line: k.line,
                message,
                hint: hint.to_string(),
            };
            if !self
                .diagnostics
                .iter()
                .any(|e| e.file == d.file && e.line == d.line && e.code == d.code)
            {
                self.diagnostics.push(d);
            }
        }
    }

    /// The multi-instance node whose body node `n` of process `p` lies in, other than `n` itself.
    fn inner_of<'p>(&self, p: &'p Process, n: &Node) -> Option<&'p Node> {
        enclosing(p).into_iter().find(|(m, _)| m.id == n.id)?.1
    }

    /// The calls in the bodies of multi-instance nodes (LANG-019, DATA-008): `index` and `count` that a call gets as
    /// `in`, and for a call that is the body those it declares, are the copy's, so the called process declares them as
    /// an `int` whose range holds every value they take while a copy runs (1 to *K*, and *n* from the larger of 1 and
    /// *lo* to *K*), `E-CALL-DATA`.
    pub(super) fn body_calls(&mut self, p: &Process) {
        for (n, m) in bodies(p) {
            let (Kind::Call, [target], Some(spec)) =
                (n.kind, n.words("process"), multi(m, &p.data))
            else {
                continue;
            };
            let Some(&q) = self.by_id.get(target.as_str()) else {
                continue;
            };
            // A called body shares `index` and `count` with the copy, so nothing in it writes them (DATA-008).
            if n.id == m.id {
                let mut writers: Vec<&Node> = super::nodes_of(&q.body)
                    .into_iter()
                    .filter(|w| w.words("out").iter().any(|v| v == "index" || v == "count"))
                    .collect();
                writers.dedup_by(|a, b| a.id == b.id);
                for w in writers {
                    let message = format!(
                        "`{}` in process `{target}` writes `index` or `count`, which `{}` shares with its copies.",
                        w.id, n.id
                    );
                    let hint = "The copy gives `index` and `count`; write the result into another variable.";
                    self.report(p, n.line, Code::Attr, message, hint);
                }
            }
            // A called body shares `index` and `count` with the copy (DATA-008), so they are no count there either.
            if n.id == m.id {
                self.shared_counts(q, &n.id);
            }
            let k_max = i64::from(spec.copies);
            let (n_lo, _) = spec.running();
            for (name, lo, hi) in [("index", 1, k_max), ("count", n_lo, k_max)] {
                let given = n.words("in").iter().any(|v| v == name);
                let shared = n.id == m.id;
                let message = match declared(q, name) {
                    None if given => format!(
                        "`{name}` in `in=` of `{}` is not declared in process `{target}`.",
                        n.id
                    ),
                    Some(d) if given || shared => match d.ty {
                        Type::Int(None) => continue,
                        Type::Int(Some((a, b))) if a <= lo && hi <= b => continue,
                        ref ty => format!(
                            "`{name}` is {ty} in process `{target}`, but in `{}` it is an int from {lo} to {hi}.",
                            n.id
                        ),
                    },
                    _ => continue,
                };
                let hint = "Inside a multi-instance node, `index` and `count` are those of the copy; declare them in \
                            the called process as an int whose range holds their values.";
                self.report(p, n.line, Code::CallData, message, hint);
            }
        }
    }

    /// Inside the body of a multi-instance node, `index` and `count` are read only (DATA-008): no `out` names them.
    pub(super) fn copy_writes(&mut self, p: &Process) {
        for (n, m) in bodies(p) {
            for v in n.words("out") {
                if v == "index" || v == "count" {
                    let message = format!(
                        "`{}` writes `{v}`, which in the body of `{}` is the {} of the copy.",
                        n.id,
                        m.id,
                        if v == "index" { "number" } else { "count" }
                    );
                    let hint = "`index` and `count` are given by the copy; write the result into another variable.";
                    self.report(p, n.line, Code::Attr, message, hint);
                }
            }
        }
    }

    /// `E-MULTI-OUT` (LANG-019, DATA-008): a plain read of a body variable where no copy means it and no node outside
    /// a body writes it.
    pub(super) fn multi_out(&mut self, p: &Process) {
        let mut all_body: BTreeSet<String> = BTreeSet::new();
        let mut reads: Vec<Read> = Vec::new();
        let mut writes: HashSet<String> = HashSet::new();
        walk(
            p,
            &p.body,
            &mut Vec::new(),
            &mut all_body,
            &mut reads,
            &mut writes,
        );
        // The multi-instance nodes whose copies write each body variable, in file order.
        let mut owners: Vec<(&str, BTreeSet<String>)> = Vec::new();
        for (n, m) in bodies(p) {
            if n.id == m.id {
                owners.push((m.id.as_str(), body_vars(m)));
            }
        }
        let mut reported = HashSet::new();
        for Read {
            var: v,
            line,
            count,
        } in reads
        {
            if all_body.contains(&v) && !writes.contains(&v) && reported.insert((v.clone(), line)) {
                let ids: Vec<&str> = owners
                    .iter()
                    .filter(|(_, body)| body.contains(&v))
                    .map(|&(id, _)| id)
                    .collect();
                let message = format!(
                    "`{v}` is read here, but only the copies of `{}` write it, each under its own name.",
                    ids.join("`, `")
                );
                let hint = if count {
                    format!(
                        "The split reads the count `{v}` before any copy runs; take a variable that is set before \
                         the node starts."
                    )
                } else {
                    format!(
                        "Read the variable of one copy, for example `{}.1.{v}`, or write `{v}` outside the \
                         multi-instance node.",
                        ids.first().copied().unwrap_or("m")
                    )
                };
                self.report(p, line, Code::MultiOut, message, hint);
            }
        }
    }
}

/// A plain read of variable `var` at `line`; `count` if it is the count that the split of a node reads.
struct Read {
    var: String,
    line: u32,
    count: bool,
}

impl Read {
    fn new(var: &str, line: u32, count: bool) -> Read {
        Read {
            var: var.to_string(),
            line,
            count,
        }
    }
}

/// Collects the body variables of all multi-instance nodes, the plain reads (variable and line) and the plain writes of
/// block `b`, with `layers` the body variables of the copies around it, innermost last.
fn walk(
    p: &Process,
    b: &Block,
    layers: &mut Vec<BTreeSet<String>>,
    all_body: &mut BTreeSet<String>,
    reads: &mut Vec<Read>,
    writes: &mut HashSet<String>,
) {
    let plain = |layers: &[BTreeSet<String>], v: &str| {
        !(layers.iter().any(|l| l.contains(v))
            || (!layers.is_empty() && (v == "index" || v == "count")))
    };
    for e in &b.edges {
        if let Cond::When(c) = &e.cond {
            for v in expr::variables(c, &p.data) {
                if plain(layers, v) {
                    reads.push(Read::new(v, e.line, false));
                }
            }
        }
    }
    for n in &b.nodes {
        let own = n.attr("multi").is_some();
        // The split reads the count variable outside the body of its own node (TRANS-030).
        if let [count] = n.words("count")
            && own
            && !count.bytes().all(|b| b.is_ascii_digit())
            && plain(layers, count)
        {
            reads.push(Read::new(count, n.line, true));
        }
        if own {
            let body = body_vars(n);
            all_body.extend(body.iter().cloned());
            layers.push(body);
        }
        for key in ["in", "key"] {
            for v in n.words(key) {
                if plain(layers, v) {
                    reads.push(Read::new(v, n.line, false));
                }
            }
        }
        if let Some(Value::Expr(c)) = n.attr("while") {
            for v in expr::variables(c, &p.data) {
                if plain(layers, v) {
                    reads.push(Read::new(v, n.line, false));
                }
            }
        }
        for v in n.words("out") {
            if plain(layers, v) {
                writes.insert(v.clone());
            }
        }
        if let Some(inner) = &n.block {
            walk(p, inner, layers, all_body, reads, writes);
        }
        if own {
            layers.pop();
        }
    }
}
