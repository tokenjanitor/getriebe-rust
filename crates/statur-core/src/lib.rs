//! Net core of Statur: places, transitions, markings, enabling, firing and journal replay.
//!
//! The crate is pure and synchronous: no I/O, no `async`, no clocks. Its functions carry Verus contracts that are
//! proven by `scripts/verify.sh` and erased by a normal `cargo build` (see `docs/adr/0005-verification-approach.md`).
//!
//! The crate holds only a scaffold so far; the net core follows with the first milestone of `docs/roadmap.md`.

use vstd::prelude::*;

verus! {

/// Adds two token counts, or returns `None` if the sum does not fit.
///
/// Scaffold: gives the verification pipeline a contract to check until the net core replaces it.
pub fn checked_add(a: u64, b: u64) -> (r: Option<u64>)
    ensures
        r matches Some(s) ==> s == a + b,
        r is None ==> a + b > u64::MAX,
{
    a.checked_add(b)
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_add_reports_overflow() {
        assert_eq!(checked_add(2, 3), Some(5));
        assert_eq!(checked_add(u64::MAX, 1), None);
    }
}
