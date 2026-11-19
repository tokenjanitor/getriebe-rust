//! Three-valued evaluation of guards and data functions on the abstract data of the model check (SOUND-004).
//!
//! There is no second evaluator. Whatever reads control variables only is evaluated by the evaluator of the store
//! (`Expr::eval`, the one the stepper and the shell use); a comparison that reads a variable that is not a control
//! variable is *unknown*; `and`, `or` and `not` combine the three values as Kleene's strong logic does. As in the
//! store, `and` and `or` evaluate both sides, and an expression that reads an unset control variable fails with the
//! same error (DATA-005, DATA-006), which the caller takes as "not enabled" like the stepper does (EXEC-003). The
//! control variables of the notation are exact here (LANG-002).

use getriebe_store::expr::{Assignment, EvalError, Expr, Op};
use getriebe_store::{Data, DataSchema, Value};
use std::collections::BTreeMap;

/// A truth value of the abstraction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tri {
    True,
    False,
    /// Reads a variable that the abstraction does not keep; either outcome is possible.
    Unknown,
}

impl Tri {
    fn from_bool(b: bool) -> Tri {
        if b { Tri::True } else { Tri::False }
    }

    fn not(self) -> Tri {
        match self {
            Tri::True => Tri::False,
            Tri::False => Tri::True,
            Tri::Unknown => Tri::Unknown,
        }
    }

    fn and(self, other: Tri) -> Tri {
        match (self, other) {
            (Tri::False, _) | (_, Tri::False) => Tri::False,
            (Tri::True, Tri::True) => Tri::True,
            _ => Tri::Unknown,
        }
    }

    fn or(self, other: Tri) -> Tri {
        match (self, other) {
            (Tri::True, _) | (_, Tri::True) => Tri::True,
            (Tri::False, Tri::False) => Tri::False,
            _ => Tri::Unknown,
        }
    }

    /// Whether the value allows the transition to fire: true or unknown (SOUND-004).
    pub fn possible(self) -> bool {
        self != Tri::False
    }
}

/// The value of an expression in the abstraction: exact, or not known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    Known(Value),
    Unknown,
}

/// The abstract data of an instance: the schema, to tell the control variables from the others, and the set control
/// variables with their values. Everything else is not kept.
#[derive(Clone, Copy)]
pub struct Abstract<'a> {
    pub schema: &'a DataSchema,
    pub data: &'a Data,
}

