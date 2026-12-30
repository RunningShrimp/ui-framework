//! Integration tests for A2UI 1.0 recursive default-deny sandbox validation and compilation.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_ax::genui::{
    A2uiCompiler, DIAG_EI07_HITL_GATED, MAX_GENUI_BYTES, MAX_GENUI_DEPTH, MAX_GENUI_NODES,
    TOOL_GENUI_DESTRUCTIVE, TrustCatalog, genui_payload_digest, validate_a2ui_jsonl,
    validate_a2ui_jsonl_bytes,
};
use forma_kernel::{ActionIntent, FormaError, InputSource, Role};
use forma_runtime::ir_schema::{CommandNodeId, LayoutDirection, NodeKind};
use forma_runtime::{HitlApprovalProof, HitlLedger, ModifierOp, UiCommand};

fn confirm_payload(
    hitl: &mut HitlLedger,
    source: &str,
    expires_at_ms: Option<u64>,
) -> HitlApprovalProof {
    let req = hitl.request_approval(TOOL_GENUI_DESTRUCTIVE).unwrap();
    hitl.confirm_bound(
        req,
        InputSource::Human,
        None,
        Some(genui_payload_digest(source)),
        expires_at_ms,
    )
    .unwrap()
}

#[test]
fn valid_single_root_tree_compiles_to_real_ui_commands() {
    let source = r#"{"type":"Card","id":"summary","title":"Summary","children":[{"type":"Text","text":"Hello"},{"type":"Button","label":"Open","href":"https://example.com/docs"}]}"#;
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();
    let result = compiler.compile_jsonl(source, &mut hitl, None).unwrap();

    assert_eq!(result.node_count, 3);
    assert_eq!(result.root, Some(CommandNodeId(1)));
    assert!(matches!(
        result.commands.first(),
        Some(UiCommand::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKind::View,
            key: Some(k),
        }) if k == "summary"
    ));
    assert!(result.commands.iter().any(|c| matches!(
        c,
        UiCommand::SetText {
            id: CommandNodeId(2),
            text,
            role_discriminant: 3,
            multiline: false,
        } if text == "Hello"
    )));
    assert!(result.commands.iter().any(|c| matches!(
        c,
        UiCommand::SetModifiers {
            id: CommandNodeId(3),
            ops,
            ..
        } if ops.contains(&ModifierOp::AxRole(Role::Button))
            && ops.contains(&ModifierOp::AxName(String::from("Open")))
    )));
    assert!(matches!(
        result.commands.last(),
        Some(UiCommand::Commit {
            root: CommandNodeId(1)
        })
    ));
}

#[test]
fn multiple_top_level_lines_wrap_in_synthetic_column_root() {
    let source =
        "{\"type\":\"Text\",\"text\":\"First\"}\n\n{\"type\":\"Badge\",\"label\":\"Ready\"}\n";
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();
    let result = compiler.compile_jsonl(source, &mut hitl, None).unwrap();

    assert_eq!(result.node_count, 2);
    assert_eq!(result.root, Some(CommandNodeId(1)));
    assert!(result.commands.iter().any(|c| matches!(
        c,
        UiCommand::SetModifiers {
            id: CommandNodeId(1),
            ops,
            ..
        } if ops.contains(&ModifierOp::Direction(LayoutDirection::Column))
    )));
    let inserts = result
        .commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                UiCommand::InsertChild {
                    parent: CommandNodeId(1),
                    ..
                }
            )
        })
        .count();
    assert_eq!(inserts, 2);
}

#[test]
fn empty_payload_compiles_to_empty_batch() {
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();
    let result = compiler.compile_jsonl("  \n\t\n", &mut hitl, None).unwrap();
    assert_eq!(result.node_count, 0);
    assert_eq!(result.root, None);
    assert!(result.commands.is_empty());
}

