//! Instance data (DATA-001 to DATA-004): the named, typed variables of a process instance, the schema that a net
//! version declares for them, with their domains, the writes of a firing (unset writes included), and the errors of
//! the check that every write passes.
//!
//! The net core does not see instance data. The store keeps them, writes them in the transaction of a creation (the
//! start data), a firing or an accepted effect result, and records the written values with the instance or in the
//! journal. The schema is part of the description of the instance's process version, which the store keeps with the
//! net (STORE-013).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The type of a variable (DATA-001).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Bool,
    /// A 64-bit signed integer.
    Int,
    /// UTF-8 text.
    Text,
    /// Bytes, opaque to the engine; structured values are stored by the application as bytes.
    Bytes,
}

/// The value of a variable.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
    Bytes(Vec<u8>),
}

impl Value {
    pub fn ty(&self) -> Type {
        match self {
            Value::Bool(_) => Type::Bool,
            Value::Int(_) => Type::Int,
            Value::Text(_) => Type::Text,
            Value::Bytes(_) => Type::Bytes,
        }
    }

    /// The size of the value in bytes, as the limits of DATA-002 count it: 1 for a `bool`, 8 for an `int`, and the
    /// length in bytes of a `text` (in UTF-8) or of `bytes`.
    pub fn size(&self) -> usize {
        match self {
            Value::Bool(_) => 1,
            Value::Int(_) => 8,
            Value::Text(t) => t.len(),
            Value::Bytes(b) => b.len(),
        }
    }
}

/// Values by variable name: the instance data of an instance (only its set variables) or the values of an effect
/// result.
pub type Data = BTreeMap<String, Value>;

/// The writes of a firing by variable name: a value, or `None` for an unset write, which makes the variable unset
/// again (DATA-001, DATA-003).
pub type Writes = BTreeMap<String, Option<Value>>;

/// Applies `writes` to `data`: a value sets its variable, an unset write removes it.
pub fn apply_writes(data: &mut Data, writes: &Writes) {
    for (name, value) in writes {
        match value {
            Some(v) => data.insert(name.clone(), v.clone()),
            None => data.remove(name),
        };
    }
}

/// The values that `writes` set, without the unset writes.
pub fn set_values(writes: &Writes) -> Data {
    writes
        .iter()
        .filter_map(|(n, v)| v.as_ref().map(|v| (n.clone(), v.clone())))
        .collect()
}

/// The domain of a variable (DATA-001): every value of its type, a range of an `int` with both bounds included, or a
/// finite set of allowed values of a `text` (an `enum` of the notation).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Domain {
    #[default]
    Any,
    Range {
        lo: i64,
        hi: i64,
    },
    Values(BTreeSet<String>),
}

/// A declared variable (DATA-001): its type, its domain and whether it is a control variable, which has a finite
/// domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub ty: Type,
    pub domain: Domain,
    pub control: bool,
}

impl Variable {
    /// A variable of type `ty` with every value of its type, not marked `control`.
    pub fn new(ty: Type) -> Variable {
        Variable {
            ty,
            domain: Domain::Any,
            control: false,
        }
    }

    /// An `int` variable with the range `lo..hi`, both included.
    pub fn range(lo: i64, hi: i64) -> Variable {
        Variable {
            ty: Type::Int,
            domain: Domain::Range { lo, hi },
            control: false,
        }
    }

    /// A `text` variable with the allowed values `values` (an `enum`).
    pub fn values<S: Into<String>>(values: impl IntoIterator<Item = S>) -> Variable {
        Variable {
            ty: Type::Text,
            domain: Domain::Values(values.into_iter().map(Into::into).collect()),
            control: false,
        }
    }

    /// The same variable, marked `control`.
    pub fn control(self) -> Variable {
        Variable {
            control: true,
            ..self
        }
    }

    /// Whether the domain of the variable contains `value`, which has the declared type. A domain that does not fit
    /// the type (a range of a `text`) contains no value; `DataSchema::validate` reports it.
    pub fn contains(&self, value: &Value) -> bool {
        match (&self.domain, value) {
            (Domain::Any, _) => true,
            (Domain::Range { lo, hi }, Value::Int(i)) => lo <= i && i <= hi,
            (Domain::Values(allowed), Value::Text(t)) => allowed.contains(t),
            _ => false,
        }
    }

