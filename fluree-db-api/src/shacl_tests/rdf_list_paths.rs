//! SHACL reads the RDF graph of a compact list, including its single head.

use super::{create_shacl_ledger, shacl_context, shacl_violation_message};
use crate::{FlureeBuilder, LedgerState};
use serde_json::{json, Value};

const PREFIXES: &str = "PREFIX ex: <http://example.org/ns/>\nPREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n";

async fn install_shape(
    fluree: &crate::Fluree,
    name: &str,
    body: &str,
    core_cardinality: bool,
) -> LedgerState {
    let ledger = create_shacl_ledger(fluree, name).await.unwrap();
    let mut shape = json!({
        "@context": shacl_context(),
        "@id": "ex:TreeShape", "@type": "sh:NodeShape",
        "sh:targetClass": {"@id": "ex:Tree"},
        "sh:sparql": {
            "sh:message": "forbidden list member",
            "sh:select": format!("{PREFIXES}{body}")
        }
    });
    if core_cardinality {
        shape["sh:property"] = json!({
            "sh:path": {"@id": "ex:children"},
            "sh:minCount": 1, "sh:maxCount": 1
        });
    }
    fluree
        .upsert(ledger, &shape)
        .await
        .expect("install shape")
        .ledger
}

async fn assert_revision_unchanged(fluree: &crate::Fluree, name: &str, before: i64) {
    let reloaded = fluree.ledger(name).await.expect("reload after rejection");
    assert_eq!(
        reloaded.t(),
        before,
        "a rejected write must not advance the ledger"
    );
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&reloaded),
            &json!({
                "@context": shacl_context(),
                "select": "?revision",
                "where": {"@id": "ex:root", "ex:revision": "?revision"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&reloaded.snapshot)
        .unwrap();
    assert_eq!(rows, json!([1]), "the accepted revision remains visible");
}

async fn list_member_validation(core_cardinality: bool) {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = format!("shacl/rdf-list-members-{core_cardinality}:main");
    let ledger = install_shape(
        &fluree,
        &name,
        "SELECT $this WHERE { $this ex:children/rdf:rest*/rdf:first ?value . FILTER(?value < 0) }",
        core_cardinality,
    )
    .await;
    let tree = |members: Value, revision: i64| {
        json!({
            "@context": shacl_context(), "@id": "ex:root", "@type": "ex:Tree",
            "ex:children": {"@list": members}, "ex:revision": revision
        })
    };
    let ledger = fluree
        .upsert(ledger, &tree(json!([1, 2]), 1))
        .await
        .expect("two list members have one head and satisfy the constraint")
        .ledger;
    let before = ledger.t();
    let err = fluree
        .upsert(ledger, &tree(json!([1, -2]), 2))
        .await
        .expect_err("the second list member violates the SPARQL constraint");
    let message = shacl_violation_message(err);
    assert!(message.contains("forbidden list member"), "{message}");
    assert_revision_unchanged(&fluree, &name, before).await;
}

#[tokio::test]
async fn shacl_sparql_reads_rdf_list_members_and_rolls_back_invalid_mutation() {
    list_member_validation(false).await;
}

#[tokio::test]
async fn shacl_core_counts_one_list_head_while_sparql_checks_both_members() {
    list_member_validation(true).await;
}

#[tokio::test]
async fn shacl_sparql_checks_deep_cyclic_compound_paths_and_rolls_back() {
    for (case, first, second, path) in [
        (
            "sequence",
            "ex:children",
            "ex:children",
            "(ex:children/rdf:rest*/rdf:first)*",
        ),
        (
            "alternative",
            "ex:all",
            "ex:any",
            "((ex:all|ex:any)/rdf:rest*/rdf:first)+",
        ),
    ] {
        let fluree = FlureeBuilder::memory().build_memory();
        let name = format!("shacl/rdf-list-deep-{case}:main");
        let select = format!(
            "SELECT $this WHERE {{ $this {path} ?descendant . ?descendant ex:blocked true }}"
        );
        let ledger = install_shape(&fluree, &name, &select, false).await;
        let mut nodes = vec![json!({
            "@id": "ex:root", "@type": "ex:Tree", "ex:revision": 1,
            first: {"@list": [{"@id": "ex:n1"}, {"@id": "ex:side"}]}
        })];
        for depth in 1..=5 {
            let next = if depth == 5 {
                "ex:root".to_owned()
            } else {
                format!("ex:n{}", depth + 1)
            };
            let predicate = if depth % 2 == 0 { first } else { second };
            nodes.push(json!({
                "@id": format!("ex:n{depth}"),
                predicate: {"@list": [{"@id": next}]},
                "ex:blocked": false
            }));
        }
        let ledger = fluree
            .upsert(
                ledger,
                &json!({
                    "@context": shacl_context(), "@graph": nodes
                }),
            )
            .await
            .expect("a deep cyclic tree with no blocked member conforms")
            .ledger;
        let before = ledger.t();
        // Touch the target as well as the deep descendant: this tests graph
        // traversal, without depending on reverse target-dependency discovery.
        let err = fluree
            .upsert(
                ledger,
                &json!({
                    "@context": shacl_context(), "@graph": [
                        {"@id": "ex:root", "ex:revision": 2},
                        {"@id": "ex:n5", "ex:blocked": true}
                    ]
                }),
            )
            .await
            .expect_err("a forbidden member five levels deep must reject the whole write");
        let message = shacl_violation_message(err);
        assert!(
            message.contains("forbidden list member"),
            "{case}: {message}"
        );
        assert_revision_unchanged(&fluree, &name, before).await;
    }
}

#[tokio::test]
async fn shacl_target_objects_of_list_uses_same_cell_in_core_and_sparql() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/rdf-list-target-head:main";
    let ledger = create_shacl_ledger(&fluree, name).await.unwrap();
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(),
                "@id": "ex:ListHeadShape", "@type": "sh:NodeShape",
                "sh:targetObjectsOf": {"@id": "ex:roots"},
                "sh:nodeKind": {"@id": "sh:BlankNode"},
                "sh:property": {
                    "sh:path": {"@list": [
                        {"sh:zeroOrMorePath": {"@id": "rdf:rest"}}, {"@id": "rdf:first"}
                    ]},
                    "sh:minCount": 2,
                    "sh:nodeKind": {"@id": "sh:IRI"},
                    "sh:message": "list members must be IRIs"
                },
                "sh:sparql": {
                    "sh:message": "blocked descendant from list head",
                    "sh:select": format!("{PREFIXES}SELECT $this WHERE {{ \
                        $this rdf:rest*/rdf:first/(ex:children/rdf:rest*/rdf:first)* ?descendant . \
                        ?descendant ex:blocked true }}")
                }
            }),
        )
        .await
        .expect("install head-target shape")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": [
                    {"@id": "ex:root", "ex:revision": 1,
                     "ex:roots": {"@list": [{"@id": "ex:a"}, {"@id": "ex:b"}]}},
                    {"@id": "ex:b", "ex:children": {"@list": [{"@id": "ex:c"}]}},
                    {"@id": "ex:c", "ex:blocked": false}
                ]
            }),
        )
        .await
        .expect("target is one blank list head with two IRI members")
        .ledger;
    let before = ledger.t();
    let err = fluree.upsert(ledger, &json!({
        "@context": shacl_context(), "@graph": [
            {"@id": "ex:root", "ex:revision": 2,
             "ex:roots": {"@list": [{"@id": "ex:a"}, {"@id": "ex:b"}, {"@id": "ex:extra"}]}},
            {"@id": "ex:c", "ex:blocked": true}
        ]
    })).await.expect_err("SPARQL must follow the very cell Core targets into the nested list");
    let message = shacl_violation_message(err);
    // The synthesized list head is not an explicitly staged subject or
    // asserted reference. Its validation result must therefore be redacted.
    assert!(
        message.contains("SHACL validation failed outside the transaction focus"),
        "{message}"
    );
    assert_revision_unchanged(&fluree, name, before).await;

    let ledger = fluree.ledger(name).await.unwrap();
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:root", "ex:revision": 2,
                "ex:roots": {"@list": [{"@id": "ex:a"}, 7]}
            }),
        )
        .await
        .expect_err("Core must also traverse from that cell and reject a literal member");
    let message = shacl_violation_message(err);
    // Core reports the same virtual head, so it follows the same privacy rule.
    assert!(
        message.contains("SHACL validation failed outside the transaction focus"),
        "{message}"
    );
    assert_revision_unchanged(&fluree, name, before).await;
}

