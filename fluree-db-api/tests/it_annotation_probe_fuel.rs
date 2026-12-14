//! Annotation fanout must pay for candidates and buffered rows, even when
//! the aggregate above the probe returns just one row.
use crate::it_annotation_filter_pushdown::LanePin;
use crate::support;
use fluree_db_api::FlureeBuilder;
use serde_json::json;

use crate::support::span_capture;

async fn fixture(n: usize) -> (support::MemoryFluree, support::MemoryLedger) {
    let fluree = FlureeBuilder::memory().without_indexing().build_memory();
    let ledger = support::genesis_ledger(&fluree, "annotation-fuel:main");
    let nodes: Vec<_> = (0..n)
        .map(|i| {
            json!({
                "@id": format!("ex:s{i}"), "@graph": "ex:graph",
                "ex:edge": {"@id": "ex:object", "@annotation": {"@id": format!("ex:a{i}")}}
            })
        })
        .collect();
    let ledger = fluree
        .insert(
            ledger,
            &json!({
                "@context": {"ex": "http://example.org/"}, "@graph": nodes
            }),
        )
        .await
        .unwrap()
        .ledger;
    (fluree, ledger)
}

fn query(n: usize) -> String {
    let values = (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(" ");
    format!(
        "PREFIX ex: <http://example.org/>
        SELECT (COUNT(?s) AS ?count) WHERE {{
          VALUES ?driver {{ {values} }}
          ?s ex:edge ?o ~ ?ann .
        }}"
    )
}

#[tokio::test]
async fn annotation_fanout_enforces_fuel_limit() {
    let _lane = LanePin::natural();
    let (fluree, ledger) = fixture(256).await;
    let db = support::graphdb_from_ledger(&ledger).with_graph_id(
        ledger
            .snapshot
            .graph_registry
            .assigned_graph_id("http://example.org/graph")
            .unwrap(),
    );
    let result = db
        .query(&fluree)
        .sparql(&format!("# PRAGMA max-fuel: 20\n{}", query(256)))
        .execute_tracked()
        .await;
    assert!(
        result.is_err(),
        "65,536 candidates must exceed 20 fuel; got {result:?}"
    );
    let err = result.unwrap_err();
    assert!(err.error.to_lowercase().contains("fuel"), "{err:?}");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "scaling measurement; run with --ignored --nocapture"]
async fn annotation_fanout_measurement() {
    let _lane = LanePin::natural();
    for n in [256, 512, 1024] {
        let (fluree, ledger) = fixture(n).await;
        let (store, _guard) = span_capture::init_test_tracing();
        let db = support::graphdb_from_ledger(&ledger).with_graph_id(
            ledger
                .snapshot
                .graph_registry
                .assigned_graph_id("http://example.org/graph")
                .unwrap(),
        );
        let started = std::time::Instant::now();
        let r = db
            .query(&fluree)
            .sparql(&query(n))
            .execute_tracked()
            .await
            .unwrap();
        let elapsed = started.elapsed();
        assert_eq!(
            r.result["results"]["bindings"][0]["count"]["value"],
            (n * n).to_string()
        );
        let sweeps =
            store.find_events("annotation required-lane hash probe: maps built, base edges swept");
        assert_eq!(sweeps.len(), 1);
        assert_eq!(sweeps[0].fields["swept"], n.to_string());
        let events = store.find_events("annotation required-lane hash probe complete");
        assert_eq!(
            events.len(),
            1,
            "must run the hash lane: {:?}",
            store.find_events("annotation delegate gates")
        );
        println!(
            "size={n} fuel={:?} elapsed_ms={} probe={:?}",
            r.fuel,
            elapsed.as_millis(),
            events[0].fields
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn annotation_fanout_fuel_scales_with_work_on_both_surfaces() {
    let _lane = LanePin::natural();
    let n = 256;
    let (fluree, ledger) = fixture(n).await;
    let db = support::graphdb_from_ledger(&ledger).with_graph_id(
        ledger
            .snapshot
            .graph_registry
            .assigned_graph_id("http://example.org/graph")
            .unwrap(),
    );
    let json_query = json!({
        "@context": {"ex": "http://example.org/"},
        "select": ["(as (count ?s) ?count)"],
        "values": ["?driver", (0..n).collect::<Vec<_>>()],
        "where": {"@id": "?s", "ex:edge": {"@id": "?o", "@annotation": {"@id": "?ann"}}}
    });
    let (store, _guard) = span_capture::init_test_tracing();
    let sparql = db
        .query(&fluree)
        .sparql(&query(n))
        .execute_tracked()
        .await
        .unwrap();
    let jsonld = db
        .query(&fluree)
        .jsonld(&json_query)
        .execute_tracked()
        .await
        .unwrap();
    assert_eq!(
        sparql.result["results"]["bindings"][0]["count"]["value"],
        "65536"
    );
    assert_eq!(jsonld.result, json!([[65536]]));
    assert_eq!(
        store
            .find_events("annotation required-lane hash probe complete")
            .len(),
        2
    );
    for sweep in
        store.find_events("annotation required-lane hash probe: maps built, base edges swept")
    {
        assert_eq!(sweep.fields["swept"], n.to_string());
    }
    for fuel in [sparql.fuel.unwrap(), jsonld.fuel.unwrap()] {
        assert_eq!(fuel, 198.633);
        // Every edge candidate, reifier candidate, and buffered row costs 0.001.
        assert!(
            fuel >= 3.0 * (n * n) as f64 / 1000.0,
            "fanout charged only {fuel}"
        );
    }
    let mut limited = json_query;
    limited["opts"] = json!({"max-fuel": 20});
    let err = db
        .query(&fluree)
        .jsonld(&limited)
        .execute_tracked()
        .await
        .unwrap_err();
    assert!(err.error.to_lowercase().contains("fuel"), "{err:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_annotation_candidates_still_consume_fuel() {
    let _lane = LanePin::natural();
    let (fluree, ledger) = fixture(256).await;
    let db = support::graphdb_from_ledger(&ledger).with_graph_id(
        ledger
            .snapshot
            .graph_registry
            .assigned_graph_id("http://example.org/graph")
            .unwrap(),
    );
    let values = (0..256)
        .map(|i| format!("({i} ex:missing)"))
        .collect::<Vec<_>>()
        .join(" ");
    let query = format!(
        "PREFIX ex: <http://example.org/>
        SELECT (COUNT(?s) AS ?count) WHERE {{
            VALUES (?driver ?o) {{ {values} }}
            ?s ex:edge ?o ~ ?ann .
        }}"
    );
    let (store, _guard) = span_capture::init_test_tracing();
    let r = db
        .query(&fluree)
        .sparql(&query)
        .execute_tracked()
        .await
        .unwrap();
    assert_eq!(r.result["results"]["bindings"][0]["count"]["value"], "0");
    assert!(store.has_event("annotation required-lane hash probe complete"));
    assert_eq!(r.fuel, Some(67.561));
    assert!(
        r.fuel.unwrap() >= 65.536,
        "all 65,536 rejected candidates must be charged"
    );
    let err = db
        .query(&fluree)
        .sparql(&format!("# PRAGMA max-fuel: 20\n{query}"))
        .execute_tracked()
        .await
        .unwrap_err();
    assert!(err.error.to_lowercase().contains("fuel"), "{err:?}");
}

/// Default-graph, sealed-arena fixture. Padding keeps annotation-first
/// enumeration cheaper than sweeping all base edges for an unbound predicate.
async fn indexed_fixture(
    n: usize,
    reifiers_per_edge: usize,
) -> (support::MemoryFluree, support::MemoryLedger) {
    let fluree = FlureeBuilder::memory()
        .with_ledger_cache_config(fluree_db_api::LedgerManagerConfig::default())
        .build_memory();
    let (local, handle) = support::start_background_indexer_with_attachments(
        &fluree,
        fluree_db_indexer::IndexerConfig::default(),
    );
    let ledger = local
        .run_until(async {
            let id = "annotation-fuel-indexed:main";
            let nodes: Vec<_> = (0..n)
                .flat_map(|i| (0..reifiers_per_edge).map(move |j| (i, j)))
                .map(|(i, j)| {
                    json!({
                        "@id": format!("ex:s{i}"),
                        "ex:padding": (0..16).collect::<Vec<_>>(),
                        "ex:edge": {"@id": "ex:object", "@annotation": {
                            "@id": if reifiers_per_edge == 1 { format!("ex:a{i}") } else { format!("ex:a{i}_{j}") }, "ex:q": 1
                        }}
                    })
                })
                .collect();
            let after = fluree
                .insert(
                    support::genesis_ledger(&fluree, id),
                    &json!({
                        "@context": {"ex": "http://example.org/"}, "@graph": nodes
                    }),
                )
                .await
                .unwrap();
            fluree.ledger_cached(id).await.unwrap();
            support::trigger_index_and_wait(&handle, id, after.receipt.t).await;
            support::wait_for_index_application(&fluree, id, after.receipt.t).await;
            fluree.ledger(id).await.unwrap()
        })
        .await;
    assert!(ledger.snapshot.annotation_index.is_some());
    let db = support::graphdb_from_ledger(&ledger);
    assert!(db.as_graph_db_ref().overlay.is_effectively_empty());
    (fluree, ledger)
}

#[tokio::test(flavor = "current_thread")]
async fn indexed_annotation_forward_and_reverse_fuel() {
    let _lane = LanePin::natural();
    let n = 512;
    let (fluree, ledger) = indexed_fixture(n, 1).await;
    let db = support::graphdb_from_ledger(&ledger);
    let subjects = (0..n)
        .map(|i| format!("ex:s{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let queries = [
        (
            "arena",
            format!(
                "PREFIX ex: <http://example.org/>
            SELECT (COUNT(?ann) AS ?count) WHERE {{
                VALUES ?s {{ {subjects} }} ?s ex:edge ?o ~ ?ann .
            }}"
            ),
        ),
        (
            "enumerate",
            "PREFIX ex: <http://example.org/>
            SELECT (COUNT(?s) AS ?count) (COUNT(?p) AS ?predicates) (COUNT(?o) AS ?objects)
            WHERE { << ?s ?p ?o >> ex:q ?x }"
                .to_owned(),
        ),
    ];
    for (lane, query) in queries {
        let (store, _guard) = span_capture::init_test_tracing();
        let result = db
            .query(&fluree)
            .sparql(&query)
            .execute_tracked()
            .await
            .unwrap();
        assert_eq!(
            result.result["results"]["bindings"][0]["count"]["value"],
            n.to_string()
        );
        let events = store.find_events("annotation delegate lane");
        assert!(
            events.iter().any(|event| event.fields["lane"] == lane),
            "{lane}: {events:?}"
        );
        let fuel = result.fuel.unwrap();
        assert!(fuel >= 3.0 * n as f64 / 1000.0, "{lane}: {fuel}");
        assert_eq!(fuel, if lane == "arena" { 4.113 } else { 3.093 }, "{lane}");
        let err = db
            .query(&fluree)
            .sparql(&format!("# PRAGMA max-fuel: 2\n{query}"))
            .execute_tracked()
            .await
            .unwrap_err();
        assert!(err.error.to_lowercase().contains("fuel"), "{lane}: {err:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn annotation_optional_relationship_value_fuel() {
    use fluree_db_api::QueryExecutionOptions;
    use fluree_db_core::tracking::{Tracker, TrackingOptions};
    let _lane = LanePin::natural();
    let (fluree, ledger) = indexed_fixture(1, 128).await;
    let db = support::graphdb_from_ledger(&ledger);
    // Repeated bound-edge probes amplify optional work while sharing one
    // sidecar build, leaving a wide gap around the fuel refusal threshold.
    let query = "MATCH (s)-[:`http://example.org/edge`]->(o)
        WHERE id(s) = 'http://example.org/s0'
        WITH s, o UNWIND range(0, 511) AS driver
        MATCH (s)-[r:`http://example.org/edge`]->(o) RETURN r";
    let (store, _guard) = span_capture::init_test_tracing();
    let tracker = Tracker::new(TrackingOptions {
        track_fuel: true,
        ..Default::default()
    });
    let result = fluree
        .query_cypher_with_tracker(
            &db,
            query,
            None,
            &QueryExecutionOptions::default(),
            &tracker,
        )
        .await
        .unwrap();
    assert_eq!(result.row_count(), 512 * 128);
    assert!(
        store.has_event("annotation value-only optional batched probe complete"),
        "{:?}",
        store.find_events("annotation delegate lane")
    );
    let fuel = tracker.current_micro_fuel().unwrap();
    assert!(fuel >= 2 * 512 * 128, "optional probes and output: {fuel}");
    assert_eq!(fuel, 154_291);
    let tracker = Tracker::new(TrackingOptions {
        track_fuel: true,
        max_fuel: Some(80_000),
        ..Default::default()
    });
    let err = fluree
        .query_cypher_with_tracker(
            &db,
            query,
            None,
            &QueryExecutionOptions::default(),
            &tracker,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().to_lowercase().contains("fuel"), "{err:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn annotation_optional_bound_edge_fuel() {
    let _lane = LanePin::natural();
    let (fluree, ledger) = indexed_fixture(1, 128).await;
    let db = support::graphdb_from_ledger(&ledger);
    let values = std::iter::repeat_n("(ex:s0 ex:object)", 512)
        .collect::<Vec<_>>()
        .join(" ");
    let query = format!(
        "PREFIX ex: <http://example.org/>
        SELECT (COUNT(?ann) AS ?count) WHERE {{
            VALUES (?s ?o) {{ {values} }}
            OPTIONAL {{ ?s ex:edge ?o ~ ?ann }}
        }}"
    );
    let (store, _guard) = span_capture::init_test_tracing();
    let result = db
        .query(&fluree)
        .sparql(&query)
        .execute_tracked()
        .await
        .unwrap();
    assert_eq!(
        result.result["results"]["bindings"][0]["count"]["value"],
        "65536"
    );
    assert!(store.has_event("annotation value-only optional batched probe complete"));
    let fuel = result.fuel.unwrap();
    assert!(fuel >= 1.0 + 2.0 * 512.0 * 128.0 / 1000.0);
    assert_eq!(fuel, 134.289);
    let err = db
        .query(&fluree)
        .sparql(&format!("# PRAGMA max-fuel: 80\n{query}"))
        .execute_tracked()
        .await
        .unwrap_err();
    assert!(err.error.to_lowercase().contains("fuel"), "{err:?}");
}