    /// Whether the variable has a finite domain, as a control variable must: a `bool`, an `int` with a range or a
    /// `text` with allowed values.
    pub fn is_finite(&self) -> bool {
        matches!(
            (self.ty, &self.domain),
            (Type::Bool, Domain::Any)
                | (Type::Int, Domain::Range { .. })
                | (Type::Text, Domain::Values(_))
        )
    }
}

impl From<Type> for Variable {
    fn from(ty: Type) -> Variable {
        Variable::new(ty)
    }
}

/// The limits of DATA-002, in bytes as `Value::size` counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest size of one value; 64 KiB by default.
    pub value: usize,
    /// The largest sum of the sizes of the values of one instance; 1 MiB by default.
    pub instance: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            value: 64 * 1024,
            instance: 1024 * 1024,
        }
    }
}

/// What a net version declares about the instance data of its instances: the variables with their types and domains
/// (DATA-001), and the limits of a write (DATA-002).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DataSchema {
    pub variables: BTreeMap<String, Variable>,
    pub limits: Limits,
}

impl DataSchema {
    /// A schema with the default limits; a variable is given as a `Type` (every value of the type) or a `Variable`.
    pub fn new<V: Into<Variable>>(variables: impl IntoIterator<Item = (String, V)>) -> DataSchema {
        DataSchema {
            variables: variables.into_iter().map(|(n, v)| (n, v.into())).collect(),
            limits: Limits::default(),
        }
    }

    /// The declared variable `name`.
    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.variables.get(name)
    }

    /// The type of the declared variable `name`.
    pub fn type_of(&self, name: &str) -> Option<Type> {
        self.variables.get(name).map(|v| v.ty)
    }

    /// Checks that every domain fits its type and is not empty (a range with `lo <= hi`, at least one allowed value),
    /// and that every control variable has a finite domain (DATA-001). Returns the first variable that does not, in
    /// name order.
    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in &self.variables {
            let fits = match (&v.domain, v.ty) {
                (Domain::Any, _) => true,
                (Domain::Range { lo, hi }, Type::Int) => lo <= hi,
                (Domain::Values(values), Type::Text) => !values.is_empty(),
                _ => false,
            };
            if !fits {
                return Err(format!("the domain of {name:?} does not fit its type"));
            }
            if v.control && !v.is_finite() {
                return Err(format!(
                    "the control variable {name:?} has no finite domain"
                ));
            }
        }
        Ok(())
    }
}

/// Why a write of instance data fails the check of DATA-002 (or, for an effect result, of FIRE-011). The check goes
/// through the written values in name order and reports the first failure: per value the result variable, the
/// declaration, the type, the domain and the size of a value, in this order; an unset write checks only the
/// declaration. The limit of the instance comes last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataError {
    /// An effect result names a variable that is not one of the result variables of its request. FIRE-011
    NotResult(String),
    /// A message names a variable that its message name does not write. DATA-007
    NotMessage(String),
    /// The schema does not declare the variable.
    Undeclared(String),
    /// The value does not have the declared type.
    WrongType(String),
    /// The value lies outside the declared domain.
    OutOfDomain(String),
    /// The value is larger than the limit of one value.
    TooLarge(String),
    /// After the write, the values of the instance are larger in sum than the limit of an instance.
    InstanceTooLarge,
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataError::NotResult(n) => write!(f, "{n:?} is not a result variable of the request"),
            DataError::NotMessage(n) => write!(f, "{n:?} is not a variable of the message name"),
            DataError::Undeclared(n) => write!(f, "variable {n:?} is not declared"),
            DataError::WrongType(n) => {
                write!(f, "the value of {n:?} does not have the declared type")
            }
            DataError::OutOfDomain(n) => {
                write!(f, "the value of {n:?} lies outside the declared domain")
            }
            DataError::TooLarge(n) => write!(f, "the value of {n:?} is above the limit of a value"),
            DataError::InstanceTooLarge => {
                write!(f, "the instance data are above the limit of an instance")
            }
        }
    }
}

impl std::error::Error for DataError {}