#[tokio::test]
async fn shacl_sparql_revalidates_root_when_only_additional_data_changes() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/rdf-list-dependent-graph:main";
    let ledger = fluree.create_ledger(name).await.unwrap();
    let seed = format!(
        r#"
        @prefix ex: <http://example.org/ns/> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix f: <https://ns.flur.ee/db#> .

        ex:root a ex:Tree ; ex:revision 1 .
        ex:TreeShape a sh:NodeShape ; sh:targetSubjectsOf ex:signed ;
            sh:sparql [ sh:message "blocked member in configured data graph" ;
                sh:select "PREFIX ex: <http://example.org/ns/> PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> SELECT $this WHERE {{ $this (ex:children/rdf:rest*/rdf:first)+ ?member . ?member ex:blocked true }}" ] .

        GRAPH ex:data {{
            ex:root ex:children (ex:n1) . ex:n1 ex:children (ex:n2) .
            ex:n2 ex:children (ex:n3) . ex:n3 ex:children (ex:n4) .
            ex:n4 ex:children (ex:n5) . ex:n5 ex:blocked false .
        }}
        # This graph is deliberately outside the exact source selector.
        GRAPH ex:unrelated {{ ex:n5 ex:blocked true . }}

        GRAPH <urn:fluree:{name}#config> {{
            <urn:config:main> a f:LedgerConfig ; f:shaclDefaults <urn:config:shacl> .
            <urn:config:shacl> f:shaclEnabled true ;
                f:additionalDataSource <urn:config:data-ref> .
            <urn:config:data-ref> a f:GraphRef ; f:graphSource <urn:config:data-source> .
            <urn:config:data-source> f:graphSelector ex:data .
        }}
    "#
    );
    let ledger = fluree
        .stage_owned(ledger)
        .upsert_turtle(&seed)
        .execute()
        .await
        .expect("install root, nested data and exact graph dependency")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:root", "ex:signed": true
            }),
        )
        .await
        .expect("root conforms when its marker first makes it a target")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": "ex:data", "@id": "ex:n5",
                "ex:note": "valid data-only change"
            }),
        )
        .await
        .expect("valid changes to the dependency graph still commit")
        .ledger;
    let before = ledger.t();
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": "ex:data", "@id": "ex:n5",
                "ex:blocked": true
            }),
        )
        .await
        .expect_err("a data-only change must revalidate the untouched signed root");
    let message = shacl_violation_message(err);
    assert!(
        message.contains("SHACL validation failed outside the transaction focus"),
        "{message}"
    );
    for hidden in [
        "ex:root",
        "ex:n5",
        "http://example.org/ns/",
        "blocked member in configured data graph",
    ] {
        assert!(
            !message.contains(hidden),
            "dependent graph details leaked: {message}"
        );
    }
    assert_revision_unchanged(&fluree, name, before).await;
    let ledger = fluree.ledger(name).await.unwrap();
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&ledger),
            &json!({
                "@context": shacl_context(), "select": "?blocked",
                "where": {"@graph": "ex:data", "@id": "ex:n5", "ex:blocked": "?blocked"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(rows, json!([false]), "the dependency graph also rolls back");
}

#[tokio::test]
async fn shacl_synthesized_list_reads_respect_fuel_and_cancellation() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/rdf-list-resource-limits:main";
    let ledger = install_shape(
        &fluree,
        name,
        "SELECT $this WHERE { $this ex:children/rdf:rest*/rdf:first ?value . FILTER(?value < 0) }",
        false,
    )
    .await;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:root", "@type": "ex:Tree",
                "ex:children": {"@list": (0..256).collect::<Vec<_>>()}
            }),
        )
        .await
        .expect("nonnegative list conforms")
        .ledger;
    let view = crate::ledger_view::LedgerView::from_state(&ledger);
    let report = crate::validate::validate_view(&view, name, &Default::default())
        .await
        .expect("unbounded list validation completes");
    assert!(report.conforms);
    assert!(
        report.shape_count > 0,
        "control must actually apply the attached shape"
    );

    let err = crate::validate::validate_view(
        &view,
        name,
        &crate::validate::ValidateOptions {
            max_fuel: Some(100),
            ..Default::default()
        },
    )
    .await
    .expect_err("synthesized cells and their traversal must charge fuel");
    assert!(
        format!("{err:?}").to_lowercase().contains("fuel"),
        "{err:?}"
    );

    let cancellation = fluree_db_core::QueryCancellation::new();
    cancellation.cancel();
    let err = crate::validate::validate_view(
        &view,
        name,
        &crate::validate::ValidateOptions {
            cancellation: Some(cancellation),
            ..Default::default()
        },
    )
    .await
    .expect_err("a cancelled validation must not complete its list traversal");
    assert!(
        format!("{err:?}").to_lowercase().contains("cancel"),
        "{err:?}"
    );
}

