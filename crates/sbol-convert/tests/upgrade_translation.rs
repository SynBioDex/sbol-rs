//! Integration tests for basic SBOL 2 → SBOL 3 type and predicate
//! translation, plus translation edge cases.

mod common;

use common::upgrade::*;

use std::path::Path;

use sbol_convert::{UpgradeError, UpgradeOptions, UpgradeWarning};
use sbol3::{RdfFormat, SbolTopLevel};

#[test]
fn single_component_definition_upgrades() {
    let document = upgrade_fixture("single_cd.ttl");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));

    let component = document
        .components()
        .find(|c| {
            c.identity.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/J23100")
        })
        .expect("converted Component missing");
    let namespace = component
        .namespace()
        .expect("converted Component is missing hasNamespace");
    assert_eq!(namespace.as_str(), "https://example.org/lab");
}

#[test]
fn namespace_derives_from_display_id_when_persistent_identity_is_missing() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .

<https://example.org/lab/cd/1>
    a sbol:ComponentDefinition ;
    sbol:displayId "cd" ;
    sbol:type biopax:Dna .
"#;
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    let component = document
        .components()
        .find(|c| c.identity.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/cd"))
        .expect("converted Component missing");
    assert_eq!(
        component.namespace().map(|iri| iri.as_str()),
        Some("https://example.org/lab"),
        "namespace is the SBOL 2 prefix; version moves into the SBOL 3 IRI"
    );
}

#[test]
fn component_with_annotation_keeps_location_sequence_link() {
    let document = upgrade_fixture("cd_with_annotation.ttl");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    assert_eq!(document.sequence_features().count(), 1);
    assert_eq!(document.ranges().count(), 1);
}

#[test]
fn sequence_annotation_with_component_emits_collapse_warning() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .

<https://example.org/lab/cd/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/cd> ;
    sbol:displayId "cd" ;
    sbol:version "1" ;
    sbol:type biopax:Dna ;
    sbol:sequence <https://example.org/lab/seq/1> ;
    sbol:component <https://example.org/lab/cd/sub/1> ;
    sbol:sequenceAnnotation <https://example.org/lab/cd/ann/1> .

<https://example.org/lab/cd/sub/1>
    a sbol:Component ;
    sbol:persistentIdentity <https://example.org/lab/cd/sub> ;
    sbol:displayId "sub" ;
    sbol:version "1" ;
    sbol:definition <https://example.org/lab/part/1> .

<https://example.org/lab/cd/ann/1>
    a sbol:SequenceAnnotation ;
    sbol:persistentIdentity <https://example.org/lab/cd/ann> ;
    sbol:displayId "ann" ;
    sbol:version "1" ;
    sbol:component <https://example.org/lab/cd/sub/1> ;
    sbol:location <https://example.org/lab/cd/ann/range/1> .

<https://example.org/lab/cd/ann/range/1>
    a sbol:Range ;
    sbol:persistentIdentity <https://example.org/lab/cd/ann/range> ;
    sbol:displayId "range" ;
    sbol:version "1" ;
    sbol:start 1 ;
    sbol:end 4 .

<https://example.org/lab/seq/1>
    a sbol:Sequence ;
    sbol:persistentIdentity <https://example.org/lab/seq> ;
    sbol:displayId "seq" ;
    sbol:version "1" ;
    sbol:elements "acgt" ;
    sbol:encoding <http://www.chem.qmul.ac.uk/iubmb/misc/naseq.html> .

<https://example.org/lab/part/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/part> ;
    sbol:displayId "part" ;
    sbol:version "1" ;
    sbol:type biopax:Dna .
"#;
    let (document, report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    assert!(
        document
            .ranges()
            .any(|range| range.identity.as_iri().map(|iri| iri.as_str())
                == Some("https://example.org/lab/1/cd/sub/range")),
        "collapsed Location should be reparented under the SubComponent using its displayId"
    );
    assert!(
        report.warnings().iter().any(|w| matches!(
            w,
            UpgradeWarning::SequenceAnnotationWithComponent { annotation }
                if annotation == "https://example.org/lab/cd/ann/1"
        )),
        "expected SequenceAnnotationWithComponent warning, got {:?}",
        report.warnings()
    );
}

#[test]
fn experiment_experimental_data_maps_to_member() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .

<https://example.org/lab/exp/1>
    a sbol:Experiment ;
    sbol:persistentIdentity <https://example.org/lab/exp> ;
    sbol:displayId "exp" ;
    sbol:version "1" ;
    sbol:experimentalData <https://example.org/lab/data/1> .

