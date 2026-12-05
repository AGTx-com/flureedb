//! Regression coverage for known-issues/18 and /19. All writes use JSON-LD;
//! the checked-in HTTP reproduction exercises the equivalent SPARQL input.

use super::{create_shacl_ledger, shacl_context, shacl_violation_message};
use crate::FlureeBuilder;
use serde_json::{json, Value};

/// The target remains an IRI, while its property values may be literals.
/// `definitions` includes targetless shapes that must be resolved by reference.
async fn literal_case(definitions: Vec<Value>, constraint: Value, value: Value, pass: bool) {
    let result = literal_result(definitions, constraint, value).await;
    if pass {
        result.expect("literal conforming to the complete referenced shape must pass");
    } else {
        let message =
            shacl_violation_message(result.expect_err("nonconforming literal must be refused"));
        assert!(
            message.contains("SHACL") || message.contains("sh:"),
            "{message}"
        );
    }
}

async fn literal_result(
    definitions: Vec<Value>,
    constraint: Value,
    value: Value,
) -> crate::Result<()> {
    let fluree = FlureeBuilder::memory().build_memory();
    let mut shapes = definitions;
    let mut property = constraint;
    property["sh:path"] = json!({"@id": "ex:value"});
    shapes.push(json!({
        "@id": "ex:ThingShape", "@type": "sh:NodeShape",
        "sh:targetClass": {"@id": "ex:Thing"}, "sh:property": [property]
    }));
    let ledger = create_shacl_ledger(&fluree, "shacl/bug19:main")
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
    let result = fluree
        .upsert(
            ledger,
            &json!({
                "@context": shacl_context(), "@id": "ex:thing", "@type": "ex:Thing",
                "ex:value": value
            }),
        )
        .await;
    result.map(|_| ())
}

fn alternatives() -> Vec<Value> {
    vec![
        json!({"@id": "ex:Decimal", "@type": "sh:NodeShape", "sh:datatype": {"@id": "xsd:decimal"}}),
        json!({"@id": "ex:Text", "@type": "sh:NodeShape", "sh:datatype": {"@id": "xsd:string"}}),
        json!({"@id": "ex:Either", "@type": "sh:NodeShape",
               "sh:or": {"@list": [{"@id": "ex:Decimal"}, {"@id": "ex:Text"}]}}),
    ]
}

#[tokio::test]
async fn bug19_named_logical_wrapper_accepts_decimal_and_string_but_not_boolean() {
    for (value, pass) in [
        (json!({"@value": "20.0", "@type": "xsd:decimal"}), true),
        (json!("hello"), true),
        (json!(true), false),
    ] {
        literal_case(
            alternatives(),
            json!({"sh:node": {"@id": "ex:Either"}}),
            value,
            pass,
        )
        .await;
    }
}

#[tokio::test]
async fn bug19_named_wrapper_chain_preserves_literal_datatype() {
    for (value, pass) in [(json!("hello"), true), (json!(42), false)] {
        let mut definitions = alternatives();
        definitions.push(
            json!({"@id": "ex:Outer", "@type": "sh:NodeShape", "sh:node": {"@id": "ex:Either"}}),
        );
        literal_case(
            definitions,
            json!({"sh:node": {"@id": "ex:Outer"}}),
            value,
            pass,
        )
        .await;
    }
}

#[tokio::test]
async fn bug19_direct_named_and_inline_datatype_controls() {
    for constraint in [
        json!({"sh:or": {"@list": [{"@id": "ex:Decimal"}, {"@id": "ex:Text"}]}}),
        json!({"sh:or": {"@list": [{"sh:datatype": {"@id": "xsd:decimal"}}, {"sh:datatype": {"@id": "xsd:string"}}]}}),
    ] {
        for (value, pass) in [(json!("hello"), true), (json!(true), false)] {
            literal_case(alternatives(), constraint.clone(), value, pass).await;
        }
    }
}

#[tokio::test]
async fn bug19_named_logical_wrapper_preserves_language_tag() {
    for (value, pass) in [
        (json!({"@value": "hello", "@language": "en"}), true),
        (json!({"@value": "bonjour", "@language": "fr"}), false),
        (json!("hello"), false),
    ] {
        let definitions = vec![
            json!({"@id": "ex:English", "@type": "sh:NodeShape", "sh:datatype": {"@id": "rdf:langString"},
                   "sh:languageIn": {"@list": ["en"]}}),
            json!({"@id": "ex:Wrapped", "@type": "sh:NodeShape", "sh:node": {"@id": "ex:English"}}),
        ];
        literal_case(
            definitions,
            json!({"sh:node": {"@id": "ex:Wrapped"}}),
            value,
            pass,
        )
        .await;
    }
}

#[tokio::test]
async fn bug19_deactivated_named_wrapper_accepts_an_otherwise_invalid_literal() {
    let mut definitions = alternatives();
    definitions[2]["sh:deactivated"] = json!(true);
    literal_case(
        definitions,
        json!({"sh:node": {"@id": "ex:Either"}}),
        json!(true),
        true,
    )
    .await;
}

