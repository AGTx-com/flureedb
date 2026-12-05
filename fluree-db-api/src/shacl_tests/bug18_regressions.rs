//! Regression coverage for known-issues/18 and /19. All writes use JSON-LD;
//! the checked-in HTTP reproduction exercises the equivalent SPARQL input.

use super::{create_shacl_ledger, shacl_context, shacl_violation_message};
use crate::FlureeBuilder;
use serde_json::json;

async fn qualified_count_case(named: bool, minimum: bool, two_roles: bool) {
    let fluree = FlureeBuilder::memory().build_memory();
    let mut role_shape = json!({
        "@type": "sh:NodeShape",
        "sh:nodeKind": {"@id": "sh:IRI"},
        "sh:property": [{
            "sh:path": {"@id": "ex:inScheme"},
            "sh:hasValue": {"@id": "ex:roles"}
        }]
    });
    let mut shapes = Vec::new();
    let qualifier = if named {
        role_shape["@id"] = json!("ex:RoleShape");
        shapes.push(role_shape);
        json!({"@id": "ex:RoleShape"})
    } else {
        role_shape
    };
    let mut property = json!({
        "sh:path": {"@id": "ex:kind"},
        "sh:qualifiedValueShape": qualifier
    });
    property[if minimum {
        "sh:qualifiedMinCount"
    } else {
        "sh:qualifiedMaxCount"
    }] = json!(if minimum { 2 } else { 1 });
    shapes.push(json!({
        "@id": "ex:ItemShape", "@type": "sh:NodeShape",
        "sh:targetClass": {"@id": "ex:Item"}, "sh:property": [property]
    }));
    let ledger = create_shacl_ledger(&fluree, "shacl/bug18:main")
        .await
        .unwrap();
    let ledger = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@graph": shapes
            }),
        )
        .await
        .unwrap()
        .ledger;
    let second = if two_roles { "ex:roles" } else { "ex:types" };
    let result = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(),
                "@graph": [
                    {"@id": "ex:unit", "ex:inScheme": {"@id": "ex:roles"}},
                    {"@id": "ex:other", "ex:inScheme": {"@id": second}},
                    {"@id": "ex:item", "@type": "ex:Item",
                     "ex:kind": [{"@id": "ex:unit"}, {"@id": "ex:other"}]}
                ]
            }),
        )
        .await;
    let should_pass = if minimum { two_roles } else { !two_roles };
    if should_pass {
        result.unwrap_or_else(|err| {
            panic!("named={named}, minimum={minimum}, two_roles={two_roles}: {err:?}")
        });
    } else {
        let message = shacl_violation_message(result.expect_err("qualified count must reject"));
        assert!(
            message.contains(if minimum { "at least 2" } else { "at most 1" }),
            "{message}"
        );
    }
}

#[tokio::test]
async fn bug18_named_qualified_max_counts_only_values_meeting_all_constraints() {
    qualified_count_case(true, false, false).await;
    qualified_count_case(true, false, true).await;
}

#[tokio::test]
async fn bug18_inline_qualified_max_counts_only_values_meeting_all_constraints() {
    qualified_count_case(false, false, false).await;
    qualified_count_case(false, false, true).await;
}

#[tokio::test]
async fn bug18_named_qualified_min_rejects_values_missing_the_property_constraint() {
    qualified_count_case(true, true, false).await;
    qualified_count_case(true, true, true).await;
}

#[tokio::test]
async fn bug18_inline_qualified_min_rejects_values_missing_the_property_constraint() {
    qualified_count_case(false, true, false).await;
    qualified_count_case(false, true, true).await;
}