<https://example.org/lab/data/1>
    a sbol:ExperimentalData ;
    sbol:persistentIdentity <https://example.org/lab/data> ;
    sbol:displayId "data" ;
    sbol:version "1" .
"#;
    let (document, report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    assert!(
        report.is_clean(),
        "unexpected warnings: {:?}",
        report.warnings()
    );
    let triples = document.rdf_graph().triples();
    assert!(
        triples.iter().any(|t| {
            t.subject.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/exp")
                && t.predicate.as_str() == "http://sbols.org/v3#member"
                && t.object.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/data")
        }),
        "sbol2:experimentalData should upgrade to sbol3:member"
    );
    assert!(
        triples.iter().all(|t| {
            t.predicate.as_str() != "https://sbols.org/backport/2_3#sbol2_experimentalData"
        }),
        "recognized experimentalData predicate should not be archived as unknown SBOL 2"
    );
}

#[test]
fn variable_component_operator_maps_to_cardinality() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .

<https://example.org/lab/deriv/1>
    a sbol:CombinatorialDerivation ;
    sbol:persistentIdentity <https://example.org/lab/deriv> ;
    sbol:displayId "deriv" ;
    sbol:version "1" ;
    sbol:template <https://example.org/lab/template/1> ;
    sbol:strategy <http://sbols.org/v2#enumerate> ;
    sbol:variableComponent <https://example.org/lab/deriv/vc/1> .

<https://example.org/lab/deriv/vc/1>
    a sbol:VariableComponent ;
    sbol:persistentIdentity <https://example.org/lab/deriv/vc> ;
    sbol:displayId "vc" ;
    sbol:version "1" ;
    sbol:operator <http://sbols.org/v2#one> ;
    sbol:variable <https://example.org/lab/template/sub/1> ;
    sbol:variant <https://example.org/lab/variant/1> .

<https://example.org/lab/template/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/template> ;
    sbol:displayId "template" ;
    sbol:version "1" ;
    sbol:type biopax:Dna ;
    sbol:component <https://example.org/lab/template/sub/1> .

<https://example.org/lab/template/sub/1>
    a sbol:Component ;
    sbol:persistentIdentity <https://example.org/lab/template/sub> ;
    sbol:displayId "sub" ;
    sbol:version "1" ;
    sbol:definition <https://example.org/lab/part/1> .

<https://example.org/lab/variant/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/variant> ;
    sbol:displayId "variant" ;
    sbol:version "1" ;
    sbol:type biopax:Dna .

<https://example.org/lab/part/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/part> ;
    sbol:displayId "part" ;
    sbol:version "1" ;
    sbol:type biopax:Dna .
"#;
    let (document, report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    assert!(
        report.is_clean(),
        "unexpected warnings: {:?}",
        report.warnings()
    );
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    let triples = document.rdf_graph().triples();
    assert!(
        triples.iter().any(|t| {
            t.subject.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/deriv/vc")
                && t.predicate.as_str() == "http://sbols.org/v3#cardinality"
                && t.object.as_iri().map(|i| i.as_str()) == Some("http://sbols.org/v3#one")
        }),
        "sbol2:operator should upgrade to sbol3:cardinality"
    );
    assert!(
        triples.iter().any(|t| {
            t.subject.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/deriv")
                && t.predicate.as_str() == "http://sbols.org/v3#strategy"
                && t.object.as_iri().map(|i| i.as_str()) == Some("http://sbols.org/v3#enumerate")
        }),
        "sbol2 strategy values should move into the SBOL 3 namespace"
    );
    assert!(
        triples
            .iter()
            .all(|t| t.predicate.as_str() != "https://sbols.org/backport/2_3#sbol2_operator"),
        "recognized operator predicate should not be archived as unknown SBOL 2"
    );
}

#[test]
fn role_integration_values_move_to_sbol3_namespace() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .

<https://example.org/lab/cd/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/cd> ;
    sbol:displayId "cd" ;
    sbol:version "1" ;
    sbol:type biopax:Dna ;
    sbol:component <https://example.org/lab/cd/sub/1> .

<https://example.org/lab/cd/sub/1>
    a sbol:Component ;
    sbol:persistentIdentity <https://example.org/lab/cd/sub> ;
    sbol:displayId "sub" ;
    sbol:version "1" ;
    sbol:definition <https://example.org/lab/part/1> ;
    sbol:role <https://identifiers.org/SO:0000167> ;
    sbol:roleIntegration <http://sbols.org/v2#mergeRoles> .