#[test]
fn rejects_recursive_xss_html_injection_and_event_handlers() {
    let payloads = [
        r#"{"type":"Text","text":"<ScRiPt>alert(1)</script>"}"#,
        r#"{"type":"Card","children":[{"type":"Column","children":[{"type":"Text","text":"<IF\tRAME src=x>"}]}]}"#,
        r#"{"type":"Text","text":"<object data='evil'>"}"#,
        r#"{"type":"Text","text":"<embed src='evil'>"}"#,
        r#"{"type":"Button","label":"Click","onClick":"run()"}"#,
        r#"{"type":"Card","props":{"ONERROR":"boom"}}"#,
        r#"{"type":"Text","text":"<img onError = alert(1)>"}"#,
        r#"{"type":"Card","props":{"footer":{"type":"Iframe"}}}"#,
    ];
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();
    for payload in payloads {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 0, "should reject: {payload}");
        assert!(report.preview_labels.is_empty(), "leaked label: {payload}");
        assert!(!report.diagnostics.is_empty(), "missing diag: {payload}");
        assert!(
            compiler.compile_jsonl(payload, &mut hitl, None).is_err(),
            "compiler should reject: {payload}"
        );
    }
}

#[test]
fn enforces_url_scheme_allowlist_and_permits_safe_urls() {
    let bad_urls = [
        r#"{"type":"Button","label":"Go","href":"JaVa\tScRiPt:alert(1)"}"#,
        r#"{"type":"Button","label":"Go","href":"VbScRiPt:msgbox(1)"}"#,
        r#"{"type":"Button","label":"Go","src":"DATA:text/html,boom"}"#,
        r#"{"type":"Button","label":"Go","href":"ftp://files.example.com/a"}"#,
        r#"{"type":"Button","label":"Go","src":"file:///etc/passwd"}"#,
    ];
    for payload in bad_urls {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 0, "should reject URL: {payload}");
        assert!(!report.diagnostics.is_empty());
    }

    let ok_urls = [
        r#"{"type":"Button","label":"Docs","href":"https://example.com/guide"}"#,
        r#"{"type":"Button","label":"Local","href":"http://localhost:8080/health"}"#,
        r#"{"type":"Button","label":"Rel","href":"/settings/profile:edit"}"#,
        r##"{"type":"Button","label":"Anchor","href":"#top"}"##,
    ];
    for payload in ok_urls {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 1, "should accept URL: {payload}");
        assert!(report.diagnostics.is_empty(), "{report:?}");
    }
}

#[test]
fn default_deny_catalog_blocks_unlisted_components_and_props_unless_allowed() {
    let custom_prop = r#"{"type":"Text","text":"Hi","secret_prop":"nope"}"#;
    let report = validate_a2ui_jsonl(custom_prop);
    assert_eq!(report.accepted_nodes, 0);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.contains("TrustCatalog") && d.contains("secret_prop"))
    );

    let custom_comp = r#"{"type":"Sparkline","label":"CPU"}"#;
    assert_eq!(validate_a2ui_jsonl(custom_comp).accepted_nodes, 0);

    let extended = TrustCatalog::default_a2ui()
        .with_component("Sparkline")
        .with_prop("secret_prop")
        .with_scheme("mailto");
    let compiler = A2uiCompiler::new(extended.clone());
    let mut hitl = HitlLedger::new();
    assert_eq!(
        compiler
            .compile_jsonl(custom_prop, &mut hitl, None)
            .unwrap()
            .node_count,
        1
    );
    assert_eq!(
        compiler
            .compile_jsonl(custom_comp, &mut hitl, None)
            .unwrap()
            .node_count,
        1
    );
    let mailto = r#"{"type":"Button","label":"Email","href":"mailto:ops@example.com"}"#;
    let mail_report = forma_ax::genui::validate_a2ui_jsonl_with(mailto, &extended);
    assert_eq!(mail_report.accepted_nodes, 1);
}