impl Abstract<'_> {
    fn is_control(&self, name: &str) -> bool {
        self.schema.variable(name).is_some_and(|v| v.control)
    }

    /// An expression that is not `and`, `or` or `not`: a literal, a variable or a comparison. Fails like the store's
    /// evaluator if it reads an unset control variable; is unknown if it reads a variable that is not a control
    /// variable; otherwise the store's evaluator decides.
    fn leaf(&self, expr: &Expr) -> Result<Val, EvalError> {
        let variables = expr.variables();
        if let Some(unset) = variables
            .iter()
            .find(|v| self.is_control(v) && !self.data.contains_key(**v))
        {
            return Err(EvalError::Unset((*unset).to_string()));
        }
        if variables.iter().any(|v| !self.is_control(v)) {
            return Ok(Val::Unknown);
        }
        expr.eval(self.data).map(Val::Known)
    }

    /// The truth value of a guard.
    pub fn guard(&self, expr: &Expr) -> Result<Tri, EvalError> {
        match expr {
            Expr::Not(e) => Ok(self.guard(e)?.not()),
            Expr::Binary(op @ (Op::And | Op::Or), l, r) => {
                let (l, r) = (self.guard(l)?, self.guard(r)?);
                Ok(if *op == Op::And { l.and(r) } else { l.or(r) })
            }
            _ => match self.leaf(expr)? {
                Val::Known(Value::Bool(b)) => Ok(Tri::from_bool(b)),
                Val::Known(_) => Err(EvalError::IllTyped),
                Val::Unknown => Ok(Tri::Unknown),
            },
        }
    }

    /// Keeps exact leaves for the reference evaluator and replaces discarded boolean leaves with false.
    /// For a guard known true in strong Kleene logic, any choice of the unknown leaves keeps it true.
    /// An open guard instead takes its outcome from the recorded run (SOUND-011).
    pub(crate) fn replay_guard(&self, expr: &Expr) -> Result<Expr, EvalError> {
        Ok(match expr {
            Expr::Not(e) => Expr::Not(Box::new(self.replay_guard(e)?)),
            Expr::Binary(op @ (Op::And | Op::Or), l, r) => Expr::Binary(
                *op,
                Box::new(self.replay_guard(l)?),
                Box::new(self.replay_guard(r)?),
            ),
            _ => match self.leaf(expr)? {
                Val::Unknown => getriebe_store::expr::boolean(false),
                Val::Known(_) => expr.clone(),
            },
        })
    }

    /// The value of an expression.
    pub fn value(&self, expr: &Expr) -> Result<Val, EvalError> {
        match expr {
            Expr::Not(_) | Expr::Binary(Op::And | Op::Or, ..) => Ok(match self.guard(expr)? {
                Tri::True => Val::Known(Value::Bool(true)),
                Tri::False => Val::Known(Value::Bool(false)),
                Tri::Unknown => Val::Unknown,
            }),
            _ => self.leaf(expr),
        }
    }

    /// What a data function writes into control variables (SOUND-004), by variable, in name order: the value, the
    /// absence of a value (an unset write), or `Write::Any` (`Write::AnyOrUnset` for a copy) where the data function
    /// writes from values that are not known. Variables that are not control variables are not kept. Like the store's
    /// evaluator, it evaluates every
    /// expression on the data before the firing, and a later assignment to a variable replaces an earlier one; it
    /// fails where the store's data function would, on an unset control variable.
    pub fn writes(&self, assignments: &[Assignment]) -> Result<BTreeMap<String, Write>, EvalError> {
        let mut out = BTreeMap::new();
        for a in assignments {
            let write = match a {
                Assignment::Set { value, .. } => match self.value(value)? {
                    Val::Known(v) => Write::Known(Some(v)),
                    Val::Unknown => Write::Any,
                },
                Assignment::Copy { source, .. } => {
                    if self.is_control(source) {
                        Write::Known(self.data.get(source).cloned())
                    } else {
                        // The source may be unset, and then the copy unsets the target (DATA-003).
                        Write::AnyOrUnset
                    }
                }
                Assignment::Unset { .. } => Write::Known(None),
            };
            if self.is_control(a.target()) {
                out.insert(a.target().to_string(), write);
            }
        }
        Ok(out)
    }
}

/// A write to a control variable in the abstraction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    /// Sets the variable (`Some`) or unsets it (`None`).
    Known(Option<Value>),
    /// The value is not known: the environment chooses any value of the domain, and each choice is a move.
    Any,
    /// A copy of a variable that is not kept: any value of the domain, or unset if the source is unset.
    AnyOrUnset,
}

#[cfg(test)]
mod tests {
    use super::*;
    use getriebe_store::expr::{and, boolean, eq, gt, int, lt, not, or, text, var};
    use getriebe_store::{Type, Variable};

    fn schema() -> DataSchema {
        DataSchema::new([
            ("large".to_string(), Variable::new(Type::Bool).control()),
            ("level".to_string(), Variable::range(0, 3).control()),
            ("kind".to_string(), Variable::values(["a", "b"]).control()),
            ("total".to_string(), Variable::new(Type::Int)),
        ])
    }

