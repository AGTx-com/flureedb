//! Bug 10: an EXISTS build must not evaluate BIND without its row inputs.

use crate::support::{genesis_ledger, normalize_rows, query_jsonld, query_sparql, MemoryLedger};
use fluree_db_api::FlureeBuilder;
use serde_json::json;

const BIND_GRAPH: &str = r#"BIND(IRI(CONCAT("http://example.org/members/",
    STRAFTER(STR(?w), "http://example.org/ns/"))) AS ?g)"#;

async fn seed(fluree: &fluree_db_api::Fluree, id: &str) -> MemoryLedger {
    fluree
        .stage_owned(genesis_ledger(fluree, id))
        .upsert_turtle(
            r"@prefix ex: <http://example.org/ns/> .
            ex:doc1 ex:workspace ex:ws1 .
            ex:doc2 ex:workspace ex:ws2 .
            ex:bob a ex:User .
            ex:alice a ex:User .
            ex:dana a ex:User .
            GRAPH <http://example.org/members/ws1> {
                ex:bob ex:memberOf ex:ws1 .
                ex:alice ex:memberOf ex:ws2 .
            }
            GRAPH <http://example.org/members/ws2> {
                ex:alice ex:memberOf ex:ws2, ex:ws1 .
            }",
        )
        .execute()
        .await
        .expect("seed named graphs")
        .ledger
}

async fn check_query(negated: bool, jsonld: bool) {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = seed(&fluree, "exists-bind-graph:main").await;
    let keyword = if negated { "NOT EXISTS" } else { "EXISTS" };
    let expected = if negated {
        json!([["ex:alice", "ex:doc1"], ["ex:bob", "ex:doc2"]])
    } else {
        json!([["ex:alice", "ex:doc2"], ["ex:bob", "ex:doc1"]])
    };
    // The inner triple produces ?w, but only AFTER BIND needs its value.
    // Memberships in the wrong graph must not count as matches.
    if !jsonld {
        let query = format!(
            "PREFIX ex: <http://example.org/ns/> SELECT ?u ?d WHERE {{
          VALUES ?u {{ ex:bob ex:alice }} ?d ex:workspace ?w
          FILTER {keyword} {{ {BIND_GRAPH} GRAPH ?g {{ ?u ex:memberOf ?w }} }}
        }}"
        );
        let rows = query_sparql(&fluree, &ledger, &query)
            .await
            .unwrap()
            .to_jsonld(&ledger.snapshot)
            .unwrap();
        assert_eq!(normalize_rows(&rows), normalize_rows(&expected));

        return;
    }

    let query = json!({
        "@context": {"ex": "http://example.org/ns/"},
        "select": ["?u", "?d"],
        "values": ["?u", [{"@id": "ex:bob"}, {"@id": "ex:alice"}]],
        "where": [
            {"@id": "?d", "ex:workspace": "?w"},
            [if negated { "not-exists" } else { "exists" },
                ["bind", "?g", "(iri (concat \"http://example.org/members/\" (strafter (str ?w) \"http://example.org/ns/\")))"],
                ["graph", "?g", {"@id": "?u", "ex:memberOf": "?w"}]]
        ]
    });
    let rows = query_jsonld(&fluree, &ledger, &query)
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(normalize_rows(&rows), normalize_rows(&expected));
}

#[tokio::test]
async fn exists_computed_graph_matches_only_the_rows_own_graph() {
    check_query(false, false).await;
}

#[tokio::test]
async fn not_exists_computed_graph_excludes_matching_rows() {
    check_query(true, false).await;
}

#[tokio::test]
async fn jsonld_exists_computed_graph_matches_only_the_rows_own_graph() {
    check_query(false, true).await;
}

#[tokio::test]
async fn jsonld_not_exists_computed_graph_excludes_matching_rows() {
    check_query(true, true).await;
}

