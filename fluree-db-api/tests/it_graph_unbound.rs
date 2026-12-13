//! A GRAPH join must retain values supplied for previously unbound columns.
#![cfg(feature = "native")]

use crate::support::{
    genesis_ledger_for_fluree, normalize_rows, query_jsonld, query_sparql,
    start_background_indexer_local, trigger_index_and_wait_outcome, wait_for_index_application,
};
use fluree_db_api::{FlureeBuilder, LedgerManagerConfig};
use serde_json::json;

async fn check_case(case: &str) {
    let missing = "OPTIONAL { ex:a ex:missing ?reader }";
    let error = "VALUES ?v { \"x\" } BIND(IRI(?v + 1) AS ?reader)";
    let graph = "GRAPH ex:shared { ?reader ex:person ?o }";
    let triple = json!({"@id": "?reader", "ex:person": "?o"});
    let graph_json = json!(["graph", "ex:shared", triple]);
    let missing_json = json!(["optional", {"@id": "ex:a", "ex:missing": "?reader"}]);
    let values_json = json!(["values", ["?v", ["x"]]]);
    let error_json = json!(["bind", "?reader", "(iri (+ ?v 1))"]);
    let both = json!([["ex:u1", "ex:p1"], ["ex:u2", "ex:p2"]]);
    let (body, patterns, expected) = match case {
        "optional" => (
            format!("{missing} {graph}"),
            json!([missing_json, graph_json]),
            both,
        ),
        "bind" => (
            format!("{error} {graph}"),
            json!([values_json, error_json, graph_json]),
            both,
        ),
        "variable" => (
            format!("{error} GRAPH ?g {{ ?reader ex:person ?o }}"),
            json!([values_json, error_json, ["graph", "?g", triple]]),
            both,
        ),
        "union" => (
            format!("{error} {{ {graph} }} UNION {{ ?reader ex:missing ?o }}"),
            json!([values_json, error_json, ["union", [graph_json], [{"@id":"?reader", "ex:missing":"?o"}]]]),
            both,
        ),
        "optional_default" => (
            format!("{missing} ?reader ex:role ?o"),
            json!([missing_json, {"@id":"?reader", "ex:role":"?o"}]),
            json!([["ex:u1", "ex:r1"], ["ex:u2", "ex:r2"]]),
        ),
        "bind_default" => (
            format!("{error} ?reader ex:role ?o"),
            json!([values_json, error_json, {"@id":"?reader", "ex:role":"?o"}]),
            json!([["ex:u1", "ex:r1"], ["ex:u2", "ex:r2"]]),
        ),
        "bound" => (
            format!("VALUES ?v {{ \"http://example.org/u1\" }} BIND(IRI(?v) AS ?reader) {graph}"),
            json!([
                ["values", ["?v", ["http://example.org/u1"]]],
                ["bind", "?reader", "(iri ?v)"],
                graph_json
            ]),
            json!([["ex:u1", "ex:p1"]]),
        ),
        "partial_undef" => (
            format!("VALUES ?reader {{ ex:u1 UNDEF }} {graph}"),
            json!([["values", ["?reader", [{"@id":"ex:u1"}, null]]], graph_json]),
            json!([["ex:u1", "ex:p1"], ["ex:u1", "ex:p1"], ["ex:u2", "ex:p2"]]),
        ),
        _ => unreachable!(),
    };
    let sparql = format!("PREFIX ex: <http://example.org/> SELECT ?reader ?o WHERE {{ {body} }}");
    let jsonld = json!({"@context": {"ex":"http://example.org/"}, "select":["?reader","?o"], "where": patterns});
    let expected = normalize_rows(&expected);
    let fluree = FlureeBuilder::memory()
        .with_ledger_cache_config(LedgerManagerConfig::default())
        .build_memory();
    let ledger_id = format!("graph-unbound-{case}:main");
    let (local, handle) = start_background_indexer_local(
        fluree.backend().clone(),
        fluree.nameservice_mode().publisher_arc().unwrap(),
        fluree_db_indexer::IndexerConfig::small(),
    );
    local
        .run_until(async move {
            let mut ledger = fluree
                .stage_owned(genesis_ledger_for_fluree(&fluree, &ledger_id))
                .upsert_turtle(
                    "@prefix ex: <http://example.org/> .
                ex:a ex:marker true .
                ex:u1 ex:role ex:r1 . ex:u2 ex:role ex:r2 .
                GRAPH ex:shared { ex:u1 ex:person ex:p1 . ex:u2 ex:person ex:p2 . }",
                )
                .execute()
                .await
                .expect("seed")
                .ledger;
            let mut failures = Vec::new();
            for indexed in [false, true] {
                if indexed {
                    trigger_index_and_wait_outcome(&handle, &ledger_id, ledger.t()).await;
                    wait_for_index_application(&fluree, &ledger_id, ledger.t()).await;
                    let view = fluree.db(&ledger_id).await.unwrap();
                    assert!(
                        view.binary_store().is_some(),
                        "must test an installed index"
                    );
                    ledger = fluree.ledger(&ledger_id).await.unwrap();
                }
                for (surface, result) in [
                    ("SPARQL", query_sparql(&fluree, &ledger, &sparql).await),
                    ("JSON-LD", query_jsonld(&fluree, &ledger, &jsonld).await),
                ] {
                    let result = result
                        .expect("query")
                        .to_jsonld(&ledger.snapshot)
                        .expect("format");
                    let actual = normalize_rows(&result);
                    if actual != expected {
                        failures.push(format!(
                            "{surface} indexed={indexed}: expected {expected:?}, got {actual:?}"
                        ));
                    }
                }
            }
            assert!(failures.is_empty(), "{case}:\n{}", failures.join("\n"));
        })
        .await;
}

#[tokio::test]
async fn graph_fills_optional_unbound() {
    check_case("optional").await;
}
#[tokio::test]
async fn graph_fills_erroring_bind() {
    check_case("bind").await;
}
#[tokio::test]
async fn variable_graph_fills_erroring_bind() {
    check_case("variable").await;
}
#[tokio::test]
async fn union_graph_fills_erroring_bind() {
    check_case("union").await;
}
#[tokio::test]
async fn default_graph_fills_optional_unbound() {
    check_case("optional_default").await;
}
#[tokio::test]
async fn default_graph_fills_erroring_bind() {
    check_case("bind_default").await;
}
#[tokio::test]
async fn graph_preserves_bound_parent() {
    check_case("bound").await;
}
#[tokio::test]
async fn graph_fills_partial_undef() {
    check_case("partial_undef").await;
}
