//! Whole-graph class targets must agree with transaction-time applicability.
#![cfg(all(feature = "native", feature = "shacl"))]

use fluree_db_api::validate::ValidateOptions;
use fluree_db_api::{Fluree, FlureeBuilder};
use fluree_db_core::{compute_schema_hierarchy_with_overlay, GraphDbRef};
use fluree_db_shacl::ShaclEngine;

const PREFIXES: &str = r"
@prefix ex: <http://example.org/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix f: <https://ns.flur.ee/db#> .
";
const LEDGER: &str = "class-targets:main";
const GRAPH: &str = "http://example.org/graph-a";
const SHAPES: &str = r"
ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;
  sh:property [ sh:path ex:name ; sh:minCount 1 ; sh:maxLength 3 ] .
ex:Child rdfs:subClassOf ex:Person .
ex:Grandchild rdfs:subClassOf ex:Child .
";
const DATA: &str = r#"GRAPH ex:graph-a {
  ex:descendant a ex:Grandchild ; ex:name "abc" .
  ex:unrelated a ex:Other .
}"#;
const LIST_SELF: &str = r"
ex:validation f:additionalDataSource [ a f:GraphRef ;
  f:graphSource [ f:graphSelector ex:graph-a ] ] .
";

async fn write(fluree: &Fluree, data: &str) -> fluree_db_api::Result<()> {
    fluree
        .graph(LEDGER)
        .transact()
        .upsert_turtle(&format!("{PREFIXES}{data}"))
        .commit()
        .await
        .map(|_| ())
}

async fn setup(shapes: &str, seed: &str, config: &str, shapes_graph: &str) -> Fluree {
    let fluree = FlureeBuilder::memory().build_memory();
    fluree.create_ledger("class-targets").await.unwrap();
    write(
        &fluree,
        &format!(
            "{shapes}{seed}
            GRAPH <urn:fluree:class-targets:main#config> {{
              ex:config a f:LedgerConfig ; f:shaclDefaults ex:validation .
              ex:validation f:shaclEnabled true ; f:validationMode f:ValidationReject ;
                f:shapesSource [ a f:GraphRef ;
                  f:graphSource [ f:graphSelector {shapes_graph} ] ] .
              {config}
            }}"
        ),
    )
    .await
    .unwrap();
    fluree
}

