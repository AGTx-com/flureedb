//! Cross-ledger shapes must survive namespaces absent from the data ledger.
#![cfg(all(feature = "native", feature = "shacl"))]

use crate::support::genesis_ledger;
use fluree_db_api::{ApiError, Fluree, FlureeBuilder, LedgerState};
use fluree_db_transact::TransactError;
use serde_json::json;

const MODEL: &str = "overlay-model:main";
const DATA: &str = "overlay-data:main";
const GRAPH: &str = "http://example.org/governance/shapes";
const PREFIXES: &str = r"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://example.org/data/> .
@prefix shape: <http://example.org/shapes/> .";

async fn write(fluree: &Fluree, ledger: LedgerState, body: &str) -> LedgerState {
    fluree
        .stage_owned(ledger)
        .upsert_turtle(body)
        .execute()
        .await
        .unwrap()
        .ledger
}

async fn setup(
    local: bool,
    blank: bool,
    seed: &str,
    constraint: &str,
    warn: bool,
) -> (Fluree, LedgerState) {
    let fluree = FlureeBuilder::memory().build_memory();
    let property = if blank {
        "_:property"
    } else {
        "<http://example.org/shapes/Item/property>"
    };
    let shapes = format!(
        r"{PREFIXES}
GRAPH <{GRAPH}> {{
shape:Item a sh:NodeShape ; sh:targetClass ex:Item ; sh:property {property} .
{property} sh:path <http://example.org/paths/value> ; {constraint} .
<http://example.org/values/good> a <http://example.org/classes/Allowed> .
}}"
    );
    let mut data = genesis_ledger(&fluree, DATA);
    if local {
        data = write(&fluree, data, &shapes).await;
    } else {
        write(&fluree, genesis_ledger(&fluree, MODEL), &shapes).await;
    }
    if !seed.is_empty() {
        data = write(&fluree, data, &format!("{PREFIXES}\n{seed}")).await;
    }
    let source = if local {
        String::new()
    } else {
        format!("f:ledger <{MODEL}> ;")
    };
    let mode = if warn {
        "f:validationMode f:ValidationWarn ;"
    } else {
        ""
    };
    data = write(&fluree, data, &format!(r"@prefix f: <https://ns.flur.ee/db#> .
GRAPH <urn:fluree:{DATA}#config> {{
<http://example.org/config/main> a f:LedgerConfig ; f:shaclDefaults <http://example.org/config/shacl> .
<http://example.org/config/shacl> f:shaclEnabled true ; {mode} f:shapesSource <http://example.org/config/ref> .
<http://example.org/config/ref> a f:GraphRef ; f:graphSource <http://example.org/config/source> .
<http://example.org/config/source> {source} f:graphSelector <{GRAPH}> .
}}" )).await;
    (fluree, data)
}

fn item(value: Option<&str>) -> serde_json::Value {
    let mut doc =
        json!({"@id":"http://example.org/data/item", "@type":"http://example.org/data/Item"});
    if let Some(value) = value {
        doc["http://example.org/paths/value"] = json!({"@id":value});
    }
    doc
}

async fn rejected(fluree: &Fluree, data: &LedgerState, doc: &serde_json::Value) {
    let err = fluree
        .insert(data.clone(), doc)
        .await
        .expect_err("shape must reject invalid data");
    assert!(
        matches!(err, ApiError::Transact(TransactError::ShaclViolation(_))),
        "{err:?}"
    );
}

async fn parity(local: bool, blank: bool, seed: &str) {
    let (fluree, data) = setup(
        local,
        blank,
        seed,
        "sh:minCount 1 ; sh:class <http://example.org/classes/Allowed>",
        false,
    )
    .await;
    rejected(&fluree, &data, &item(None)).await;
    rejected(
        &fluree,
        &data,
        &item(Some("http://example.org/values/wrong")),
    )
    .await;
    fluree
        .insert(data, &item(Some("http://example.org/values/good")))
        .await
        .expect("model value-set member must pass");
}

#[tokio::test]
async fn same_ledger_control() {
    parity(true, false, "").await;
}
#[tokio::test]
async fn fresh_data_ledger() {
    parity(false, false, "").await;
}
#[tokio::test]
async fn data_iris_already_used() {
    parity(false, false, "ex:seed a ex:Item ; <http://example.org/paths/value> <http://example.org/values/good> . <http://example.org/values/good> a <http://example.org/classes/Allowed> .").await;
}
#[tokio::test]
async fn unrelated_shape_namespace() {
    parity(false, false, "ex:seed a ex:Item ; <http://example.org/paths/value> <http://example.org/values/good> . <http://example.org/values/good> a <http://example.org/classes/Allowed> . shape:Unrelated ex:note true .").await;
}
#[tokio::test]
async fn blank_node_property_shape() {
    parity(false, true, "").await;
    parity(false, true, "shape:Item ex:note true .").await;
}
#[tokio::test]
async fn both_shape_namespaces_registered() {
    parity(
        false,
        false,
        "shape:Item ex:note true . <http://example.org/shapes/Item/property> ex:note true .",
    )
    .await;
}

