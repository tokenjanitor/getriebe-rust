# Examples

Example process models live here as files in the text notation (see [the notation spec](../docs/spec/notation.md)).
They are compiled, and verified where possible, in CI. The documentation shows excerpts of these files and diagrams
generated from them. A few reference models in BPMN 2.0 XML check conformance.

The introductory examples in `intro/` pass the checks of the compiler (`staturc check examples/intro/*.statur`,
and a test in every gate); they cannot run yet, since the translation into nets is still missing.

Planned: three small introductory examples (approval, parallel work, waiting) and four main examples (crash and
recovery, timeout and cancel, multi-instance approval, a flawed model), all in an order-handling setting.