#[test]
fn enforces_dos_bounds_invalid_utf8_and_malformed_json() {
    let catalog = TrustCatalog::default_a2ui();
    let invalid_utf8 = &[0xFF, 0xFE, 0xFD];
    let utf8_report = validate_a2ui_jsonl_bytes(invalid_utf8, &catalog);
    assert_eq!(utf8_report.accepted_nodes, 0);
    assert!(utf8_report.diagnostics.iter().any(|d| d.contains("UTF-8")));

    let mut hitl = HitlLedger::new();
    let compiler = A2uiCompiler::default_a2ui();
    assert!(
        compiler
            .compile_jsonl_bytes(invalid_utf8, &mut hitl, None)
            .is_err()
    );

    let huge = format!(
        "{{\"type\":\"Text\",\"text\":\"{}\"}}",
        "x".repeat(MAX_GENUI_BYTES + 1)
    );
    assert!(
        validate_a2ui_jsonl(&huge)
            .diagnostics
            .iter()
            .any(|d| d.contains("MAX_GENUI_BYTES"))
    );

    let children = (0..MAX_GENUI_NODES)
        .map(|i| format!("{{\"type\":\"Text\",\"text\":\"n{i}\"}}"))
        .collect::<Vec<_>>()
        .join(",");
    let too_many = format!("{{\"type\":\"Column\",\"children\":[{children}]}}");
    assert!(
        validate_a2ui_jsonl(&too_many)
            .diagnostics
            .iter()
            .any(|d| d.contains("MAX_GENUI_NODES"))
    );

    let mut deep = String::from(r#"{"type":"Text","text":"leaf"}"#);
    for _ in 0..MAX_GENUI_DEPTH {
        deep = format!(r#"{{"type":"Column","children":[{deep}]}}"#);
    }
    assert!(
        validate_a2ui_jsonl(&deep)
            .diagnostics
            .iter()
            .any(|d| d.contains("MAX_GENUI_DEPTH"))
    );

    let bad_json = validate_a2ui_jsonl("{not json\n{\"type\":\"Text\",\"text\":\"ok\"}");
    assert_eq!(bad_json.accepted_nodes, 1);
    assert!(
        bad_json
            .diagnostics
            .iter()
            .any(|d| d.contains("malformed JSONL"))
    );
}

#[test]
fn compiler_enforces_ei08_accessible_name_on_interactive_nodes() {
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();
    for bad in [
        r#"{"type":"Button"}"#,
        r#"{"type":"Button","label":"   \t"}"#,
        r#"{"type":"Card","role":"link","title":""}"#,
    ] {
        let err = compiler.compile_jsonl(bad, &mut hitl, None).unwrap_err();
        assert!(
            matches!(err, FormaError::MissingAccessibleName { .. }),
            "expected MissingAccessibleName for {bad}, got {err:?}"
        );
    }
}

#[test]
fn destructive_actions_require_real_single_use_hitl_proof_from_ledger() {
    let destructive = r#"{"type":"Button","label":"Delete project","destructive":true}"#;
    let risk_destructive = r#"{"type":"Button","label":"Wipe cache","risk":"destructive"}"#;

    // Preview validation always fails closed with DIAG_EI07_HITL_GATED.
    for payload in [
        destructive,
        risk_destructive,
        r#"{"type":"Button","label":"Odd","destructive":"yes"}"#,
        r#"{"type":"Button","label":"Odd","risk":"nuclear"}"#,
    ] {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 0);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains(DIAG_EI07_HITL_GATED)),
            "missing EI-07 diagnostic for {payload}: {report:?}"
        );
    }

    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();

    // Missing proof -> HitlApprovalRequired.
    assert!(matches!(
        compiler.compile_jsonl(destructive, &mut hitl, None),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Wrong tool proof -> rejected.
    let wrong_req = hitl.request_approval("forma/other_tool").unwrap();
    let wrong_proof = hitl.confirm(wrong_req, InputSource::Human).unwrap();
    assert!(matches!(
        compiler.compile_jsonl(destructive, &mut hitl, Some(&wrong_proof)),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Synthetic confirmation cannot mint a proof.
    let req = hitl.request_approval(TOOL_GENUI_DESTRUCTIVE).unwrap();
    assert!(matches!(
        hitl.confirm(req, InputSource::Agent),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Cross-ledger proof -> rejected.
    let mut other_ledger = HitlLedger::new();
    let other_req = other_ledger
        .request_approval(TOOL_GENUI_DESTRUCTIVE)
        .unwrap();
    let other_proof = other_ledger.confirm(other_req, InputSource::Human).unwrap();
    assert!(matches!(
        compiler.compile_jsonl(destructive, &mut hitl, Some(&other_proof)),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Human-confirmed payload-bound proof works once after validation passes; failed batch preserves proof.
    let proof = hitl
        .confirm_bound(
            req,
            InputSource::Human,
            None,
            Some(genui_payload_digest(destructive)),
            None,
        )
        .unwrap();
    let bad_batch = format!("{destructive}\n{{\"type\":\"Button\"}}");
    assert!(matches!(
        compiler.compile_jsonl(&bad_batch, &mut hitl, Some(&proof)),
        Err(FormaError::MissingAccessibleName { .. })
    ));
    assert!(hitl.is_outstanding(proof.serial()));

    // Unbound proof cannot authorize destructive compilation.
    let unbound_req = hitl.request_approval(TOOL_GENUI_DESTRUCTIVE).unwrap();
    let unbound_proof = hitl.confirm(unbound_req, InputSource::Human).unwrap();
    assert!(matches!(
        compiler.compile_jsonl(destructive, &mut hitl, Some(&unbound_proof)),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Payload substitution fails closed.
    let substituted_proof = confirm_payload(&mut hitl, risk_destructive, None);
    assert!(matches!(
        compiler.compile_jsonl(destructive, &mut hitl, Some(&substituted_proof)),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    let compiled = compiler
        .compile_jsonl(destructive, &mut hitl, Some(&proof))
        .unwrap();
    assert_eq!(compiled.node_count, 1);
    assert!(compiled.commands.iter().any(|c| matches!(
        c,
        UiCommand::SetModifiers { ops, .. }
            if ops.contains(&ModifierOp::ActionIntent(ActionIntent::Destructive))
    )));

    // Replaying the same single-use proof fails closed.
    assert!(matches!(
        compiler.compile_jsonl(destructive, &mut hitl, Some(&proof)),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Multi-destructive batch with 1 valid bound proof succeeds and redeems exactly once.
    let two_destructive = format!("{destructive}\n{risk_destructive}");
    let proof2 = confirm_payload(&mut hitl, &two_destructive, Some(10_000));
    let invalid_multi = format!("{two_destructive}\n{{\"type\":\"Button\"}}");
    assert!(matches!(
        compiler.compile_jsonl_at(&invalid_multi, &mut hitl, Some(&proof2), 1_000),
        Err(FormaError::MissingAccessibleName { .. })
    ));
    assert!(hitl.is_outstanding(proof2.serial()));

    // Expired proof fails closed at now_ms == expires_at_ms.
    let expired_proof = confirm_payload(&mut hitl, &two_destructive, Some(1_000));
    assert!(matches!(
        compiler.compile_jsonl_at(&two_destructive, &mut hitl, Some(&expired_proof), 1_000),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    let compiled_multi = compiler
        .compile_jsonl_at(&two_destructive, &mut hitl, Some(&proof2), 9_999)
        .unwrap();
    assert_eq!(compiled_multi.node_count, 2);
    assert!(!hitl.is_outstanding(proof2.serial()));
    let destructive_modifiers = compiled_multi
        .commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                UiCommand::SetModifiers { ops, .. }
                    if ops.contains(&ModifierOp::ActionIntent(ActionIntent::Destructive))
            )
        })
        .count();
    assert_eq!(destructive_modifiers, 2);

    // Replaying the multi-destructive proof fails closed.
    assert!(matches!(
        compiler.compile_jsonl_at(&two_destructive, &mut hitl, Some(&proof2), 9_999),
        Err(FormaError::HitlApprovalRequired { .. })
    ));
}

#[test]
fn nested_props_risk_and_destructive_cannot_bypass_ei07() {
    let nested_destructive = r#"{"type":"Button","label":"Run","props":{"risk":"destructive"}}"#;
    let nested_bogus = r#"{"type":"Button","label":"Run","props":{"risk":"bogus"}}"#;
    let nested_deep =
        r#"{"type":"Button","label":"Run","props":{"action":[{"risk":"destructive"}]}}"#;
    let nested_typed = r#"{"type":"Button","label":"Run","props":{"action":{"type":"Text","text":"Warn","risk":"destructive"}}}"#;

    for payload in [nested_destructive, nested_bogus, nested_deep, nested_typed] {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 0, "should gate: {payload}");
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains(DIAG_EI07_HITL_GATED)),
            "missing EI-07 diagnostic for {payload}: {report:?}"
        );
    }

    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();

    // Bogus nested risk is rejected even if a proof is supplied, without burning the proof.
    let bogus_proof = confirm_payload(&mut hitl, nested_bogus, None);
    assert!(
        compiler
            .compile_jsonl(nested_bogus, &mut hitl, Some(&bogus_proof))
            .is_err()
    );
    assert!(hitl.is_outstanding(bogus_proof.serial()));

    // Valid nested destructive risk requires HITL proof and emits ActionIntent::Destructive.
    for payload in [nested_destructive, nested_deep, nested_typed] {
        assert!(matches!(
            compiler.compile_jsonl(payload, &mut hitl, None),
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        let proof = confirm_payload(&mut hitl, payload, None);
        let result = compiler
            .compile_jsonl(payload, &mut hitl, Some(&proof))
            .unwrap();
        assert!(result.commands.iter().any(|c| matches!(
            c,
            UiCommand::SetModifiers { ops, .. }
                if ops.contains(&ModifierOp::ActionIntent(ActionIntent::Destructive))
        )));
    }
}

#[test]
fn rejects_obfuscated_inline_handlers_and_control_char_urls_without_false_positives() {
    let obfuscated = [
        r#"{"type":"Text","text":"on\u0000click=alert(1)"}"#,
        r#"{"type":"Text","text":"o\tnclick=alert(1)"}"#,
        r#"{"type":"Text","text":"o\nnclick=alert(1)"}"#,
        r#"{"type":"Text","text":"<img on\u0000click=alert(1)>"}"#,
        r#"{"type":"Text","text":"<img o\tnclick=alert(1)>"}"#,
        r#"{"type":"Button","label":"Bad","href":"https://example.com/\u0000evil"}"#,
        r#"{"type":"Button","label":"Bad","href":"https://example.com/\nX-Test:1"}"#,
        r#"{"type":"Button","label":"Bad","src":"https://example.com/\tfoo"}"#,
    ];
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();
    for payload in obfuscated {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 0, "should reject: {payload}");
        assert!(!report.diagnostics.is_empty(), "missing diag: {payload}");
        assert!(
            compiler.compile_jsonl(payload, &mut hitl, None).is_err(),
            "compiler should reject: {payload}"
        );
    }

    // Benign strings containing words ending in "on=" must not false-positive.
    let benign = [
        r#"{"type":"Text","text":"button=1"}"#,
        r#"{"type":"Text","text":"action=save&option=2"}"#,
    ];
    for payload in benign {
        let report = validate_a2ui_jsonl(payload);
        assert_eq!(report.accepted_nodes, 1, "false positive: {payload}");
        assert!(report.diagnostics.is_empty(), "{report:?}");
    }
}