async fn assert_targets(fluree: &Fluree, conforms: bool, listed: bool) {
    // This is the API used by `fluree validate --graph`.
    let report = fluree
        .validate_ledger(
            LEDGER,
            &ValidateOptions {
                graph: Some(GRAPH.to_string()),
                ..ValidateOptions::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(report.conforms, conforms, "CLI validation path: {report:?}");
    if !conforms {
        assert_eq!(report.results.len(), 1, "{report:?}");
        assert_eq!(report.results[0].focus_node, "http://example.org/unrelated");
        assert!(report.results[0]
            .constraint_component
            .ends_with("MinCountConstraintComponent"));
    }

    // Exercise the engine directly as well, with the same current hierarchy
    // supplied by the API. All these fixtures remain entirely in novelty.
    let ledger = fluree.ledger(LEDGER).await.unwrap();
    assert_eq!(ledger.snapshot.t, 0, "fixture must remain unindexed");
    let snapshot = &ledger.snapshot;
    let overlay = ledger.novelty.as_ref();
    let hierarchy = compute_schema_hierarchy_with_overlay(snapshot, overlay, ledger.t())
        .await
        .unwrap();
    let schema = GraphDbRef::new(snapshot, 0, overlay, ledger.t());
    let g_id = snapshot.graph_registry.assigned_graph_id(GRAPH).unwrap();
    let data = GraphDbRef::new(snapshot, g_id, overlay, ledger.t());
    let engine = ShaclEngine::from_dbs_with_hierarchy(&[schema], LEDGER, hierarchy)
        .await
        .unwrap()
        .with_additional_data_graphs(std::collections::HashMap::from([(
            g_id,
            if listed { vec![g_id] } else { vec![] },
        )]));
    let all = engine.validate_all(data).await.unwrap();
    assert_eq!(all.conforms, conforms, "whole graph: {all:?}");
    let node = snapshot.encode_iri("http://example.org/unrelated").unwrap();
    let class = snapshot.encode_iri("http://example.org/Other").unwrap();
    let single = engine
        .validate_node(data, &node, &[class], None, None)
        .await
        .unwrap();
    assert_eq!(single.conforms, conforms, "single record: {single:?}");
    assert_eq!(all.results.len(), single.results.len());
}

#[tokio::test]
async fn unlisted_subclass_does_not_expand_class_targets() {
    let fluree = setup(SHAPES, "", "", "f:defaultGraph").await;
    write(
        &fluree,
        &format!("{DATA} GRAPH ex:graph-a {{ ex:Other rdfs:subClassOf ex:Person . }}"),
    )
    .await
    .expect("an unlisted data graph cannot extend the target hierarchy");
    assert_targets(&fluree, true, false).await;
}

#[tokio::test]
async fn self_listed_subclass_does_not_expand_class_targets() {
    // Listed graphs extend sh:class membership, not targeting (stock docs:
    // reference/compatibility.md, guides/cookbook-shacl.md).
    let fluree = setup(SHAPES, "", LIST_SELF, "f:defaultGraph").await;
    write(
        &fluree,
        &format!("{DATA} GRAPH ex:graph-a {{ ex:Other rdfs:subClassOf ex:Person . }}"),
    )
    .await
    .unwrap();
    assert_targets(&fluree, true, true).await;
}

#[tokio::test]
async fn other_listed_graph_does_not_expand_class_targets() {
    let fluree = setup(
        SHAPES,
        "GRAPH ex:catalog { ex:Other rdfs:subClassOf ex:Person . }",
        "ex:validation f:additionalDataSource [ a f:GraphRef ;
          f:graphSource [ f:graphSelector ex:catalog ] ] .",
        "f:defaultGraph",
    )
    .await;
    write(&fluree, DATA).await.unwrap();
    assert_targets(&fluree, true, false).await;
}

#[tokio::test]
async fn committed_novelty_schema_expands_targets_and_rejects_writes() {
    let fluree = setup(SHAPES, DATA, "", "f:defaultGraph").await;
    // No index build: this later schema commit must update the hierarchy.
    write(&fluree, "ex:Other rdfs:subClassOf ex:Child .")
        .await
        .unwrap();
    assert_targets(&fluree, false, false).await;
    let error = write(
        &fluree,
        "GRAPH ex:graph-a { ex:unrelated ex:changed true . }",
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("SHACL"), "{error}");
}

#[tokio::test]
async fn implicit_class_targets_ignore_unlisted_subclasses() {
    let shapes = SHAPES.replace(
        "ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;",
        "ex:Person a sh:NodeShape, rdfs:Class ;",
    );
    let fluree = setup(&shapes, "", "", "f:defaultGraph").await;
    write(
        &fluree,
        &format!("{DATA} GRAPH ex:graph-a {{ ex:Other rdfs:subClassOf ex:Person . }}"),
    )
    .await
    .unwrap();
    assert_targets(&fluree, true, false).await;
}

#[tokio::test]
async fn vocabulary_graph_does_not_expand_class_targets() {
    let shapes = format!("GRAPH ex:vocabulary {{ {SHAPES} ex:Other rdfs:subClassOf ex:Person . }}");
    let fluree = setup(&shapes, "", "", "ex:vocabulary").await;
    write(&fluree, DATA).await.unwrap();
    let report = fluree
        .validate_ledger(
            LEDGER,
            &ValidateOptions {
                graph: Some(GRAPH.to_string()),
                ..ValidateOptions::default()
            },
        )
        .await
        .unwrap();
    assert!(report.conforms, "{report:?}");
}

#[tokio::test]
async fn class_membership_keeps_listed_graph_subclasses() {
    let shapes = r"
      ex:HolderShape a sh:NodeShape ; sh:targetClass ex:Holder ;
        sh:property [ sh:path ex:item ; sh:class ex:Person ] .
    ";
    for (config, expected) in [("", false), (LIST_SELF, true)] {
        let fluree = setup(shapes, "", config, "f:defaultGraph").await;
        write(
            &fluree,
            "GRAPH ex:graph-a {
          ex:Other rdfs:subClassOf ex:Person . ex:unrelated a ex:Other .
        }",
        )
        .await
        .unwrap();
        let result = write(
            &fluree,
            "GRAPH ex:graph-a {
          ex:holder a ex:Holder ; ex:item ex:unrelated .
        }",
        )
        .await;
        assert_eq!(result.is_ok(), expected, "{result:?}");
        if let Err(error) = result {
            assert!(error.to_string().contains("SHACL"), "{error}");
        }
    }
}