#[tokio::test]
async fn turtle_insert_enforces_unregistered_shape_and_path() {
    let (fluree, _) = setup(false, false, "", "sh:minCount 1", false).await;
    let err = fluree
        .graph(DATA)
        .transact()
        .insert_turtle("<http://example.org/data/item> a <http://example.org/data/Item> .")
        .commit()
        .await
        .expect_err("missing path must fail on Turtle writes too");
    assert!(
        matches!(err, ApiError::Transact(TransactError::ShaclViolation(_))),
        "{err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("http://example.org/paths/value"),
        "{message}"
    );
}

#[tokio::test]
async fn unseen_in_value_rejects_other_iris() {
    for local in [true, false] {
        let (fluree, data) = setup(
            local,
            false,
            "",
            "sh:in (<http://example.org/unseen/allowed>)",
            false,
        )
        .await;
        rejected(
            &fluree,
            &data,
            &item(Some("http://example.org/values/wrong")),
        )
        .await;
        fluree
            .insert(data, &item(Some("http://example.org/unseen/allowed")))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn validation_preserves_namespace_registry() {
    let (fluree, data) = setup(
        false,
        false,
        "ex:seed ex:note true .",
        "sh:minCount 0",
        false,
    )
    .await;
    let before = data.snapshot.namespaces().clone();
    let info = fluree.ledger_info(DATA).execute().await.unwrap();
    assert!(
        info.get("configDiagnostics").is_none(),
        "valid cross-ledger config: {info}"
    );
    let data = fluree
        .insert(
            data,
            &json!({"@id":"http://example.org/data/seed", "http://example.org/data/note":false}),
        )
        .await
        .unwrap()
        .ledger;
    assert_eq!(&before, data.snapshot.namespaces());
    let report = fluree
        .validate_ledger(DATA, &Default::default())
        .await
        .unwrap();
    assert!(
        report.shape_count > 0,
        "validation must retain the model's shapes"
    );
    let loaded = fluree.ledger_cached(DATA).await.unwrap();
    assert_eq!(&before, loaded.snapshot().await.snapshot.namespaces());
}

#[tokio::test]
async fn model_change_invalidates_compiled_shapes() {
    let (fluree, data) = setup(
        false,
        false,
        "ex:seed ex:note true .",
        "sh:minCount 0",
        false,
    )
    .await;
    let data = fluree.insert(data, &item(None)).await.unwrap().ledger;
    let data = fluree.insert(data, &item(None)).await.unwrap().ledger;
    let model = fluree
        .ledger_cached(MODEL)
        .await
        .unwrap()
        .lock_for_write()
        .await
        .clone_state();
    write(&fluree, model, &format!(r"{PREFIXES} GRAPH <{GRAPH}> {{ <http://example.org/shapes/Item/property> sh:minCount 1 . }}")).await;
    rejected(&fluree, &data, &item(None)).await;
}

#[tokio::test]
async fn namespace_registration_invalidates_compiled_shapes() {
    let (fluree, data) = setup(
        false,
        false,
        "ex:seed ex:note true .",
        "sh:maxCount 0",
        false,
    )
    .await;
    let data = fluree.insert(data, &item(None)).await.unwrap().ledger;
    let data = fluree.insert(data, &item(None)).await.unwrap().ledger;
    // Allocate the path namespace on a non-target node, without changing shapes.
    let data = fluree
        .insert(
            data,
            &json!({"@id":"http://example.org/data/seed", "http://example.org/paths/value":true}),
        )
        .await
        .unwrap()
        .ledger;
    rejected(&fluree, &data, &item(Some("http://example.org/data/seed"))).await;
}

#[tokio::test]
async fn standalone_validation_reports_unknown_shape_and_path_iris() {
    let (fluree, data) = setup(false, false, "", "sh:minCount 1", true).await;
    fluree.insert(data, &item(None)).await.unwrap();
    let report = fluree
        .validate_ledger(DATA, &Default::default())
        .await
        .unwrap();
    assert!(!report.conforms);
    let rendered = serde_json::to_string(&report).unwrap();
    assert!(
        rendered.contains("http://example.org/shapes/Item/property"),
        "{rendered}"
    );
    assert!(
        rendered.contains("http://example.org/paths/value"),
        "{rendered}"
    );
}

#[tokio::test]
async fn sparql_missing_unknown_path_is_a_violation() {
    let (fluree, data) = setup(false, false, "", "sh:minCount 0", false).await;
    let model = fluree
        .ledger_cached(MODEL)
        .await
        .unwrap()
        .lock_for_write()
        .await
        .clone_state();
    write(&fluree, model, &format!(r#"{PREFIXES} GRAPH <{GRAPH}> {{
shape:Item sh:sparql <http://example.org/constraints/missing> .
<http://example.org/constraints/missing> sh:select "SELECT $this WHERE {{ FILTER NOT EXISTS {{ $this <http://example.org/absent/required> ?value }} }}" .
}}"#)).await;
    rejected(&fluree, &data, &item(None)).await;
    let mut valid = item(None);
    valid["http://example.org/absent/required"] = json!(true);
    fluree.insert(data, &valid).await.unwrap();
}
