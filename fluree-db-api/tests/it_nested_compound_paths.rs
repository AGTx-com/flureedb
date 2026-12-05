//! Nested repeated units traverse ordinary RDF edges and virtual list cells.

use crate::support;
use fluree_db_api::{FlureeBuilder, LedgerState, QueryExecutionOptions};
use serde_json::{json, Value};

const PREFIXES: &str =
    "PREFIX ex: <http://example.org/>\nPREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n";

async fn assert_path(
    fluree: &fluree_db_api::Fluree,
    ledger: &LedgerState,
    start: &str,
    path: &str,
    expected: Value,
) {
    let sparql = format!("{PREFIXES}SELECT ?end WHERE {{ {start} {path} ?end }}");
    let db = support::graphdb_from_ledger(ledger);
    let sparql_rows = db
        .query(fluree)
        .sparql(&sparql)
        .execution_options(QueryExecutionOptions::new().with_rdf_list_view(true))
        .execute()
        .await
        .unwrap_or_else(|e| panic!("SPARQL {path}: {e}"))
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        support::normalize_rows(&sparql_rows),
        support::normalize_rows(&expected),
        "SPARQL: {start} {path}; endpoints must occur exactly once"
    );
}

/// JSON-LD deliberately reads compact list members. Surface parity therefore
/// uses ordinary edges or explicit RDF cells, rather than the SPARQL RDF view.
async fn assert_surface_twins(
    fluree: &fluree_db_api::Fluree,
    ledger: &LedgerState,
    sparql: &str,
    query: Value,
    expected: Value,
) {
    let sparql = format!("{PREFIXES}{sparql}");
    let sparql_rows = support::query_sparql(fluree, ledger, &sparql)
        .await
        .unwrap_or_else(|e| panic!("{sparql}: {e}"))
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    let jsonld_rows = support::query_jsonld(fluree, ledger, &query)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    for (surface, rows) in [("SPARQL", sparql_rows), ("JSON-LD", jsonld_rows)] {
        assert_eq!(
            support::normalize_rows(&rows),
            support::normalize_rows(&expected),
            "{surface}: {sparql}"
        );
    }
}

fn path_query(path: &str, select: Value, start: &str, end: Value) -> Value {
    json!({
        "@context": {"ex": "http://example.org/",
            "rdf": "http://www.w3.org/1999/02/22-rdf-syntax-ns#", "reach": {"@path": path}},
        "select": select, "where": {"@id": start, "reach": end}
    })
}

async fn ledger_with(fluree: &fluree_db_api::Fluree, name: &str, ttl: &str) -> LedgerState {
    let ledger = support::genesis_ledger(fluree, name);
    fluree.insert_turtle(ledger, &format!(
        "@prefix ex: <http://example.org/> .\n@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n{ttl}"
    )).await.expect("insert path fixture").ledger
}

#[tokio::test]
async fn nested_compound_path_reaches_beyond_three_list_levels() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = ledger_with(
        &fluree,
        "query/nested-list-levels:main",
        r"
        ex:root ex:children (ex:a ex:side) .
        ex:a ex:children (ex:b) . ex:b ex:children (ex:c) .
        ex:c ex:children (ex:d) . ex:d ex:children (ex:leaf) .
        ex:side ex:children () . ex:leaf ex:name 'leaf' .
    ",
    )
    .await;
    assert_path(
        &fluree,
        &ledger,
        "ex:root",
        "(ex:children/rdf:rest*/rdf:first)*",
        json!([
            ["ex:root"],
            ["ex:a"],
            ["ex:side"],
            ["ex:b"],
            ["ex:c"],
            ["ex:d"],
            ["ex:leaf"]
        ]),
    )
    .await;
    assert_path(
        &fluree,
        &ledger,
        "ex:root",
        "(ex:children/rdf:rest*/rdf:first)+/ex:name",
        json!([["leaf"]]),
    )
    .await;
    assert_path(
        &fluree,
        &ledger,
        "ex:side",
        "(ex:children/rdf:rest*/rdf:first)+",
        json!([]),
    )
    .await;
    assert_path(
        &fluree,
        &ledger,
        "ex:side",
        "(ex:children/rdf:rest*/rdf:first)*",
        json!([["ex:side"]]),
    )
    .await;
}