#[tokio::test]
async fn subproperty_targets_already_agree_on_schema_scope() {
    for target in ["sh:targetSubjectsOf", "sh:targetObjectsOf"] {
        for schema_graph in [true, false] {
            let shapes = format!(
                "ex:Shape a sh:NodeShape ; {target} ex:parent ;
              sh:property [ sh:path ex:name ; sh:minCount 1 ] ."
            );
            let edge = "ex:child rdfs:subPropertyOf ex:parent .";
            let schema = if schema_graph {
                edge.to_string()
            } else {
                format!("GRAPH ex:graph-a {{ {edge} }}")
            };
            let seed = format!("{schema} GRAPH ex:graph-a {{ ex:subject ex:child ex:object . }}");
            let fluree = setup(&shapes, &seed, LIST_SELF, "f:defaultGraph").await;
            let report = fluree
                .validate_ledger(
                    LEDGER,
                    &ValidateOptions {
                        graph: Some(GRAPH.to_string()),
                        ..ValidateOptions::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(report.conforms, !schema_graph, "{target}: {report:?}");
            let result = write(&fluree, "GRAPH ex:graph-a { ex:next ex:child ex:last . }").await;
            assert_eq!(result.is_ok(), !schema_graph, "{target}: {result:?}");
            if let Err(error) = result {
                assert!(error.to_string().contains("SHACL"), "{error}");
            }
        }
    }
}

#[tokio::test]
async fn whole_graph_uses_the_same_pretransaction_hierarchy_as_single_node() {
    let fluree = setup(SHAPES, "", "", "f:defaultGraph").await;
    let base = fluree.ledger(LEDGER).await.unwrap();
    let hierarchy =
        compute_schema_hierarchy_with_overlay(&base.snapshot, base.novelty.as_ref(), base.t())
            .await
            .unwrap();
    let schema = GraphDbRef::new(&base.snapshot, 0, base.novelty.as_ref(), base.t());
    let engine = ShaclEngine::from_dbs_with_hierarchy(&[schema], LEDGER, hierarchy)
        .await
        .unwrap();

    // A transaction checks targets against the committed hierarchy. Retain
    // that engine and give it the post-state, as staged validation does.
    write(
        &fluree,
        "ex:Other rdfs:subClassOf ex:Person . ex:unrelated a ex:Other .",
    )
    .await
    .expect("same-transaction schema does not entail for targeting");
    let post = fluree.ledger(LEDGER).await.unwrap();
    let db = GraphDbRef::new(&post.snapshot, 0, post.novelty.as_ref(), post.t());
    let node = post
        .snapshot
        .encode_iri("http://example.org/unrelated")
        .unwrap();
    let class = post
        .snapshot
        .encode_iri("http://example.org/Other")
        .unwrap();
    assert!(
        engine
            .validate_node(db, &node, &[class], None, None)
            .await
            .unwrap()
            .conforms
    );
    let all = engine.validate_all(db).await.unwrap();
    assert!(
        all.conforms,
        "whole-graph discovery must use the same hierarchy: {all:?}"
    );

    // After commit, a newly resolved hierarchy must see the novelty edge.
    let report = fluree
        .validate_ledger(LEDGER, &ValidateOptions::default())
        .await
        .unwrap();
    assert!(
        !report.conforms,
        "committed novelty must expand targets: {report:?}"
    );
    assert_eq!(report.results.len(), 1);
}

#[tokio::test]
async fn whole_graph_write_ignores_unlisted_subclasses() {
    // A compound path selects whole-graph validation even without optional
    // targeted revalidation. The alternative still accepts ex:name "abc".
    let shapes = SHAPES.replace(
        "sh:path ex:name",
        "sh:path [ sh:alternativePath ( ex:name ex:label ) ]",
    );
    let fluree = setup(&shapes, "", "", "f:defaultGraph").await;
    write(
        &fluree,
        &format!("{DATA} GRAPH ex:graph-a {{ ex:Other rdfs:subClassOf ex:Person . }}"),
    )
    .await
    .expect("whole-graph writes must ignore an unlisted subclass edge");
    assert_targets(&fluree, true, false).await;
}
