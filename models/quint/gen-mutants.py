#!/usr/bin/env python3
"""Generate mutants.qnt: one module per mutation in mutations.txt, for the
configuration named in the file, and for the mutations of `effects`, `withdraw`
and `gateway` and those of the cancel that concern a withdraw too also one for
`shell`."""
import re
import sys
from pathlib import Path

here = Path(__file__).parent
SHELL = ["effects", "withdraw", "gateway"]
# Mutants of the cancel of a scope whose defect concerns every reset, a withdraw as well.
SHELL_TOO = ["accept_withdrawn_result", "lease_after_withdraw", "keep_handouts_after_close"]
configs = dict(re.findall(
    r'module (\w+) \{\n(  import protocol\(.*?\)\.\* from "\./protocol")\n\}',
    (here / "checks.qnt").read_text(), re.S))

out = [
    "// -*- mode: Bluespec; -*-",
    "/**",
    " * Mutants of the protocol model: each module enables one deliberate defect.",
    " * mutations.txt names the property each one must violate; check.sh runs them.",
    " * The modules shell_<name> serve the model-based tests of the shell (traces.sh).",
    " * Generated from checks.qnt and mutations.txt by gen-mutants.py; do not edit.",
    " */",
]
for line in (here / "mutations.txt").read_text().splitlines():
    line = line.strip()
    if not line or line.startswith("#"):
        continue
    name, _expected, config = line.split()
    # The mutants of `effects`, `withdraw` and `gateway` also exist for `shell`, whose counterexamples the model-based
    # tests replay: `shell` has what these configurations have. So do those of SHELL_TOO.
    for c in [config] + (["shell"] if config in SHELL or name in SHELL_TOO else []):
        body = configs[c].replace("BUGS = Set()", f'BUGS = Set("{name}")')
        out.append(f"\nmodule {c}_{name} {{\n{body}\n}}")
text = "\n".join(out) + "\n"
if "--stdout" in sys.argv:
    sys.stdout.write(text)
else:
    (here / "mutants.qnt").write_text(text)