#[tokio::test]
async fn nested_compound_alternative_path_deduplicates_cycles() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = ledger_with(
        &fluree,
        "query/nested-list-cycles:main",
        r"
        ex:root ex:all (ex:a ex:b) .
        ex:a ex:any (ex:c) . ex:b ex:all (ex:c) .
        ex:c ex:any (ex:d) . ex:d ex:all (ex:e) .
        ex:e ex:any (ex:root) .
    ",
    )
    .await;
    assert_path(
        &fluree,
        &ledger,
        "ex:root",
        "((ex:all|ex:any)/rdf:rest*/rdf:first)+",
        json!([
            ["ex:root"],
            ["ex:a"],
            ["ex:b"],
            ["ex:c"],
            ["ex:d"],
            ["ex:e"]
        ]),
    )
    .await;
}

#[tokio::test]
async fn nested_compound_path_handles_an_explicit_cyclic_rdf_list() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = ledger_with(
        &fluree,
        "query/nested-explicit-list-cycle:main",
        r"
        ex:root ex:children ex:cell1 .
        ex:cell1 rdf:first ex:a ; rdf:rest ex:cell2 .
        ex:cell2 rdf:first ex:b ; rdf:rest ex:cell1 .
        ex:b ex:children ex:cell3 .
        ex:cell3 rdf:first ex:root ; rdf:rest rdf:nil .
    ",
    )
    .await;
    assert_path(
        &fluree,
        &ledger,
        "ex:root",
        "(ex:children/rdf:rest*/rdf:first)+",
        json!([["ex:root"], ["ex:a"], ["ex:b"]]),
    )
    .await;
}

#[tokio::test]
async fn nested_compound_path_backward_and_unbound_surface_twins() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = ledger_with(
        &fluree,
        "query/nested-list-binding:main",
        r"
        ex:root ex:children ex:l0 . ex:l0 rdf:first ex:a ; rdf:rest ex:l1 .
        ex:l1 rdf:first ex:side ; rdf:rest rdf:nil .
        ex:a ex:children ex:l2 . ex:l2 rdf:first ex:b ; rdf:rest rdf:nil .
        ex:b ex:children ex:l3 . ex:l3 rdf:first ex:c ; rdf:rest rdf:nil .
        ex:c ex:children ex:l4 . ex:l4 rdf:first ex:leaf ; rdf:rest rdf:nil .
    ",
    )
    .await;
    let path = "(ex:children/rdf:rest*/rdf:first)+";
    assert_surface_twins(
        &fluree,
        &ledger,
        &format!("SELECT ?start WHERE {{ ?start {path} ex:leaf }}"),
        path_query(path, json!(["?start"]), "?start", json!({"@id": "ex:leaf"})),
        json!([["ex:root"], ["ex:a"], ["ex:b"], ["ex:c"]]),
    )
    .await;
    assert_surface_twins(
        &fluree,
        &ledger,
        &format!("SELECT ?start ?end WHERE {{ ?start {path} ?end }}"),
        path_query(path, json!(["?start", "?end"]), "?start", json!("?end")),
        json!([
            ["ex:root", "ex:a"],
            ["ex:root", "ex:side"],
            ["ex:root", "ex:b"],
            ["ex:root", "ex:c"],
            ["ex:root", "ex:leaf"],
            ["ex:a", "ex:b"],
            ["ex:a", "ex:c"],
            ["ex:a", "ex:leaf"],
            ["ex:b", "ex:c"],
            ["ex:b", "ex:leaf"],
            ["ex:c", "ex:leaf"]
        ]),
    )
    .await;
}

