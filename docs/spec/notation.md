# Notation

Process models are written in a small text notation: one node per line, edges as arrows, a default flow marked `==>`,
sub-processes as indented blocks. The syntax of all core constructs is still to be designed.

- **LANG-001** The notation compiles to the same internal process graph as the BPMN 2.0 XML reader, so the two formats
  can be cross-checked on reference examples.
- **LANG-002** Conditions are opaque expression strings in a named expression language.
- **LANG-003** Diagrams in the documentation are generated from the example files.