async fn check_policy(negated: bool) {
    let fluree = FlureeBuilder::memory().build_memory();
    let id = "exists-bind-graph-policy:main";
    let ledger = seed(&fluree, id).await;
    let keyword = if negated { "NOT EXISTS" } else { "EXISTS" };
    let bind = BIND_GRAPH.replace("?w", "$value");
    let condition = format!(
        "PREFIX ex: <http://example.org/ns/> ASK {{ FILTER {keyword} {{
          {bind} GRAPH ?g {{ $identity ex:memberOf $value }} }} }}"
    );
    for (identity, granted, refused) in [
        ("bob", json!(["ex:doc1"]), json!(["ex:doc2"])),
        ("alice", json!(["ex:doc2"]), json!(["ex:doc1"])),
        ("dana", json!([]), json!(["ex:doc1", "ex:doc2"])),
    ] {
        let query = json!({
            "@context": {"ex": "http://example.org/ns/", "f": "https://ns.flur.ee/db#"},
            "from": id,
            "opts": {
                "identity": format!("http://example.org/ns/{identity}"),
                "default-allow": false,
                "policy": [{
                    "@id": "ex:rule", "@type": "f:AccessPolicy",
                    "f:action": "f:view", "f:required": true,
                    "f:onProperty": [{"@id": "http://example.org/ns/workspace"}],
                    "f:query": {"@type": "f:sparql", "@value": condition}
                }]
            },
            "select": "?d",
            "where": {"@id": "?d", "ex:workspace": "?w"}
        });
        let rows = fluree
            .query_connection(&query)
            .await
            .unwrap()
            .to_jsonld(&ledger.snapshot)
            .unwrap();
        let expected = if negated { refused } else { granted };
        assert_eq!(
            normalize_rows(&rows),
            normalize_rows(&expected),
            "{keyword}: {identity}"
        );
    }
}

#[tokio::test]
async fn exists_computed_graph_policy_grants_only_members() {
    check_policy(false).await;
}

#[tokio::test]
async fn not_exists_computed_graph_policy_refuses_members() {
    check_policy(true).await;
}

#[tokio::test]
async fn computed_graph_in_union_retains_correlation() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = seed(&fluree, "exists-bind-graph-union:main").await;
    let query = format!(
        "PREFIX ex: <http://example.org/ns/> SELECT ?u ?d WHERE {{
          VALUES ?u {{ ex:bob ex:alice }} ?d ex:workspace ?w
          FILTER EXISTS {{ {{ {BIND_GRAPH} GRAPH ?g {{ ?u ex:memberOf ?w }} }}
                          UNION {{ FILTER(false) }} }} }}"
    );
    let rows = query_sparql(&fluree, &ledger, &query)
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        normalize_rows(&rows),
        normalize_rows(&json!([["ex:alice", "ex:doc2"], ["ex:bob", "ex:doc1"]]))
    );
}

#[tokio::test]
async fn optional_absence_rewrite_seeds_computed_graph() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = seed(&fluree, "exists-bind-graph-optional:main").await;
    let query = format!(
        "PREFIX ex: <http://example.org/ns/> SELECT ?u ?d WHERE {{
          VALUES ?u {{ ex:bob ex:alice }} ?d ex:workspace ?w
          OPTIONAL {{ {BIND_GRAPH} GRAPH ?g {{ ?u ex:memberOf ?w }} BIND(true AS ?matched) }}
          FILTER(!BOUND(?matched)) }}"
    );
    let rows = query_sparql(&fluree, &ledger, &query)
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        normalize_rows(&rows),
        normalize_rows(&json!([["ex:alice", "ex:doc1"], ["ex:bob", "ex:doc2"]]))
    );
}

#[tokio::test]
async fn minus_computed_graph_keeps_independent_evaluation() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = seed(&fluree, "exists-bind-graph-minus:main").await;
    let query = format!(
        "PREFIX ex: <http://example.org/ns/> SELECT ?u ?d WHERE {{
          VALUES ?u {{ ex:bob ex:alice }} ?d ex:workspace ?w
          MINUS {{ {BIND_GRAPH} GRAPH ?g {{ ?u ex:memberOf ?w }} }} }}"
    );
    let rows = query_sparql(&fluree, &ledger, &query)
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    // Unlike EXISTS, MINUS does not substitute the outer row. Its BIND
    // has no ?w input, so the right side is empty and removes no rows.
    assert_eq!(
        normalize_rows(&rows),
        normalize_rows(&json!([
            ["ex:alice", "ex:doc1"],
            ["ex:alice", "ex:doc2"],
            ["ex:bob", "ex:doc1"],
            ["ex:bob", "ex:doc2"]
        ]))
    );
}

#[tokio::test]
async fn exists_graph_computed_from_nested_exists_uses_outer_row() {
    let fluree = FlureeBuilder::memory().build_memory();
    let ledger = seed(&fluree, "exists-bind-graph-expression:main").await;
    let query = r#"PREFIX ex: <http://example.org/ns/> SELECT ?u ?d WHERE {
        VALUES ?u { ex:bob ex:alice } ?d ex:workspace ?w
        FILTER EXISTS {
            BIND(IF(EXISTS { FILTER(?w = ex:ws1) },
                IRI("http://example.org/members/ws1"),
                IRI("http://example.org/members/ws2")) AS ?g)
            GRAPH ?g { ?u ex:memberOf ?w }
        }
    }"#;
    let rows = query_sparql(&fluree, &ledger, query)
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        normalize_rows(&rows),
        normalize_rows(&json!([["ex:alice", "ex:doc2"], ["ex:bob", "ex:doc1"]]))
    );
}