#[tokio::test]
async fn nested_compound_inverse_and_optional_surface_twins() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = ledger_with(
        &fluree,
        "query/nested-inverse-optional:main",
        r"
        ex:top ex:a ex:middle . ex:middle ex:a ex:near .
        ex:near ex:b ex:bottom . ex:bottom ex:b ex:leaf .
        ex:top ex:label 'top label' . ex:middle ex:label 'middle label' .
    ",
    )
    .await;
    for (start, path, expected) in [
        (
            "ex:leaf",
            "^(ex:a*/ex:b)+",
            json!([["ex:bottom"], ["ex:near"], ["ex:middle"], ["ex:top"]]),
        ),
        (
            "ex:top",
            "(ex:a*/ex:b)?",
            json!([["ex:top"], ["ex:bottom"]]),
        ),
        ("ex:leaf", "(ex:a*/ex:b)?", json!([["ex:leaf"]])),
        (
            "ex:leaf",
            "^(ex:a*/ex:b)+/ex:label",
            json!([["top label"], ["middle label"]]),
        ),
    ] {
        assert_surface_twins(
            &fluree,
            &ledger,
            &format!("SELECT ?end WHERE {{ {start} {path} ?end }}"),
            path_query(path, json!(["?end"]), start, json!("?end")),
            expected,
        )
        .await;
    }
}

#[tokio::test]
async fn nested_compound_nullable_unit_includes_unrelated_and_literal_nodes() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = ledger_with(
        &fluree,
        "query/nested-nullable-unit:main",
        r"
        ex:s ex:a ex:m . ex:m ex:b ex:leafNode .
        ex:leafNode ex:label 'leaf' . ex:unrelated ex:tag 'other' .
    ",
    )
    .await;
    // The existing path engine traverses nonzero paths between reference
    // nodes only. This test does not extend that inherited literal-endpoint
    // limitation: literals occur off-path and must still get zero-length
    // identity pairs because the entire repeated unit is nullable.
    let path = "(ex:a*/ex:b*)+";
    assert_surface_twins(
        &fluree,
        &ledger,
        &format!("SELECT ?start ?end WHERE {{ ?start {path} ?end }}"),
        path_query(path, json!(["?start", "?end"]), "?start", json!("?end")),
        json!([
            ["ex:s", "ex:s"],
            ["ex:m", "ex:m"],
            ["ex:leafNode", "ex:leafNode"],
            ["leaf", "leaf"],
            ["ex:unrelated", "ex:unrelated"],
            ["other", "other"],
            ["ex:s", "ex:m"],
            ["ex:s", "ex:leafNode"],
            ["ex:m", "ex:leafNode"]
        ]),
    )
    .await;
    // Transitive IR endpoints are references; bind the literal through VALUES
    // to test the correlated zero-length lane without a literal path constant.
    let mut bound = path_query(path, json!(["?start"]), "?start", json!("?end"));
    bound["where"] = json!([["values", ["?end", ["other"]]], bound["where"].clone()]);
    assert_surface_twins(
        &fluree,
        &ledger,
        &format!("SELECT ?start WHERE {{ VALUES ?end {{ 'other' }} ?start {path} ?end }}"),
        bound,
        json!([["other"]]),
    )
    .await;
}

#[tokio::test]
async fn nested_compound_path_stays_in_its_named_graph() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = fluree
        .stage_owned(support::genesis_ledger(&fluree, "query/nested-graph:main"))
        .upsert_turtle(
            r"
            @prefix ex: <http://example.org/> .
            GRAPH ex:g1 { ex:root ex:a ex:x . ex:x ex:b ex:y . }
            GRAPH ex:g2 { ex:y ex:a ex:foreign . ex:foreign ex:b ex:leak . }
            ex:y ex:a ex:default . ex:default ex:b ex:outside .
        ",
        )
        .execute()
        .await
        .expect("insert separate graphs")
        .ledger;
    let path = "(ex:a*/ex:b)+";
    let mut query = path_query(path, json!(["?end"]), "ex:root", json!("?end"));
    query["where"]["@graph"] = json!("ex:g1");
    assert_surface_twins(
        &fluree,
        &ledger,
        &format!("SELECT ?end WHERE {{ GRAPH ex:g1 {{ ex:root {path} ?end }} }}"),
        query,
        json!([["ex:y"]]),
    )
    .await;
    let mut query = path_query(path, json!(["?g", "?end"]), "ex:root", json!("?end"));
    query["where"]["@graph"] = json!("?g");
    assert_surface_twins(
        &fluree,
        &ledger,
        &format!("SELECT ?g ?end WHERE {{ GRAPH ?g {{ ex:root {path} ?end }} }}"),
        query,
        json!([["http://example.org/g1", "ex:y"]]),
    )
    .await;
}