<https://example.org/lab/part/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/part> ;
    sbol:displayId "part" ;
    sbol:version "1" ;
    sbol:type biopax:Dna .
"#;
    let (document, report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    assert!(
        report.is_clean(),
        "unexpected warnings: {:?}",
        report.warnings()
    );
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    assert!(
        document.rdf_graph().triples().iter().any(|t| {
            t.subject.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/cd/sub")
                && t.predicate.as_str() == "http://sbols.org/v3#roleIntegration"
                && t.object.as_iri().map(|i| i.as_str()) == Some("http://sbols.org/v3#mergeRoles")
        }),
        "sbol2 roleIntegration values should move into the SBOL 3 namespace"
    );
}

#[test]
fn component_with_subparts_emits_sub_components() {
    let document = upgrade_fixture("cd_with_subparts.ttl");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    let parent = document
        .components()
        .find(|c| {
            c.identity.as_iri().map(|i| i.as_str())
                == Some("https://example.org/lab/1/expression_cassette")
        })
        .expect("parent Component missing");
    let _ = parent.identity.as_iri().unwrap();
    assert_eq!(document.sub_components().count(), 2);
}

#[test]
fn module_definition_becomes_component_with_synthetic_type() {
    let document = upgrade_fixture("md_simple.ttl");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    assert!(
        document.interactions().count() >= 1,
        "interactions should survive MD upgrade"
    );
    assert!(
        document.participations().count() >= 1,
        "participations should survive MD upgrade"
    );
}

#[test]
#[ignore = "URN identities have no namespace-delimiting slash before the displayId; both converters mangle version-in-IRI for URNs (edge case)"]
fn urn_style_identity_derives_namespace_from_persistent_identity() {
    let document = upgrade_fixture("urn_design.ttl");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    let component = document
        .components()
        .find(|c| c.identity.as_iri().map(|i| i.as_str()) == Some("urn:sbol:design:promoter"))
        .expect("URN-form Component missing");
    let namespace = component
        .namespace()
        .expect("URN Component should derive hasNamespace via persistentIdentity strip");
    assert_eq!(namespace.as_str(), "urn:sbol:design");
}

#[test]
fn collection_upgrades() {
    let document = upgrade_fixture("collection.ttl");
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
    assert_eq!(document.collections().count(), 1);
}

#[test]
fn sbol3_input_rejected_with_not_sbol2() {
    let sbol3_input = r#"
@prefix sbol: <http://sbols.org/v3#> .
<https://example.org/lab/c> a sbol:Component ;
    sbol:displayId "c" ;
    sbol:hasNamespace <https://example.org/lab> ;
    sbol:type <https://identifiers.org/SBO:0000251> .
"#;
    match sbol_convert::upgrade_from_sbol2(sbol3_input, RdfFormat::Turtle) {
        Err(UpgradeError::NotSbol2) => {}
        other => panic!("expected NotSbol2 error, got {other:?}"),
    }
}

#[test]
fn upgrade_options_default_preserves_backport_triples() {
    let path = workspace_fixture("single_cd.ttl");
    let input = std::fs::read_to_string(&path).unwrap();
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2(&input, RdfFormat::Turtle).expect("upgrade");
    let backport_triples: Vec<_> = document
        .rdf_graph()
        .triples()
        .iter()
        .filter(|t| {
            t.predicate
                .as_str()
                .starts_with("https://sbols.org/backport/2_3#")
        })
        .collect();
    assert!(
        !backport_triples.is_empty(),
        "default options should emit backport triples"
    );
}

#[test]
fn upgrade_options_without_backport_drops_archived_triples() {
    let path = workspace_fixture("single_cd.ttl");
    let input = std::fs::read_to_string(&path).unwrap();
    let mut options = UpgradeOptions::default();
    options.preserve_backport = false;
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2_with(&input, RdfFormat::Turtle, options).expect("upgrade");
    let backport_triples: Vec<_> = document
        .rdf_graph()
        .triples()
        .iter()
        .filter(|t| {
            t.predicate
                .as_str()
                .starts_with("https://sbols.org/backport/2_3#")
        })
        .collect();
    assert!(
        backport_triples.is_empty(),
        "preserve_backport=false should drop archived triples"
    );
}

