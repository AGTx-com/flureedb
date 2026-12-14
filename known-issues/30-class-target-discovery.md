# 30 — Whole-graph SHACL discovery expands class targets outside the enforcement hierarchy

Confirmed on the stock v4.2.9 binary (source commit `4b8fa30e`) and on `main` at
`3ada705`. Fixed by `af8573b`.

**Effect.** A transaction can accept a record that a subsequent whole-graph
validation reports as invalid. Conversely, a transaction that selects whole-graph
validation can refuse the same data that single-record validation accepts.
An `rdfs:subClassOf` edge in the validated named graph incorrectly extends
`sh:targetClass` and implicit class targets, even though the graph is outside the
hierarchy used for single-record target applicability.

**Stock reproduction.** The default graph holds a Person shape requiring one
name of at most three characters, and the hierarchy Grandchild → Child → Person.
A write to `http://example.org/graph-a` inserts a Grandchild with name `"abc"`,
an Other without a name, and Other → Person. The last subclass edge belongs to
the named data graph, not the default schema graph.

```sh
python3 -I known-issues/30-class-target-discovery/repro.py /path/to/fluree
```

The script uses a fresh temporary project and `FLUREE_HOME`, runs every command
with `--direct`, and removes the temporary ledger. Stock's write exits 0 with
`Committed t=2, 4 flakes`. Its subsequent `validate --graph
http://example.org/graph-a --format jsonld` exits 1 with `sh:conforms false` and
one `sh:MinCountConstraintComponent` result on
`http://example.org/unrelated`: `Expected at least 1 value(s) but found 0`.
The full output is in [stock.json](30-class-target-discovery/stock.json).

**Cause and graph scope.**

- `ShaclCache::new` expands class and implicit class targets through the supplied
  `SchemaHierarchy`. `ShaclEngine::validate_node` selects those cached targets
  from the record's types. It does not walk live subclass edges.
- Transaction setup in `fluree-db-api/src/tx.rs` obtains the base ledger's
  committed hierarchy through `SchemaHierarchyCache::current`. Its builder,
  `compute_schema_hierarchy_with_overlay`, reads graph 0's current indexed facts
  plus committed novelty; it excludes retracted edges and named-graph edges.
  A configured cross-ledger `f:schemaSource` is composed into that schema view.
  Shapes and `f:shapesSource` vocabulary do not replace this target hierarchy.
- `validate_ledger` in `fluree-db-api/src/validate.rs`, the CLI's ledger validation
  path, likewise obtains the current hierarchy through the cache. The low-level
  `from_dbs_with_overlay` convenience constructor instead takes the snapshot's
  index-time hierarchy; callers needing current enforcement semantics use
  `from_dbs_with_hierarchy`. This fix preserves both constructors and honors
  whichever hierarchy the caller explicitly supplies. The old whole-graph-only
  walk no longer masks a stale or absent supplied hierarchy: low-level callers
  needing novelty-aware targeting must supply the current hierarchy to both
  validation paths.
- Before the fix, `get_focus_nodes` first expanded through the supplied hierarchy,
  then independently walked live `rdfs:subClassOf` edges in the target data view.
  In this base, `validate_all_with_membership_and_encoder` builds that view with
  no additional sources: the extra walk reads the validated graph alone. It can
  therefore admit named-data-graph edges and, when validating graph 0, newly
  staged schema edges that the cached single-record target index excludes.
- `sh:class` is a different operation: `validate_class_constraint` /
  `value_conforms_to_class` uses the supplied hierarchy, then `is_subclass_of`
  walks graph 0 plus explicitly listed additional-data and shapes-vocabulary
  graphs. A validated named graph's own subclass edges count only if it is
  listed. Cross-ledger vocabulary membership has its own translated fallback.
  Type lookup reads the validated graph plus the listed data and vocabulary
  sources. This membership behavior is unchanged.
- Subproperty targets have no analogous extra walk. Both `validate_node` and
  `get_focus_nodes` use `path::with_subproperties` with the supplied hierarchy;
  property paths use it too. No subproperty implementation change is needed.

**Documented rule and scope decision.** Stock's
[`docs/reference/compatibility.md`](../docs/reference/compatibility.md) explicitly
limits the targeting hierarchy to the default graph, and separately permits
listed named-graph edges for `sh:class`. Its
[`RDFS entailment in enforcement`](../docs/guides/cookbook-shacl.md#rdfs-entailment-in-enforcement)
section specifies committed schema: a schema edge asserted in the same
transaction does not entail for that transaction. The
[`sh:class` section](../docs/guides/cookbook-shacl.md#rdfs-subclass-reasoning-for-shclass)
documents the broader membership fallback.

Consequently, requiring listed-graph subclass edges to expand class targets
would change documented single-record behavior. The regression expectations
preserve the distinction: listed edges can establish `sh:class` membership,
but cannot extend targets. The two operations do not have identical graph sets
by design; whole-graph and single-record **targeting** must agree.

**Fix.** Remove the extra live subclass walk from `get_focus_nodes`. Whole-graph
class discovery now uses exactly the hierarchy that was used to build the
single-record target cache. Committed novelty remains visible through the
current hierarchy supplied by the API; no live fallback is needed there.
Instance discovery stays within the validated graph, and the per-class focus
memo remains. No changes to `sh:class` or single-record applicability.

**Regression coverage.** `it_class_target_discovery.rs` is a `#[path]` module of
the existing `grp_graphsource` integration binary, with no new Cargo test target.
It checks unlisted and self-listed edges, another listed graph, vocabulary-only
edges, implicit targets, committed novelty, pretransaction hierarchy consistency,
`sh:class` membership, both subproperty target directions, and a whole-graph write
selected by a compound property path. The latter exercises the refusal without
requiring optional targeted revalidation. Direct engine checks compare
`validate_all` and `validate_node`; API checks exercise the CLI's path.

**Verification.** All Cargo test and lint runs use `--offline`, the shared
build target, `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`, and
`CARGO_INCREMENTAL=0`. Workspace member artifacts were cleaned before the
first build, and disk availability was checked before every build/test run.

| Command (append `--offline`) | Result |
|---|---|
| `cargo test -p fluree-db-api --features shacl --test grp_graphsource it_class_target_discovery` with the fix removed | 5 passed, 5 failed |
| `cargo test -p fluree-db-api --features shacl --test grp_graphsource` with the fix restored | 382 passed, including all 10 new tests |
| `cargo test -p fluree-db-shacl --lib` | 62 passed |
| `cargo test -p fluree-db-api --features shacl --lib shacl_tests` | 126 passed |

The unfixed failures are the explicit unlisted target, implicit target,
self-listed target, pretransaction-hierarchy, and compound-path write cases.
The five controls pass with and without the fix. `cargo fmt --all -- --check`
and `git diff --check` pass. A scan of added lines and new files found no
private application identifiers, personal filesystem paths, or private-key
markers. Clippy passed for both touched crates with warnings denied:

```sh
cargo clippy --offline -p fluree-db-shacl -p fluree-db-api \
  --features fluree-db-api/shacl --all-targets --no-deps -- -D warnings
```

Final disk availability: 6 GiB reported by `df -g`.

**Workaround.** Keep target class hierarchies in the default graph and commit
schema before data. On an unfixed build, avoid subclass edges in named data
graphs being validated; listing such a graph does not make those edges part of
the documented target hierarchy.

**History.** The stock CLI probe and the Rust reproduction on `3ada705` both
confirmed the disagreement. The fix, regression coverage, and this record are
separate commits: the fix `af8573b` and the regressions `4c89a33`.