/// Both the current list and its old revision must survive a real reopen.
/// The rejected write then validates the indexed list through SHACL too.
#[cfg(all(feature = "native", feature = "shacl"))]
#[tokio::test]
async fn nested_compound_lists_survive_disk_index_restart_and_history() {
    let dir = tempfile::tempdir().expect("temporary ledger directory");
    let name = "query/nested-lists-persisted:main";
    let open = || {
        FlureeBuilder::file(dir.path().to_string_lossy().to_string())
            .without_indexing()
            .build()
            .expect("open file-backed Fluree")
    };
    let (old_t, current_t) = {
        let fluree = open();
        let ledger = fluree.create_ledger(name).await.unwrap();
        let ledger = support::enable_shacl(&fluree, ledger).await;
        let ledger = fluree.insert_turtle(ledger, r#"
            @prefix ex: <http://example.org/> .
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            ex:TreeShape a sh:NodeShape ; sh:targetClass ex:Tree ;
              sh:sparql [ sh:message "blocked indexed descendant" ;
                sh:select "PREFIX ex: <http://example.org/> PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> SELECT $this WHERE { $this (ex:children/rdf:rest*/rdf:first)+ ?member . ?member ex:blocked true }" ] .
        "#).await.expect("install shape").ledger;
        let ledger = fluree
            .insert_turtle(
                ledger,
                r"
            @prefix ex: <http://example.org/> .
            ex:root a ex:Tree ; ex:children (ex:a ex:b) .
            ex:a ex:children (ex:leaf) . ex:b ex:blocked false .
        ",
            )
            .await
            .expect("seed compact lists")
            .ledger;
        let old_t = ledger.t();
        support::rebuild_and_publish_index(&fluree, name).await;
        let ledger = fluree.ledger(name).await.unwrap();
        let ledger = fluree
            .upsert(
                ledger,
                &json!({
                    "@context": {"ex": "http://example.org/"}, "@id": "ex:root",
                    "ex:children": {"@list": [{"@id": "ex:b"}]}
                }),
            )
            .await
            .expect("replace root list")
            .ledger;
        let current_t = ledger.t();
        support::rebuild_and_publish_index(&fluree, name).await;
        (old_t, current_t)
    };

    // No executor or ledger from the writer survives into this read.
    let fluree = open();
    let ledger = fluree.ledger(name).await.expect("reload from disk");
    assert_eq!(ledger.t(), current_t);
    assert!(
        !ledger.novelty.has_list_meta,
        "lists must come from the binary index"
    );
    let query = format!(
        "{PREFIXES}SELECT ?end WHERE {{ ex:root (ex:children/rdf:rest*/rdf:first)+ ?end }}"
    );
    for (at, expected) in [
        (current_t, json!([["ex:b"]])),
        (old_t, json!([["ex:a"], ["ex:b"], ["ex:leaf"]])),
    ] {
        let historical = fluree
            .graph(&format!("{name}@t:{at}"))
            .load()
            .await
            .expect("materialize exact revision");
        let rows = historical
            .db()
            .query(&fluree)
            .sparql(&query)
            .execution_options(QueryExecutionOptions::new().with_rdf_list_view(true))
            .execute()
            .await
            .expect("traverse persisted list revision")
            .to_jsonld(&ledger.snapshot)
            .unwrap();
        assert_eq!(
            support::normalize_rows(&rows),
            support::normalize_rows(&expected),
            "at t={at}"
        );
    }
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": {"ex": "http://example.org/"}, "@id": "ex:b", "ex:blocked": true
            }),
        )
        .await
        .expect_err("an indexed list descendant change must be rejected after restart");
    assert!(
        err.to_string()
            .contains("SHACL validation failed outside the transaction focus"),
        "{err}"
    );
    assert_eq!(
        fluree.ledger(name).await.unwrap().t(),
        current_t,
        "rejection must not commit"
    );
}