#[test]
fn path_helper_works_for_turtle_extension() {
    let _ = Path::new(""); // keep import live
    let path = workspace_fixture("single_cd.ttl");
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2_path(&path).expect("upgrade by path");
    assert_eq!(document.components().count(), 1);
}

#[test]
fn path_helper_accepts_sbol2_rdfxml_xml_extension() {
    let path = workspace_fixture("real/implementation_example.xml");
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2_path(&path).expect("upgrade .xml path");
    assert!(
        document.implementations().count() >= 1 || document.components().count() >= 1,
        "expected .xml SBOL 2 fixture to upgrade into typed SBOL 3 objects"
    );
}

#[test]
fn attachment_properties_upgrade_to_native_sbol3() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .

<https://example.org/lab/cd/1>
    a sbol:ComponentDefinition ;
    sbol:persistentIdentity <https://example.org/lab/cd> ;
    sbol:displayId "cd" ;
    sbol:version "1" ;
    sbol:type biopax:Dna ;
    sbol:attachment <https://example.org/lab/att/1> .

<https://example.org/lab/att/1>
    a sbol:Attachment ;
    sbol:persistentIdentity <https://example.org/lab/att> ;
    sbol:displayId "att" ;
    sbol:version "1" ;
    sbol:source <https://files.example/att.txt> ;
    sbol:hash "abcdef" ;
    sbol:hashAlgorithm "sha3-256" .
"#;
    let (document, report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    assert!(report.is_clean(), "warnings: {:?}", report.warnings());
    let triples = document.rdf_graph().triples();

    assert!(
        triples.iter().any(|t| {
            t.subject.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/cd")
                && t.predicate.as_str() == "http://sbols.org/v3#hasAttachment"
                && t.object.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/att")
        }),
        "sbol2:attachment should upgrade to native sbol3:hasAttachment with identity rewriting"
    );
    assert!(
        triples.iter().any(|t| {
            t.subject.as_iri().map(|i| i.as_str()) == Some("https://example.org/lab/1/att")
                && t.predicate.as_str() == "http://sbols.org/v3#hashAlgorithm"
                && t.object.as_literal().map(|l| l.value()) == Some("sha3-256")
        }),
        "sbol2:hashAlgorithm should upgrade to native sbol3:hashAlgorithm"
    );
    assert!(
        triples.iter().all(|t| {
            t.predicate.as_str() != "https://sbols.org/backport/2_3#sbol2_attachment"
                && t.predicate.as_str() != "https://sbols.org/backport/2_3#sbol2_hashAlgorithm"
        }),
        "native attachment properties must not be archived as unknown backport predicates"
    );
}

#[test]
fn versioned_prov_and_measure_children_nest_under_their_parent() {
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix prov: <http://www.w3.org/ns/prov#> .
@prefix om: <http://www.ontology-of-units-of-measure.org/resource/om-2/> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .

<https://example.org/lab/act/1>
    a prov:Activity ;
    sbol:displayId "act" ;
    sbol:persistentIdentity <https://example.org/lab/act> ;
    sbol:version "1" ;
    prov:qualifiedUsage <https://example.org/lab/act/use/1> ;
    prov:qualifiedAssociation <https://example.org/lab/act/assoc/1> .

<https://example.org/lab/act/use/1>
    a prov:Usage ;
    sbol:displayId "use" ;
    sbol:persistentIdentity <https://example.org/lab/act/use> ;
    sbol:version "1" ;
    prov:entity <https://example.org/lab/cd/1> ;
    prov:hadRole <http://sbols.org/v2#design> .

<https://example.org/lab/act/assoc/1>
    a prov:Association ;
    sbol:displayId "assoc" ;
    sbol:persistentIdentity <https://example.org/lab/act/assoc> ;
    sbol:version "1" ;
    prov:agent <https://example.org/lab/agent/1> .

<https://example.org/lab/agent/1>
    a prov:Agent ;
    sbol:displayId "agent" ;
    sbol:persistentIdentity <https://example.org/lab/agent> ;
    sbol:version "1" .

<https://example.org/lab/cd/1>
    a sbol:ComponentDefinition ;
    sbol:displayId "cd" ;
    sbol:persistentIdentity <https://example.org/lab/cd> ;
    sbol:version "1" ;
    sbol:type biopax:DnaRegion ;
    sbol:measure <https://example.org/lab/cd/mass/1> .

<https://example.org/lab/cd/mass/1>
    a om:Measure ;
    sbol:displayId "mass" ;
    sbol:persistentIdentity <https://example.org/lab/cd/mass> ;
    sbol:version "1" ;
    om:hasNumericalValue "1.5"^^<http://www.w3.org/2001/XMLSchema#float> ;
    om:hasUnit om:gram .
"#;
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    let nt = document.write(RdfFormat::NTriples).expect("serialize");
    for child in [
        "https://example.org/lab/1/act/use",
        "https://example.org/lab/1/act/assoc",
        "https://example.org/lab/1/cd/mass",
    ] {
        assert!(
            nt.contains(&format!("<{child}> ")),
            "missing nested child {child} in:\n{nt}"
        );
    }
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));

    let (sbol2_graph, _report) = sbol_convert::downgrade(&document).expect("downgrade");
    let sbol2_nt = sbol2_graph
        .write(RdfFormat::NTriples)
        .expect("serialize SBOL 2");
    for child in [
        "https://example.org/lab/act/use/1",
        "https://example.org/lab/act/assoc/1",
        "https://example.org/lab/cd/mass/1",
    ] {
        assert!(
            sbol2_nt.contains(&format!("<{child}> ")),
            "downgrade lost {child}:\n{sbol2_nt}"
        );
    }
}

