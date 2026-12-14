# 31 — Annotation probes do not charge their candidate and buffering work

Confirmed on stock v4.2.9, rebuilt from the stock import `4b8fa30`, and on
`main` at `1d01753`. Fix: `81f22da` (tests `94f322e`).

**Effect.** A query can multiply annotation candidates and retain its entire
result while paying fuel only for the scans that supplied its inputs. A fuel
limit therefore does not bound that work. Cancellation is checked around some
child batches, but not inside the fanout; the forward-arena operator can even
return buffered rows after cancellation.

**Stock reproduction.** Run:

```sh
python3 -I known-issues/31-annotation-probe-fuel/repro.py /path/to/fluree
```

The script creates and removes a temporary project and home, uses `--direct`,
and inserts N distinct edges, each with one reifier, in
`http://example.org/graph`. It queries the **single named-graph view**
(`annotation-fuel:main#http://example.org/graph`):

```sparql
PREFIX ex: <http://example.org/>
SELECT (COUNT(?s) AS ?count) WHERE {
  VALUES ?driver { 0 1 2 # ... through N-1
  }
  ?s ex:edge ?o ~ ?ann .
}
```

The driving rows do not bind the fresh subject `?s`. At N ≥ 256, the hash
probe sweeps N edges once, then visits every edge for every driving row and
buffers N² rows. COUNT returns one row, so result formatting does not price
the intermediate fanout. An explicit `GRAPH` block or a `FROM` dataset can
select a different execution lane; use the named-graph view as shown.

| N: driving rows / swept edges | Candidates / buffered rows | Stock and unfixed main fuel | Unfixed main query ms | Fixed main fuel | Fixed main query ms |
|---:|---:|---:|---:|---:|---:|
| 256 | 65,536 | 2.025 | 97 | 198.633 | 87 |
| 512 | 262,144 | 3.049 | 322 | 789.481 | 334 |
| 1,024 | 1,048,576 | 5.097 | 1,293 | 3,150.825 | 1,339 |

These are single development-build samples, not performance benchmarks. Fuel
is deterministic. Increasing N fourfold increases candidate and buffered-row
work sixteenfold, while old fuel increases only 2.52-fold. Stock succeeds at
**all three sizes under a 20-fuel limit**; the fixed query refuses that limit.
The stock CLI records process elapsed time and query time separately.

[Stock output](31-annotation-probe-fuel/stock.json),
[unfixed main measurements](31-annotation-probe-fuel/main-unfixed.json), and
[fixed main measurements](31-annotation-probe-fuel/main-fixed.json) record
the runs. Main's tracing assertions verify the hash lane and its buffered-row
count. Each fixture has exactly N base edges. The three affected source files
are unchanged between the stock import and the tested main revision.

**Cause and lane audit.**

- The hash probe visits N swept edges for each unbound driving row, then visits
  matching reifiers and buffers their output. None of this fanout was charged;
  rejected candidates also consumed work without a subsequent output charge.
- The shared sidecar's subject × predicate expansion was unmetered. Required
  and OPTIONAL probes use it; memo hits correctly avoid rebuilding it.
- The OPTIONAL value builder's edge lookup, matching reifiers, and retained
  bindings were unmetered, including a large reifier list with no cancellation
  boundary inside it.
- Forward-arena key lookup, branch traversal, history walks, reifier candidates
  and buffered outputs were unmetered. Reverse enumeration also omitted its
  leaf itinerary, predicate lookup table, history, live-pair visits and crossing
  them with child rows. Invisible/retracted history needs metering even when
  it produces nothing.
- Input scans and generic-chain joins already pay for their emitted rows.
  Draining or copying those rows one-for-one is not additional charged work.

**Fix.** Charge the existing 0.001 per-row rate for sidecar expansion,
candidate visits and buffered outputs. A hash driving row pays its known
candidate-list length upfront, then combines each reifier/output charge.
Candidates stream through an iterator without a per-row vector or boxed
iterator. Cancellation is checked within fanout and copy loops even when
tracking is disabled.

Budget-aware readers charge 0.010 per branch touch and distinct covering leaf
per call, independent of cache warmth. Keys, visited branch entries, history
events and retained live pairs cost 0.001 each. Forward keys are charged once,
sorted in bounded chunks, and each chunk seeks to its first relevant leaf
instead of re-walking earlier leaves. Repeated keys sharing a cached leaf do
not each incur a leaf touch. Reader APIs without query budgets remain available.
Storage errors retain their operation context; fuel and cancellation errors
retain their types. Failed forward, hash and reverse-enumeration probes clear
partial output and become exhausted, so a retry cannot expose buffered rows.
The arena reader's live-pair charge covers the candidate visit, including
rejected pairs; its operators only add charges for buffered output. Reverse
enumeration also charges 0.001 per predicate lookup table entry built.