    fn data(pairs: &[(&str, Value)]) -> Data {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.clone()))
            .collect()
    }

    // SOUND-004: three-valued truth tables of `and`, `or` and `not`.
    #[test]
    fn connectives_follow_the_strong_kleene_tables() {
        use Tri::*;
        let all = [True, False, Unknown];
        for a in all {
            for b in all {
                let and = match (a, b) {
                    (False, _) | (_, False) => False,
                    (True, True) => True,
                    _ => Unknown,
                };
                let or = match (a, b) {
                    (True, _) | (_, True) => True,
                    (False, False) => False,
                    _ => Unknown,
                };
                assert_eq!(a.and(b), and, "{a:?} and {b:?}");
                assert_eq!(a.or(b), or, "{a:?} or {b:?}");
            }
        }
        assert_eq!(True.not(), False);
        assert_eq!(False.not(), True);
        assert_eq!(Unknown.not(), Unknown);
    }

    // SOUND-004, DATA-006: a guard over control variables is as exact as the store's evaluator; one that reads another
    // variable is unknown, unless the other operand of `and` or `or` decides it.
    #[test]
    fn guards_are_exact_on_control_data_and_unknown_elsewhere() {
        let s = schema();
        let d = data(&[("large", Value::Bool(true)), ("level", Value::Int(2))]);
        let a = Abstract {
            schema: &s,
            data: &d,
        };
        let over_total = || gt(var("total"), int(10));
        for (e, expected) in [
            (var("large"), Tri::True),
            (not(var("large")), Tri::False),
            (eq(var("level"), int(2)), Tri::True),
            (lt(var("level"), int(2)), Tri::False),
            (over_total(), Tri::Unknown),
            (not(over_total()), Tri::Unknown),
            (and(var("large"), over_total()), Tri::Unknown),
            (and(not(var("large")), over_total()), Tri::False),
            (or(var("large"), over_total()), Tri::True),
            (or(not(var("large")), over_total()), Tri::Unknown),
            (boolean(true), Tri::True),
        ] {
            assert_eq!(a.guard(&e), Ok(expected), "{e}");
            // Where the expression reads control variables only, the evaluator of the store agrees.
            if !e.variables().contains(&"total") {
                assert_eq!(e.holds(&d), Ok(expected == Tri::True), "{e}");
            }
        }
    }

    // DATA-005: reading an unset control variable fails, on either side of `and` and `or`, as in the store; a
    // variable that is not a control variable is never reported unset.
    #[test]
    fn an_unset_control_variable_fails_the_evaluation() {
        let s = schema();
        let d = data(&[("level", Value::Int(1))]);
        let a = Abstract {
            schema: &s,
            data: &d,
        };
        for (e, name) in [
            (var("large"), "large"),
            (and(boolean(false), var("large")), "large"),
            (or(var("large"), boolean(true)), "large"),
            (and(gt(var("total"), int(1)), var("large")), "large"),
            (not(eq(var("kind"), text("a"))), "kind"),
        ] {
            assert_eq!(a.guard(&e), Err(EvalError::Unset(name.to_string())), "{e}");
            assert!(e.holds(&d).is_err(), "{e}");
        }
        assert_eq!(a.guard(&gt(var("total"), int(1))), Ok(Tri::Unknown));
    }

    // SOUND-004: a data function writes known values where it can, `Any` where it reads what is not kept, and keeps
    // only control variables.
    #[test]
    fn data_functions_write_known_or_any_values_to_control_variables() {
        let s = schema();
        let d = data(&[("large", Value::Bool(true)), ("level", Value::Int(2))]);
        let a = Abstract {
            schema: &s,
            data: &d,
        };
        let f = [
            Assignment::set("level", int(3)),
            Assignment::set("large", gt(var("total"), int(10))),
            Assignment::copy("kind", "total"),
            Assignment::set("total", int(1)),
        ];
        let expected: BTreeMap<String, Write> = [
            ("kind", Write::AnyOrUnset),
            ("large", Write::Any),
            ("level", Write::Known(Some(Value::Int(3)))),
        ]
        .into_iter()
        .map(|(n, w)| (n.to_string(), w))
        .collect();
        assert_eq!(a.writes(&f), Ok(expected));
        // A copy of a control variable and an unset write are known; a later write wins.
        let g = [
            Assignment::copy("level", "level"),
            Assignment::set("large", gt(var("total"), int(10))),
            Assignment::unset("large"),
        ];
        let expected: BTreeMap<String, Write> = [
            ("large", Write::Known(None)),
            ("level", Write::Known(Some(Value::Int(2)))),
        ]
        .into_iter()
        .map(|(n, w)| (n.to_string(), w))
        .collect();
        assert_eq!(a.writes(&g), Ok(expected));
        // The data function fails where the store's would: it reads an unset control variable.
        let unset = [Assignment::set("level", eq(var("kind"), text("a")))];
        assert_eq!(a.writes(&unset), Err(EvalError::Unset("kind".to_string())));
    }
}
