use super::{create_shacl_ledger, shacl_context, shacl_violation_message};
use crate::FlureeBuilder;
use serde_json::json;

#[tokio::test]
async fn named_string_sparql_lookup_binds_literal_and_rolls_back_unknown_value() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/literal-sparql-lookup:main";
    let ledger = create_shacl_ledger(&fluree, name).await.unwrap();
    let ledger = fluree.upsert(ledger, &json!({
        "@context": shacl_context(), "@graph": [
            {"@id": "ex:RootShape", "@type": "sh:NodeShape", "sh:targetClass": {"@id": "ex:Root"},
             "sh:property": {"sh:path": {"@id": "ex:value"}, "sh:node": {"@id": "ex:KnownString"}}},
            {"@id": "ex:KnownString", "@type": "sh:NodeShape", "sh:datatype": {"@id": "xsd:string"},
             "sh:sparql": {"sh:message": "unknown notation", "sh:select":
                 "SELECT $this WHERE { FILTER NOT EXISTS { ?entry <http://example.org/ns/notation> $this } }"}},
            {"@id": "ex:entry", "ex:notation": "known"}
        ]
    })).await.expect("install literal lookup").ledger;
    let ledger = fluree.upsert(ledger, &json!({
        "@context": shacl_context(), "@id": "ex:root", "@type": "ex:Root", "ex:value": "known"
    })).await.expect("a known string must satisfy its named SPARQL lookup").ledger;
    let before = ledger.t();
    let err = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:root", "ex:value": "unknown"
            }),
        )
        .await
        .expect_err("an unknown string must fail the same lookup");
    let _ = shacl_violation_message(err);
    let ledger = fluree.ledger(name).await.unwrap();
    assert_eq!(ledger.t(), before);
    let rows = fluree
        .query(
            &crate::GraphDb::from_ledger_state(&ledger),
            &json!({
                "@context": shacl_context(), "select": "?value",
                "where": {"@id": "ex:root", "ex:value": "?value"}
            }),
        )
        .await
        .unwrap()
        .to_jsonld(&ledger.snapshot)
        .unwrap();
    assert_eq!(rows, json!(["known"]));
}

#[tokio::test]
async fn named_literal_sparql_preserves_numeric_and_language_metadata_under_not() {
    for (case, select, valid, invalid) in [
        ("numeric", "PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> SELECT $this WHERE { FILTER(DATATYPE($this) = xsd:integer && $this = 7) }",
         json!({"@value": 7, "@type": "xsd:integer"}), json!({"@value": 7.0, "@type": "xsd:double"})),
        ("language", "SELECT $this WHERE { FILTER(LANG($this) = 'en' && STR($this) = 'hello') }",
         json!({"@value": "hello", "@language": "en"}), json!({"@value": "hello", "@language": "fr"})),
    ] {
        let fluree = FlureeBuilder::memory().build_memory();
        let ledger = create_shacl_ledger(&fluree, &format!("shacl/literal-sparql-{case}:main")).await.unwrap();
        // The inner query reports precisely the matching literal; sh:not
        // therefore accepts that literal and rejects a metadata mismatch.
        let ledger = fluree.upsert(ledger, &json!({
            "@context": shacl_context(), "@graph": [
                {"@id": "ex:RootShape", "@type": "sh:NodeShape", "sh:targetClass": {"@id": "ex:Root"},
                 "sh:property": {"sh:path": {"@id": "ex:value"}, "sh:node": {"@id": "ex:NegatedCheck"}}},
                {"@id": "ex:NegatedCheck", "@type": "sh:NodeShape", "sh:not": {"@id": "ex:LiteralQuery"}},
                {"@id": "ex:LiteralQuery", "@type": "sh:NodeShape", "sh:sparql": {"sh:select": select}}
            ]
        })).await.expect("install negated literal query").ledger;
        let ledger = fluree.upsert(ledger, &json!({
            "@context": shacl_context(), "@id": "ex:root", "@type": "ex:Root", "ex:value": valid
        })).await.unwrap_or_else(|e| panic!("{case}: matching metadata must pass: {e}" )).ledger;
        let err = fluree.upsert(ledger, &json!({
            "@context": shacl_context(), "@id": "ex:root", "ex:value": invalid
        })).await.expect_err("metadata mismatch must fail under named sh:not");
        let _ = shacl_violation_message(err);
    }
}

#[tokio::test]
async fn literal_sparql_report_preserves_focus_value_and_language() {
    let fluree = FlureeBuilder::memory().build_memory();
    let name = "shacl/literal-sparql-report:main";
    let ledger = create_shacl_ledger(&fluree, name).await.unwrap();
    let view = crate::ledger_view::LedgerView::from_state(&ledger);
    let options = crate::validate::ValidateOptions {
        shapes: crate::validate::ShapesSource::InlineTurtle(
            r#"
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix ex: <http://example.org/ns/> .
            ex:LiteralShape a sh:NodeShape ; sh:targetNode "bonjour"@fr ;
                sh:sparql [ sh:message "Value {$this}" ;
                    sh:select "SELECT $this WHERE {}" ] .
        "#
            .to_string(),
        ),
        ..Default::default()
    };
    let report = crate::validate::validate_view(&view, name, &options)
        .await
        .unwrap();
    assert_eq!(report.violation_count(), 1);
    assert_eq!(
        report.results[0].focus_node,
        json!({"@value": "bonjour", "@language": "fr"})
    );
    assert_eq!(
        report.results[0].value,
        Some(json!({"@value": "bonjour", "@language": "fr"}))
    );
    assert!(report.to_turtle().contains("\"bonjour\"@fr"));
}
