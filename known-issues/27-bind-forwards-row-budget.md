# 27 — A row limit passes a BIND that can drop rows

Found on `main` at `34e3610`, while qualifying a build with bug 9's fix. Fixed by this change; the regressions below pass.

**Effect.** A `BIND` forwards a `LIMIT` row budget to its input (stock F17, on by default), on the grounds that it passes every row through. It does not when its variable is one its input already binds: Fluree's `BIND` then acts as a clobber check and drops every row whose value differs. An inline filter on the `BIND` drops rows too. A budget forwarded past either stops the input early, and the rows it kept may be exactly the ones the `BIND` drops, so the answer loses rows that should survive.

**Where it shows.** [Bug 9](09-policy-check-drops-row-limit.md)'s fix gives every policy check a one-row budget, so policy decisions are affected. A condition that fills the reader with `BIND(COALESCE(?keyAccount, $identity) AS ?reader)` and is planned with a `UNION` over `?reader` ahead of the `BIND` reads one `UNION` row, for some other reader, and the `BIND` drops it: a reader whose row is not the first is refused. In one case a manager of a group was refused the group's members, while a condition rewritten to bind the judged fact first was unaffected. An ordinary query under `LIMIT` has the same exposure wherever the planner places a `BIND` over a variable its input binds.

**Cause.** `BindOperator::set_row_budget` (`fluree-db-query/src/bind.rs`) forwarded the budget unconditionally when `FLUREE_R2RML_UNION_BUDGET` was on (the default).

**Fix.** The `BIND` forwards a budget only when it binds a variable its input does not bind and has no inline filter; otherwise it absorbs the budget, as `FILTER` does.

**Workaround on an unfixed build.** `FLUREE_R2RML_UNION_BUDGET=0` stops the forwarding. Writing a condition so that the `BIND`'s inputs are bound before the patterns that read its variable also avoids it.

**Regression coverage** (`fluree-db-query/src/bind.rs`):

- `row_budget_passes_a_bind_of_a_new_variable`
- `row_budget_stops_at_a_bind_over_a_variable_its_input_binds`
- `row_budget_stops_at_a_bind_with_an_inline_filter`
- `limit_one_keeps_the_row_a_bind_over_a_bound_variable_keeps`: `LIMIT 1` over a `BIND` whose input binds the variable to two values returns the row the `BIND` keeps; before the fix it returned none.

The three behaviour tests fail before the fix.

```sh
cargo test -p fluree-db-query --lib bind::tests
```
