# 26 — Named graph scans disappear inside an implicit default union

Status: fixed in this change. Reproduced on candidate `6591902`.

An implicit default-graph union must change only default-graph reads. A named
`GRAPH` scope still resolves through the ledger registry. The executor resolved
that graph's ID correctly, then asked the implicit dataset's empty named-member
map for its scan sources. Direct triples and property paths consequently found
no rows. A SHACL constraint using an exact same-ledger `f:additionalDataSource`
and `FILTER NOT EXISTS { GRAPH ex:reference { ?entry ex:notation ?code } }`
refused a valid code even though an ordinary named-graph query found it.

`ExecutionContext::active_graphs` now uses the single-ledger scan when an implicit dataset
has no member for a registered named graph. Existing named members retain their
own snapshot time, overlay and policy enforcer. Explicit `FROM` / `FROM NAMED` datasets retain their
member scoping. The selected graph ID, overlay, policy and tracking remain those
of the named context; the union is not substituted for that graph.

The API regression `shacl_sparql_named_additional_reference_graph_resolves_mapping`
first verifies ordinary graph visibility, then accepts the known mapping, refuses
a value mapped only in another graph, and checks revision/value rollback. It
failed before the fix. Context coverage checks the named scan and path graph IDs.

This does not add cross-ledger additional data sources or change graph permissions.
