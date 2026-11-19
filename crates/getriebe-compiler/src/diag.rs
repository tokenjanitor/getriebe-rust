//! Diagnostics (LANG-007): every diagnostic has a stable code, the file and line, a plain sentence and a hint. The
//! codes are listed in `docs/spec/notation.md`.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    Syntax,
    NodeUnknown,
    EdgeCond,
    GwMixed,
    XorNoDefault,
    OrCycle,
    OrWide,
    OrBlock,
    FlowCrossScope,
    EventGwTarget,
    CallCycle,
    CallMissing,
    CallData,
    IdDup,
    ExprType,
    DataUnknown,
    DataType,
    MsgOut,
    Attr,
    Duration,
    StartMissing,
    StartMany,
    NotYet,
    BlockSplit,
    EventGwParallel,
    FlowDangling,
    FlowStartEnd,
    FlowOrphan,
    LoopOut,
    CorrType,
    CorrMany,
    CorrWrite,
    CorrMissing,
    MsgTarget,
    MsgKey,
    MsgData,
    BoundaryHost,
    ErrorAmbiguous,
    ErrorNocatch,
    HostParallel,
    NonintBranch,
    JoinWait,
    JoinBlock,
    JoinCycle,
    MultiOut,
    MultiSize,
    MultiUnbounded,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Syntax => "E-SYNTAX",
            Code::NodeUnknown => "E-NODE-UNKNOWN",
            Code::EdgeCond => "E-EDGE-COND",
            Code::GwMixed => "E-GW-MIXED",
            Code::XorNoDefault => "E-XOR-NODEFAULT",
            Code::OrCycle => "E-OR-CYCLE",
            Code::OrWide => "E-OR-WIDE",
            Code::OrBlock => "E-OR-BLOCK",
            Code::FlowCrossScope => "E-FLOW-CROSS-SCOPE",
            Code::EventGwTarget => "E-EVENTGW-TARGET",
            Code::CallCycle => "E-CALL-CYCLE",
            Code::CallMissing => "E-CALL-MISSING",
            Code::CallData => "E-CALL-DATA",
            Code::IdDup => "E-ID-DUP",
            Code::ExprType => "E-EXPR-TYPE",
            Code::DataUnknown => "E-DATA-UNKNOWN",
            Code::DataType => "E-DATA-TYPE",
            Code::MsgOut => "E-MSG-OUT",
            Code::Attr => "E-ATTR",
            Code::Duration => "E-DURATION",
            Code::StartMissing => "E-START-MISSING",
            Code::StartMany => "E-START-MANY",
            Code::NotYet => "E-NOT-YET",
            Code::BlockSplit => "E-BLOCK-SPLIT",
            Code::EventGwParallel => "E-EVENTGW-PARALLEL",
            Code::FlowDangling => "E-FLOW-DANGLING",
            Code::FlowStartEnd => "E-FLOW-START-END",
            Code::FlowOrphan => "E-FLOW-ORPHAN",
            Code::LoopOut => "E-LOOP-OUT",
            Code::CorrType => "E-CORR-TYPE",
            Code::CorrMany => "E-CORR-MANY",
            Code::CorrWrite => "E-CORR-WRITE",
            Code::CorrMissing => "E-CORR-MISSING",
            Code::MsgTarget => "E-MSG-TARGET",
            Code::MsgKey => "E-MSG-KEY",
            Code::MsgData => "E-MSG-DATA",
            Code::BoundaryHost => "E-BOUNDARY-HOST",
            Code::ErrorAmbiguous => "E-ERROR-AMBIGUOUS",
            Code::ErrorNocatch => "E-ERROR-NOCATCH",
            Code::HostParallel => "E-HOST-PARALLEL",
            Code::NonintBranch => "E-NONINT-BRANCH",
            Code::JoinWait => "E-JOIN-WAIT",
            Code::JoinBlock => "E-JOIN-BLOCK",
            Code::JoinCycle => "E-JOIN-CYCLE",
            Code::MultiOut => "E-MULTI-OUT",
            Code::MultiSize => "E-MULTI-SIZE",
            Code::MultiUnbounded => "E-MULTI-UNBOUNDED",
        }
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: Code,
    pub file: String,
    pub line: u32,
    /// A plain sentence that says what is wrong.
    pub message: String,
    /// What to do about it.
    pub hint: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}: {}: {}\n  hint: {}",
            self.file, self.line, self.code, self.message, self.hint
        )
    }
}