#[tokio::test]
async fn bug19_recursive_literal_wrapper_terminates_and_still_checks_datatype() {
    // As with the existing cyclic-IRI test, re-entering the same (focus, shape)
    // is treated as conforming. The independent string constraint must still run.
    for (value, pass) in [(json!("hello"), true), (json!(true), false)] {
        let definitions = vec![
            json!({"@id": "ex:Text", "@type": "sh:NodeShape", "sh:datatype": {"@id": "xsd:string"}}),
            json!({"@id": "ex:Recursive", "@type": "sh:NodeShape",
                   "sh:and": {"@list": [{"@id": "ex:Recursive"}, {"@id": "ex:Text"}]}}),
        ];
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            literal_case(
                definitions,
                json!({"sh:node": {"@id": "ex:Recursive"}}),
                value,
                pass,
            ),
        )
        .await
        .expect("recursive literal validation must terminate");
    }
}

#[tokio::test]
async fn bug19_literal_must_meet_property_requirements_as_well_as_datatype() {
    for requirement in [
        json!({"sh:minCount": 1}),
        json!({"sh:hasValue": {"@id": "ex:required"}}),
    ] {
        let mut property = requirement;
        property["sh:path"] = json!({"@id": "ex:requiredProperty"});
        literal_case(
            vec![json!({"@id": "ex:Mixed", "@type": "sh:NodeShape",
                        "sh:datatype": {"@id": "xsd:string"}, "sh:property": [property]})],
            json!({"sh:node": {"@id": "ex:Mixed"}}),
            json!("hello"),
            false,
        )
        .await;
    }
}

#[tokio::test]
async fn bug19_named_not_and_xone_check_literal_alternatives() {
    for operator in ["sh:not", "sh:xone"] {
        for (value, pass) in [(json!("hello"), false), (json!(true), true)] {
            let mut definitions = alternatives();
            definitions.push(json!({"@id": "ex:Bool", "@type": "sh:NodeShape",
                                    "sh:datatype": {"@id": "xsd:boolean"}}));
            let mut wrapper = json!({"@id": "ex:Wrapper", "@type": "sh:NodeShape"});
            wrapper[operator] = if operator == "sh:not" {
                json!({"@id": "ex:Text"})
            } else {
                json!({"@list": [{"@id": "ex:Text"}, {"@id": "ex:Either"}, {"@id": "ex:Bool"}]})
            };
            definitions.push(wrapper);
            literal_case(
                definitions,
                json!({"sh:node": {"@id": "ex:Wrapper"}}),
                value,
                pass,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn bug19_unsupported_literal_checks_cannot_be_silently_accepted_or_negated() {
    for inner in [
        json!({"sh:property": [{"sh:path": {"sh:zeroOrOnePath": {"@id": "ex:p"}}, "sh:maxCount": 0}]}),
        json!({"sh:property": [{"sh:path": {"sh:inversePath": {"@id": "ex:p"}}, "sh:maxCount": 0}]}),
    ] {
        for operator in ["sh:node", "sh:not"] {
            for severity in ["sh:Violation", "sh:Warning"] {
                let mut shape = inner.clone();
                shape["@id"] = json!("ex:Unsupported");
                shape["@type"] = json!("sh:NodeShape");
                let mut constraint = json!({"sh:severity": {"@id": severity}});
                constraint[operator] = json!({"@id": "ex:Unsupported"});
                let result = literal_result(vec![shape], constraint, json!("hello")).await;
                if severity == "sh:Warning" {
                    result.expect("unsupported nested check must preserve outer warning severity");
                } else {
                    let error = result
                        .expect_err("unsupported literal check must fail even under sh:not")
                        .to_string();
                    assert!(error.contains("literal focus"), "{operator}: {error}");
                }
            }
        }
    }
}

#[tokio::test]
async fn bug19_malformed_literal_sparql_cannot_be_negated_into_conformance() {
    for operator in ["sh:node", "sh:not"] {
        let mut constraint = json!({});
        constraint[operator] = json!({"@id": "ex:Malformed"});
        literal_result(
            vec![json!({"@id": "ex:Malformed", "@type": "sh:NodeShape",
                "sh:sparql": {"sh:select": "SELECT $this WHERE { FILTER("}})],
            constraint,
            json!("hello"),
        )
        .await
        .expect_err("malformed SPARQL must fail closed even under sh:not");
    }
}

#[tokio::test]
async fn bug19_deactivated_sparql_does_not_block_literal_validation() {
    literal_case(
        vec![json!({"@id": "ex:Inactive", "@type": "sh:NodeShape",
            "sh:sparql": {"sh:deactivated": true, "sh:select": "SELECT $this WHERE { FILTER(true) }"}})],
        json!({"sh:node": {"@id": "ex:Inactive"}}), json!("hello"), true,
    ).await;
}

#[tokio::test]
async fn bug19_forward_only_composite_paths_are_empty_from_literals() {
    for path in [
        json!({"@list": [{"@id": "ex:p"}, {"sh:inversePath": {"@id": "ex:q"}}]}),
        json!({"sh:alternativePath": {"@list": [{"@id": "ex:p"}, {"@id": "ex:q"}]}}),
        json!({"sh:oneOrMorePath": {"@id": "ex:p"}}),
    ] {
        literal_case(
            vec![json!({"@id": "ex:EmptyPath", "@type": "sh:NodeShape",
                "sh:property": [{"sh:path": path, "sh:maxCount": 0}]})],
            json!({"sh:node": {"@id": "ex:EmptyPath"}}),
            json!("hello"),
            true,
        )
        .await;
    }
}
