//! Instance data (DATA-001 to DATA-004): the named, typed variables of a process instance, the schema that a net
//! version declares for them, and the errors of the check that every write passes.
//!
//! The net core does not see instance data. The store keeps them, writes them in the transaction of a firing or of an
//! accepted effect result, and records the written values in the journal. Like the net, the schema is not kept by the
//! store: the caller passes it to every write that needs it.

use std::collections::BTreeMap;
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

/// Values by variable name: the instance data of an instance (only its set variables), the writes of a firing, or the
/// values of an effect result.
pub type Data = BTreeMap<String, Value>;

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

/// What a net version declares about the instance data of its instances: the variables with their types (DATA-001),
/// and the limits of a write (DATA-002).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DataSchema {
    pub variables: BTreeMap<String, Type>,
    pub limits: Limits,
}

impl DataSchema {
    /// A schema with the default limits.
    pub fn new(variables: impl IntoIterator<Item = (String, Type)>) -> DataSchema {
        DataSchema {
            variables: variables.into_iter().collect(),
            limits: Limits::default(),
        }
    }
}

/// Why a write of instance data fails the check of DATA-002 (or, for an effect result, of FIRE-011). The check goes
/// through the written values in name order and reports the first failure; the limit of the instance comes last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataError {
    /// An effect result names a variable that is not one of the result variables of its request. FIRE-011
    NotResult(String),
    /// The schema does not declare the variable.
    Undeclared(String),
    /// The value does not have the declared type.
    WrongType(String),
    /// The value is larger than the limit of one value.
    TooLarge(String),
    /// After the write, the values of the instance are larger in sum than the limit of an instance.
    InstanceTooLarge,
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataError::NotResult(n) => write!(f, "{n:?} is not a result variable of the request"),
            DataError::Undeclared(n) => write!(f, "variable {n:?} is not declared"),
            DataError::WrongType(n) => {
                write!(f, "the value of {n:?} does not have the declared type")
            }
            DataError::TooLarge(n) => write!(f, "the value of {n:?} is above the limit of a value"),
            DataError::InstanceTooLarge => {
                write!(f, "the instance data are above the limit of an instance")
            }
        }
    }
}

impl std::error::Error for DataError {}