#[tokio::test]
async fn shacl_dependent_constraint_execution_failure_is_redacted_and_rolled_back() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/dependent-constraint-failure:main";
    let ledger = fluree.create_ledger(name).await.unwrap();
    let seed = format!(
        r#"
        @prefix ex: <http://example.org/ns/> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix f: <https://ns.flur.ee/db#> .
        ex:root a ex:Tree ; ex:signed true ; ex:revision 1 .
        ex:PrivateRootShape a sh:NodeShape ; sh:targetSubjectsOf ex:signed ;
            sh:property [ sh:path ex:value ; sh:node ex:PrivateNestedCheck ] .
        ex:PrivateNestedCheck a sh:NodeShape ; sh:sparql ex:PrivateConstraint .
        ex:PrivateConstraint sh:message "private nested constraint details" ;
            sh:select "SELECT $this WHERE {{ $this <http://example.org/ns/privateField> " .
        GRAPH ex:data {{ ex:anchor ex:note "ready" . }}
        GRAPH <urn:fluree:{name}#config> {{
            <urn:config:main> a f:LedgerConfig ; f:shaclDefaults <urn:config:shacl> .
            <urn:config:shacl> f:shaclEnabled true ;
                f:additionalDataSource <urn:config:data-ref> .
            <urn:config:data-ref> a f:GraphRef ; f:graphSource <urn:config:data-source> .
            <urn:config:data-source> f:graphSelector ex:data .
        }}
    "#
    );
    let ledger = fluree
        .stage_owned(ledger)
        .upsert_turtle(&seed)
        .execute()
        .await
        .expect("install dependent nested constraint without a value")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": "ex:data", "@id": "ex:anchor",
                "ex:note": "valid change"
            }),
        )
        .await
        .expect("the root with no value conforms")
        .ledger;
    let before = ledger.t();
    // A malformed nested query must fail closed without exposing its report.
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": "ex:data", "@id": "ex:root",
                "ex:value": 7
            }),
        )
        .await
        .expect_err("unsupported dependent constraint execution must refuse the write");
    let message = shacl_violation_message(err);
    assert!(
        message.contains("SHACL validation failed outside the transaction focus"),
        "{message}"
    );
    for hidden in [
        "ex:root",
        "PrivateRootShape",
        "PrivateNestedCheck",
        "PrivateConstraint",
        "private nested constraint details",
        "privateField",
        "SELECT",
        "http://example.org/ns/",
    ] {
        assert!(
            !message.contains(hidden),
            "dependent constraint details leaked: {message}"
        );
    }
    assert_revision_unchanged(&fluree, name, before).await;
    let ledger = fluree.ledger(name).await.unwrap();
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&ledger),
            &json!({
                "@context": shacl_context(), "select": "?value",
                "where": {"@graph": "ex:data", "@id": "ex:root", "ex:value": "?value"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(rows, json!([]), "the literal must not be committed");
}

/// Nested named shapes repeatedly read virtual list heads and cells. Keep the
/// thread stack explicit so large inline async futures cannot hide behind a
/// runner-specific stack size; 8 MiB matches a typical CLI main-thread stack.
#[test]
fn nested_named_list_shapes_validate_on_an_eight_mib_stack() {
    // Match the CLI worker stack. Construct the client's future outside
    // the bounded worker: stack copies
    // made by Runtime::block_on are not recursive validation work.
    let validation = Box::pin(async {
        const DEPTH: usize = 10;
        let fluree = FlureeBuilder::memory().build_memory();
        let name = "shacl/nested-list-stack:main";
        let ledger = create_shacl_ledger(&fluree, name).await.unwrap();
        let member_path = json!({"@list": [
            {"@id": "ex:children"},
            {"sh:zeroOrMorePath": {"@id": "rdf:rest"}},
            {"@id": "rdf:first"}
        ]});
        let mut shapes = Vec::new();
        let mut nodes = Vec::new();
        for depth in 0..=DEPTH {
            let mut member = json!({
                "sh:path": member_path.clone(),
                "sh:minCount": 1, "sh:maxCount": 1
            });
            if depth < DEPTH {
                member["sh:node"] = json!({"@id": format!("ex:Level{}", depth + 1)});
            } else {
                member["sh:datatype"] = json!({"@id": "xsd:integer"});
            }
            let mut shape = json!({
                "@id": format!("ex:Level{depth}"), "@type": "sh:NodeShape",
                "sh:property": [
                    {"sh:path": {"@id": "ex:children"}, "sh:minCount": 1, "sh:maxCount": 1},
                    member
                ]
            });
            if depth == 0 {
                shape["sh:targetClass"] = json!({"@id": "ex:Root"});
            }
            shapes.push(shape);
            let mut node = json!({
                "@id": format!("ex:n{depth}"),
                "ex:children": {"@list": if depth < DEPTH {
                    json!([{"@id": format!("ex:n{}", depth + 1)}])
                } else {
                    json!([1])
                }}
            });
            if depth == 0 {
                node["@type"] = json!("ex:Root");
            }
            nodes.push(node);
        }
        let ledger = fluree
            .upsert(
                ledger,
                &json!({
                    "@context": shacl_context(), "@graph": shapes
                }),
            )
            .await
            .expect("install nested shapes")
            .ledger;
        let ledger = fluree
            .upsert(
                ledger,
                &json!({
                    "@context": shacl_context(), "@graph": nodes
                }),
            )
            .await
            .expect("eleven nested list shapes must validate without overflowing")
            .ledger;
        let before = ledger.t();
        let err = fluree
            .upsert(
                ledger,
                &json!({
                    "@context": shacl_context(), "@graph": [
                        {"@id": "ex:n0", "ex:revision": 2},
                        {"@id": format!("ex:n{DEPTH}"), "ex:children": {"@list": ["invalid"]}}
                    ]
                }),
            )
            .await
            .expect_err("nested validation must still enforce the terminal datatype");
        let message = shacl_violation_message(err);
        // The root is explicitly staged, so its outer node
        // violation remains reportable despite nested validation.
        assert!(message.contains("NodeConstraintComponent"), "{message}");
        assert_eq!(
            fluree.ledger(name).await.unwrap().t(),
            before,
            "invalid deep mutation must roll back"
        );
    });
    std::thread::Builder::new()
        .name("nested-shacl-list-stack".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime")
                .block_on(validation);
        })
        .expect("spawn stack-bounded validation thread")
        .join()
        .expect("nested validation thread must complete");
}

#[tokio::test]
async fn shacl_untouched_same_graph_target_violation_is_redacted_and_rolled_back() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/untouched-target-violation:main";
    let ledger = create_shacl_ledger(&fluree, name).await.unwrap();
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(),
                "@id": "ex:PrivateRootShape", "@type": "sh:NodeShape",
                "sh:targetSubjectsOf": {"@id": "ex:signed"},
                "sh:sparql": {
                    "@id": "ex:PrivateConstraint",
                    "sh:message": "private root validation details",
                    "sh:select": format!("{PREFIXES}SELECT $this ?value WHERE {{ \
                        $this ex:child ?descendant . ?descendant ex:status ?value . \
                        FILTER(?value = 'blocked-private-value') }}")
                }
            }),
        )
        .await
        .expect("install private root constraint")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": [
                    {"@id": "ex:root", "@type": "ex:Tree", "ex:signed": true,
                     "ex:revision": 1, "ex:child": {"@id": "ex:child"}},
                    {"@id": "ex:child", "ex:status": "ready"}
                ]
            }),
        )
        .await
        .expect("initial root conforms")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:child", "ex:status": "reviewed"
            }),
        )
        .await
        .expect("valid descendant-only mutation commits")
        .ledger;
    let before = ledger.t();
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:child", "ex:status": "blocked-private-value"
            }),
        )
        .await
        .expect_err("the untouched root must still reject the descendant change");
    let message = shacl_violation_message(err);
    assert!(
        message.contains("SHACL validation failed outside the transaction focus"),
        "{message}"
    );
    for hidden in [
        "ex:root",
        "ex:child",
        "PrivateRootShape",
        "PrivateConstraint",
        "private root validation details",
        "blocked-private-value",
        "SELECT",
        "http://example.org/ns/",
    ] {
        assert!(
            !message.contains(hidden),
            "untouched target details leaked: {message}"
        );
    }
    assert_revision_unchanged(&fluree, name, before).await;
    let ledger = fluree.ledger(name).await.unwrap();
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&ledger),
            &json!({
                "@context": shacl_context(), "select": "?status",
                "where": {"@id": "ex:child", "ex:status": "?status"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        rows,
        json!(["reviewed"]),
        "the rejected descendant status must roll back"
    );
}

#[tokio::test]
async fn shacl_untouched_same_graph_constraint_failure_is_redacted_and_rolled_back() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/untouched-target-execution-failure:main";
    let ledger = create_shacl_ledger(&fluree, name).await.unwrap();
    let ledger = fluree.upsert(ledger, &json!({
        "@context": shacl_context(), "@graph": [
            {"@id": "ex:PrivateRootShape", "@type": "sh:NodeShape",
             "sh:targetSubjectsOf": {"@id": "ex:signed"},
             "sh:property": {
                 "sh:path": {"@list": [{"@id": "ex:child"}, {"@id": "ex:value"}]},
                 "sh:node": {"@id": "ex:PrivateNestedCheck"}
             }},
            {"@id": "ex:PrivateNestedCheck", "@type": "sh:NodeShape",
             "sh:sparql": {
                 "@id": "ex:PrivateConstraint",
                 "sh:message": "private nested execution details",
                 "sh:select": "SELECT $this WHERE { $this <http://example.org/ns/privateField> "
             }}
        ]
    })).await.expect("install nested private constraint").ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": [
                    {"@id": "ex:root", "@type": "ex:Tree", "ex:signed": true,
                     "ex:revision": 1, "ex:child": {"@id": "ex:child"}},
                    {"@id": "ex:child", "ex:note": "ready"}
                ]
            }),
        )
        .await
        .expect("root without a nested value conforms")
        .ledger;
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:child", "ex:note": "reviewed"
            }),
        )
        .await
        .expect("valid descendant-only change commits")
        .ledger;
    let before = ledger.t();
    // The malformed query's execution failure belongs to the untouched root,
    // not to the edited descendant.
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:child", "ex:value": 7
            }),
        )
        .await
        .expect_err("unsupported nested execution must fail closed");
    let message = shacl_violation_message(err);
    assert!(
        message.contains("SHACL validation failed outside the transaction focus"),
        "{message}"
    );
    for hidden in [
        "ex:root",
        "ex:child",
        "PrivateRootShape",
        "PrivateNestedCheck",
        "PrivateConstraint",
        "private nested execution details",
        "privateField",
        "SELECT",
        "http://example.org/ns/",
    ] {
        assert!(
            !message.contains(hidden),
            "untouched constraint details leaked: {message}"
        );
    }
    assert_revision_unchanged(&fluree, name, before).await;
    let ledger = fluree.ledger(name).await.unwrap();
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&ledger),
            &json!({
                "@context": shacl_context(), "select": "?value",
                "where": {"@id": "ex:child", "ex:value": "?value"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        rows,
        json!([]),
        "the rejected literal must not be committed"
    );
}

#[tokio::test]
async fn shacl_sparql_named_additional_reference_graph_resolves_mapping() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/named-additional-reference:main";
    let ledger = fluree.create_ledger(name).await.unwrap();
    let seed = format!(
        r#"
        @prefix ex: <http://example.org/ns/> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix f: <https://ns.flur.ee/db#> .
        ex:RootShape a sh:NodeShape ; sh:targetClass ex:Root ;
            sh:sparql [ sh:message "code has no reference mapping" ;
                sh:select "PREFIX ex: <http://example.org/ns/> SELECT $this WHERE {{ $this ex:code ?code . FILTER NOT EXISTS {{ GRAPH ex:reference {{ ?entry ex:notation ?code }} }} }}" ] .
        GRAPH ex:reference {{ ex:entry ex:notation "known" . }}
        GRAPH ex:other {{ ex:unrelatedEntry ex:notation "unknown" . }}
        GRAPH <urn:fluree:{name}#config> {{
            <urn:config:main> a f:LedgerConfig ; f:shaclDefaults <urn:config:shacl> .
            <urn:config:shacl> f:shaclEnabled true ;
                f:additionalDataSource <urn:config:reference-ref> .
            <urn:config:reference-ref> a f:GraphRef ; f:graphSource <urn:config:reference-source> .
            <urn:config:reference-source> f:graphSelector ex:reference .
        }}
    "#
    );
    let ledger = fluree
        .stage_owned(ledger)
        .upsert_turtle(&seed)
        .execute()
        .await
        .expect("install exact named reference source")
        .ledger;
    let query = json!({
        "@context": shacl_context(), "select": "?code",
        "where": {"@graph": "ex:reference", "@id": "?entry", "ex:notation": "?code"}
    });
    let rows = fluree
        .query(&crate::GraphDb::from_ledger_state(&ledger), &query)
        .await
        .expect("ordinary query can read the reference graph")
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(rows, json!(["known"]));
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:root", "@type": "ex:Root",
                "ex:revision": 1, "ex:code": "known"
            }),
        )
        .await
        .expect("SHACL GRAPH inside NOT EXISTS must see the configured mapping")
        .ledger;
    let before = ledger.t();
    let err = fluree.upsert(ledger, &json!({
        "@context": shacl_context(), "@id": "ex:root", "ex:revision": 2, "ex:code": "unknown"
    })).await.expect_err("a mapping only in another graph must not satisfy the reference lookup");
    let message = shacl_violation_message(err);
    assert!(
        message.contains("code has no reference mapping"),
        "{message}"
    );
    assert_revision_unchanged(&fluree, name, before).await;
    let ledger = fluree.ledger(name).await.unwrap();
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&ledger),
            &json!({
                "@context": shacl_context(), "select": "?code",
                "where": {"@id": "ex:root", "ex:code": "?code"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(
        rows,
        json!(["known"]),
        "the rejected mapping must not change the root"
    );
}
