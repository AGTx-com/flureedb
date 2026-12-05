# 24 — Staged-subject validation misses dependent targets

Confirmed on `main` at `f4de6c2` and isolated during RDF-list qualification.
Fixed by this change; the regressions below pass.

Physical staged subjects do not name a compact list's virtual cells. They also
do not necessarily include an existing root whose constraint reads a changed
descendant. If graph A reads graph B through an exact `f:additionalDataSource`, a
B-only write previously did not select A for validation. Invalid data could commit.

The stored-shape configuration resolver now includes enabled graphs that read a
written graph through their exact configured source selectors. The staging pass
revalidates their targets. SPARQL constraints, multi-step Core paths and virtual
list targets also use full target discovery within an affected graph.

This is deliberately conservative. It can reject existing invalid targets that
staged-subject-only checking missed and costs more than checking modified subjects
alone. Explicit `sh:targetNode` targets apply in each graph configured to validate
them, even when that node has no facts there. Configure data graphs accordingly;
reference and shape graphs need not themselves be validated as application data.
Graph enablement, warn/reject mode and override authority remain configuration
decisions. This does not add cross-ledger data sources or graph-prefix selection.

Rejections outside the transaction's original staged subject/reference focus set
are returned generically, without focus, values, shape IDs or constraint text.
This includes untouched targets in the same graph as the write. This also covers constraint execution
failures, which must fail closed without granting read authority through an error.

Regression coverage in `src/shacl_tests/rdf_list_paths.rs` checks exact graph
selection, a valid dependency-only write, invalid descendant rejection, virtual
list heads, rollback, and both ordinary/error-path redaction. Initial virtual-head
and dependency-only tests accepted invalid writes before this change.

```sh
cargo test -p fluree-db-api --features shacl --lib rdf_list_paths
```
