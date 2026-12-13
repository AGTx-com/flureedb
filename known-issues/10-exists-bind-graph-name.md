# 10. An EXISTS whose BIND computes its GRAPH name never matches

Found on 26 November 2026, during policy-evaluation work on this fork's `policy-reuse/engine` branch. Confirmed the same day on the stock v4.2.9 release (`3b8d19e649a6`) and on the fork's full-patch build. **Fixed by `8edff7d`.** Not reported to Fluree.

**Severity: report privately.** The `NOT EXISTS` form makes a policy allow what it should refuse, as bugs [1](01-graph-ids-after-index-install.md) to [4](04-named-graph-annotation-lookups.md) do. Keep this record internal until Fluree gives a private channel.

**Cause in brief.** The semijoin decision treated a variable produced anywhere inside the check as sufficient for standalone execution. A `BIND` can need that variable before the inner graph pattern produces it. The fix detects that computation dependency and uses the existing per-row evaluator. Constant calculations and calculations whose inputs are guaranteed by earlier inner patterns keep their old plans. Details under [Cause](#cause) and [Fix](#fix).

## What goes wrong on an unfixed build

The trigger is a `FILTER EXISTS` or `FILTER NOT EXISTS` whose inner patterns do two things:
- they compute a named-graph IRI with `BIND`, from a value;
- the `GRAPH` block they name with it matches that same value.

```sparql
PREFIX ex: <http://example.org/ns/>
SELECT ?u ?d WHERE {
  VALUES ?u { ex:bob ex:alice }
  ?d ex:workspace ?w
  FILTER EXISTS {
    BIND(IRI(CONCAT("http://example.org/members/", STRAFTER(STR(?w), "http://example.org/ns/"))) AS ?g)
    GRAPH ?g { ?u ex:memberOf ?w }
  }
}
```

Whatever the data:
- `EXISTS` is false for every row;
- `NOT EXISTS` is true for every row.

The same happens in a policy's `f:query`, where `$value` takes the place of `?w` and `$identity` the place of `?u`.

## Scope, measured before the fix

Each case ran on the stock v4.2.9 release (`3b8d19e649a6`) and on the fork's full-patch build, both before and after `fluree reindex`. The two builds gave identical results. Data:
- `ex:doc1` belongs to `ex:ws1`, and `ex:doc2` to `ex:ws2`;
- bob's ws1 membership is in graph `members/ws1`;
- alice's ws2 membership is in `members/ws2`;
- alice's ws1 membership is recorded only in `members/ws2`. It is a foreign value: a check that names the workspace's own graph must not count it.

| Case | Expected | Got |
|---|---|---|
| Ordinary query, `EXISTS` (above) | alice doc2; bob doc1 | no rows |
| Ordinary query, `NOT EXISTS` | alice doc1; bob doc2 | all four rows |
| View policy on `ex:workspace`, `ASK { FILTER EXISTS { BIND(… $value …) AS ?g) GRAPH ?g { $identity ex:memberOf $value } } }` | bob sees doc1, alice doc2 | both see nothing |
| The same policy with `FILTER NOT EXISTS` (hide a workspace's documents from its members) | bob sees doc2, alice doc1 | **both see both documents** |

**Controls, all correct on both builds:**
- the same `BIND` and `GRAPH`, compared after the fact: `BIND(… AS ?expected) GRAPH ?g { … } FILTER(STR(?g) = ?expected)`, in a query, an `EXISTS` policy and a `NOT EXISTS` policy;
- the same `BIND` and `GRAPH` as a plain policy `ASK` with no `FILTER EXISTS` wrapper;
- `GRAPH ?g` with no `BIND`.

**Not run in the original investigation:**
- write (`f:modify`) checks. They share the existence check, so they are very likely affected the same way;
- JSON-LD and Cypher spellings of the shape;
- other functions in the `BIND`.

## Cause

`choose_exists_strategy` in `fluree-db-query/src/execute/where_plan.rs` intersected the outer schema with all variables produced by the inner patterns. Because the inner `GRAPH` triple produces both `?u` and `?w`, it chose a semijoin keyed by those variables. The standalone build has no outer row when its earlier `BIND` reads `?w`.

The existing `GraphVarCorrelated` fallback covers a graph variable supplied by the outer schema, not this locally computed `?g`. The `OuterOnlyConsumed` fallback also misses it: `?w` is produced inside, just too late.

The lost rows can now be traced through the operators: evaluating the `BIND` without `?w` leaves its result unbound. `GraphOperator` sees a binding slot for `?g` but cannot extract a graph IRI from it, so it queues no graph work for that row. The semijoin therefore builds no matching keys. Seeding the check with the outer row supplies the missing value before the computation.

## What the standards say

SPARQL 1.1 defines `EXISTS` by substitution (section 18.6, `substitute`): the pattern is evaluated with the current row's values in place. With that substitution, the `BIND` computes the row's own graph name and the pattern matches. A semijoin is an optimization and must give the same answer. The planner's own fallbacks exist for exactly the shapes where it cannot.

## Fix

**Fixed by `8edff7d`.** The strategy selector now detects when a `BIND` or `UNWIND` expression reads an outer variable before earlier inner patterns guarantee it is bound. Such a check uses `ExistsOperator` with the current row's bindings, for both `EXISTS` and `NOT EXISTS`.

The check is independent of the function spelling and of whether its result names a graph. It follows nested groups and value expressions, including a graph IRI chosen using a nested `EXISTS`. It uses the existing `must_bind_vars` analysis, so an optional producer, an incomplete UNION, or an erroring BIND cannot falsely establish that an input is available. MINUS and independent subqueries retain independent evaluation. The `OPTIONAL { ... } FILTER(!BOUND(?v))` rewrite shares the corrected strategy selector; ordinary OPTIONAL already uses seeded evaluation.

The existing plans remain for constant graph calculations, calculations after required inner patterns supply their inputs, ordinary shared-key existence checks, and genuinely uncorrelated checks. The latter already cache a single boolean in `ExistsOperator`; they do not need a semijoin with an empty key.

**Cost:** affected checks now execute per outer row and stop on the first match, instead of building an incorrect result once. Planning adds a dependency walk. No representative performance benchmark was measured; planner assertions pin the unchanged strategies for the unaffected controls.

## Regression coverage

`fluree-db-query/src/execute/where_plan.rs` pins direct and nested computation dependencies, expression-embedded EXISTS, UNWIND, partial versus complete UNION producers, OPTIONAL producers, and independent MINUS/subquery scopes. Controls retain the semijoin for constant graph bindings and earlier required inputs; existing tests retain the uncorrelated cached-existence plan and ordinary absence semijoins.

`fluree-db-api/tests/it_exists_bind_graph.rs` (registered in `grp_query`) checks exact results for SPARQL and JSON-LD EXISTS/NOT EXISTS, nested UNION, an expression-computed graph, OPTIONAL absence rewriting, and independent MINUS. Policy conditions check an EXISTS grant and a NOT EXISTS refusal for two members and a nonmember, including membership facts placed in the wrong graph.

The final offline checks used the shared target directory, disabled debug info and incremental compilation:

- `cargo test --offline -p fluree-db-query`: **1,984 passed**, 4 ignored (unit, integration and documentation tests).
- `cargo test --offline -p fluree-db-api --lib --test grp_query --test grp_policy`: **1,639 passed**, 2 ignored (866 library, 624 query, 149 policy).
- Restoring the original planner while keeping the final integration fixtures produced **9 failures**; the independent MINUS control passed. Restoring the fix made all **10** focused integration tests pass.

- `cargo clippy --offline -p fluree-db-query -p fluree-db-api --all-targets --no-deps` and `cargo fmt --all -- --check`: passed.
- Built the CLI offline with `cargo build --offline -p fluree-db-cli --no-default-features --bin fluree`. The minimal build emitted three unused SQL-helper warnings and a macOS linker unwind-table-size warning; it completed successfully.
- `python3 -I known-issues/10-exists-bind-graph-name/query_repro.py <built-fluree>`: **6/6** comparisons passed, including the compare-after control, before and after indexing ([output](10-exists-bind-graph-name/results-query-fixed.txt)).
- `python3 -I known-issues/10-exists-bind-graph-name/policy_repro.py <built-fluree>`: **36/36** reader decisions agreed with the ordinary queries across 12 condition/mode cases, including all controls ([output](10-exists-bind-graph-name/results-policy-fixed.txt)).

Write-policy and Cypher execution were not separately exercised; no full workspace test run or performance benchmark was made.

## Workaround on an unfixed build

Either of these decides correctly on both builds:
- compute the expected name, then compare it after `GRAPH ?g`: `FILTER(STR(?g) = ?expected)`;
- bind the `BIND`'s input from an earlier pattern before computing the name.

## Who is affected

Any query or policy whose `FILTER EXISTS` or `FILTER NOT EXISTS` computes a graph IRI with a `BIND` inside the check and names a `GRAPH` block with it that matches the value the IRI was computed from. A `NOT EXISTS` policy of this shape allows every identity; an `EXISTS` policy refuses every identity. A query or policy that computes the graph name outside the `EXISTS`, or from a value an earlier pattern binds, is not affected.

## History

- **26 November 2026:** found during policy-evaluation work on the `policy-reuse/engine` branch, whose work counters showed the check building no key. Confirmed the same day on the stock v4.2.9 release and on the fork's full-patch build, before and after `fluree reindex`, in ordinary queries and in policies. Recorded on `main` as `3455416`; the plain-terms statement of the cause added in `7b95064`. Not fixed.

- **13 December 2026:** fixed by `8edff7d`, with generic computation-dependency detection in the EXISTS strategy selector and query/policy regression coverage. The original release measurements above remain as history. Severity remains **report privately**.

## Related

The `policy-reuse/engine` branch leaves this shape out of its `policy_seeded_semijoin` switch. It pins today's empty result in `fluree-db-api/tests/it_policy_tracking.rs` (`seeded_semijoin_keeps_a_bound_graph_correlated_with_its_row`, condition `MEMBER_IN_THE_BOUND_GRAPH`). The fix on `main` should flip that pin when the branch is rebased onto it.

## Reproduction

Each script needs no server and runs `python3 -I <script> <fluree-binary>` on fresh temporary ledgers:
- [`policy_repro.py`](10-exists-bind-graph-name/policy_repro.py): the policy cases;
- [`query_repro.py`](10-exists-bind-graph-name/query_repro.py): the ordinary-query cases.

Each exits non-zero while the bug is present. Saved outputs, 26 November 2026: [policy, stock](10-exists-bind-graph-name/results-policy-stock-4.2.9.txt), [policy, full-patch build](10-exists-bind-graph-name/results-policy-patched-4.2.9.txt), [query, stock](10-exists-bind-graph-name/results-query-stock-4.2.9.txt), [query, full-patch build](10-exists-bind-graph-name/results-query-patched-4.2.9.txt).