For each scanned object pair, sidecar construction charges only
`max(subjects × predicates − 1, 0)`, upfront before the Cartesian expansion.
The first combination is covered by its input scan. Ordinary single-target
annotations therefore retain stock's three scanned-row charges, with no
extra expansion charge; index and dictionary touches are additional.
Driving-row, scan-drain and generic-replay copies are not charged again.
Output draining is bounded to the existing chunk size; rows pay when buffered,
not again on drain.

**Memory follow-up.** Hash/forward output still accumulates before emission;
reverse enumeration buffers one leaf's fanout. These buffers do not yet use
`ctx.record_alloc` / `checkpoint`, so memory-budget enforcement remains a
separate follow-up. Fuel bounds charged row accumulation, not bytes, value
width or wall-clock time. Fully streaming output would need persistent
child-row, edge, reifier and leaf cursors across `next_batch`, with lifecycle
and error coverage; it is not a small accounting change.

**Switch decision.** No switch. Charging previously unaccounted work restores
the documented fuel contract for every caller, including policy queries.
Leaving the defect available behind a switch would undermine a caller's
budget. Existing budgets may need increasing for queries that use these lanes;
answers and the global fuel schedule constants are unchanged. The cost ladder
in [tracking-and-fuel.md](../docs/query/tracking-and-fuel.md) describes the
additional events.

**Regression coverage and lane pins.** The `grp_misc` module covers SPARQL and
JSON-LD hash fanout, rejected candidates, sealed-index forward and reverse
lanes with an empty overlay, and OPTIONAL value-only relationship bindings.
Routing stamps ensure none can silently fall back to another lane. The tests
pin fuel, assert a work lower bound, and require fuel-limit refusal.

| Fixture / lane | Result | Fixed fuel | Refused limit |
|---|---:|---:|---:|
| Hash, 256 edges × 256 drivers (SPARQL and JSON-LD) | 65,536 intermediate rows | 198.633 | 20 |
| Hash, all candidates rejected | 0 | 67.561 | 20 |
| Forward arena, 512 edges | 512 | 4.113 | 2 |
| Reverse enumeration, 512 annotations | 512 | 3.093 | 2 |
| OPTIONAL, 512 probes × 128 reifiers (SPARQL) | 65,536 intermediate rows | 134.289 | 80 |
| OPTIONAL relationship value, 512 probes × 128 reifiers (Cypher) | 65,536 | 154.291 | 80 |

The OPTIONAL fixtures use 128 parallel reifiers of one base edge, then probe
that bound edge 512 times. Both assert the value-only OPTIONAL routing stamp.
With annotation charges disabled, SPARQL uses 2.705 fuel and Cypher 22.707;
both succeed under 80. The fixed queries exceed the limit by 54.289 and
74.291 respectively, while unmetered work stays below it by 77.295 and
57.293. The limits therefore have ample margin on both sides.

The forward and reverse queries also succeed with annotation charges disabled,
at 1.533 and 1.522 fuel under a limit of 2. Restoring charges refuses that
limit. Cypher's total includes upstream subject discovery and base-edge joins;
it uses direct tracked execution without the SPARQL API's query floor.

Reader tests pin 64 keys in one leaf to 276 micro-fuel on both cold and warm
calls, and a last-leaf-only probe to 24 micro-fuel. Sidecar tests pin an
ordinary combination to zero extra micro-fuel and verify that a 64 × 64
expansion attempts 4,095 additional combinations upfront, before allocation.
A reverse-enumeration test exhausts fuel while emitting a real leaf's fanout
and verifies that partial rows are cleared and retry returns no batch.
Additional tests cover cancellation with buffered output, terminal probe
failure, contextual storage errors, typed budget errors, and stopping inside
invisible history in both reader directions.

**Verification and existing pins.** No existing pin changed. Query floor:
1.000; denied-policy transaction: 10.003; tiny tracked/limited query: 1.001;
range fixture: 8.600 / 7.610; path fixture: 7.600. The eleven fast-path
small/default-leaflet pairs also have zero delta. Full measurements are in
[fuel-deltas.json](31-annotation-probe-fuel/fuel-deltas.json).

The corrected hash totals add 196.608, 786.432 and 3,145.728 fuel to stock:
three visits per matched edge (edge candidate, reifier candidate, buffered
output), with no additional sidecar cost for these single-target annotations.

| Final check | Result |
|---|---|
| Query library | 1,930 passed, 2 ignored |
| Binary-index library | 439 passed, 1 ignored |
| API `grp_misc` (fuel-floor and annotation suites) | 357 passed, 6 ignored |
| API `grp_policy` (including policy tracking) | 149 passed |
| Explicit hash scaling measurement | Passed at all three sizes |
| Strict clippy, query and binary-index crates, all targets | Passed |
| `cargo fmt --all --check` and `git diff --check` | Passed |

The required checks used the default development/test profile and offline
Cargo execution. Strict clippy used `--all-targets --no-deps -- -D warnings`.

**Workaround.** On an unfixed build, avoid large unbound-subject annotation
fanout, or use independent execution-time and memory controls. Do not rely on
its reported fuel to estimate the intermediate result size.

**History.** The missing charges are present in the stock import.
Fixed by `81f22da`; regression coverage added in `94f322e`.