#[test]
fn extension_objects_gain_sbol_marker_types() {
    // SBOL 3.1.0 §6.11: an object of another vocabulary's class (PROV, OM,
    // custom) carries `sbol:TopLevel` or `sbol:Identified` as well. A plain
    // nested annotation without SBOL identity stays outside the data model.
    let input = r#"
@prefix sbol: <http://sbols.org/v2#> .
@prefix prov: <http://www.w3.org/ns/prov#> .
@prefix om: <http://www.ontology-of-units-of-measure.org/resource/om-2/> .
@prefix biopax: <http://www.biopax.org/release/biopax-level3.owl#> .
@prefix myapp: <http://myapp.org/> .

<https://example.org/lab/act>
    a prov:Activity ;
    sbol:displayId "act" ;
    sbol:persistentIdentity <https://example.org/lab/act> ;
    prov:qualifiedUsage <https://example.org/lab/act/use> .

<https://example.org/lab/act/use>
    a prov:Usage ;
    sbol:displayId "use" ;
    sbol:persistentIdentity <https://example.org/lab/act/use> ;
    prov:entity <https://example.org/lab/cd> .

<https://example.org/lab/sheet>
    a myapp:Datasheet ;
    sbol:displayId "sheet" ;
    sbol:persistentIdentity <https://example.org/lab/sheet> .

<https://example.org/lab/cd>
    a sbol:ComponentDefinition ;
    sbol:displayId "cd" ;
    sbol:persistentIdentity <https://example.org/lab/cd> ;
    sbol:type biopax:DnaRegion ;
    prov:wasGeneratedBy <https://example.org/lab/act> ;
    sbol:measure <https://example.org/lab/cd/mass> ;
    myapp:information <https://example.org/lab/cd/info> .

<https://example.org/lab/cd/mass>
    a om:Measure ;
    sbol:displayId "mass" ;
    sbol:persistentIdentity <https://example.org/lab/cd/mass> ;
    om:hasNumericalValue "1.5"^^<http://www.w3.org/2001/XMLSchema#float> ;
    om:hasUnit om:gram .

<https://example.org/lab/cd/info>
    a myapp:Information ;
    myapp:note "plain annotation" .
"#;
    let (document, _report) =
        sbol_convert::upgrade_from_sbol2(input, RdfFormat::Turtle).expect("upgrade");
    let nt = document.write(RdfFormat::NTriples).expect("serialize");
    let marker = |iri: &str, class: &str| {
        format!(
            "<{iri}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://sbols.org/v3#{class}> ."
        )
    };
    for (iri, class) in [
        ("https://example.org/lab/act", "TopLevel"),
        ("https://example.org/lab/sheet", "TopLevel"),
        ("https://example.org/lab/act/use", "Identified"),
        ("https://example.org/lab/cd/mass", "Identified"),
    ] {
        assert!(
            nt.contains(&marker(iri, class)),
            "{iri} is not typed {class}:\n{nt}"
        );
    }
    for class in ["TopLevel", "Identified"] {
        assert!(
            !nt.contains(&marker("https://example.org/lab/cd/info", class)),
            "plain annotation gained {class}:\n{nt}"
        );
    }
    document
        .check()
        .unwrap_or_else(|report| panic!("validation failed: {report:?}"));
}
