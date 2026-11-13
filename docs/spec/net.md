# Net layer

A marking holds, for each place, a set of token ids, together with the lowest id not issued yet. A binding names, for
each place, the tokens a firing consumes. A binding enables a transition if it names, for each place, exactly as many
distinct tokens of that place as the arc weight requires; a transition is enabled if such a binding exists. Firing
removes the bound tokens and issues the ids of the produced tokens as one consecutive block, starting at the lowest
unused id and going place by place. The journal records each firing with its transition and binding; replaying it from
the initial marking repeats the firings. The formal definitions are in
[spec.rs](../../crates/statur-core/src/spec.rs), the statements in [proofs.rs](../../crates/statur-core/src/proofs.rs).

- **NET-001** A net consists of places, transitions and weighted arcs. A marking assigns to every place the tokens it
  holds. Every token has an identity.
- **NET-002** A transition is enabled in a marking if every input place holds at least as many tokens as the arc weight
  requires.
- **NET-003** Firing is defined only for an enabled transition. It removes the required tokens from the input places and
  adds the produced tokens to the output places.
- **NET-004** Firing is deterministic given the marking, the transition and its binding.
- **NET-005** A firing gives every token it produces an id that no token of the process instance has had before, so no
  two tokens of an instance ever share an id.
