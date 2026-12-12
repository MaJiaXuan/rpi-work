//! These tests need no client, executor, filesystem, Agent or model.
use serde_json::{Value, json};
use work_core::api::events::WireEventProjection as _;
use work_core::api::{
    PendingDialog, Snapshot, WireEvent,
    events::{dialog_from_wire, normalize_event},
};
use work_core::{ConnectionState, EventKind, OutputMode, SettlementOutcome};

fn wire(kind: &str, data: Value) -> WireEvent {
    WireEvent {
        id: None,
        seq: None,
        event_type: kind.into(),
        data,
    }
}

// Accept owned JSON so fixture calls can build each independent case inline.
#[allow(clippy::needless_pass_by_value)]
fn permission(options: Value, response_id: Value) -> PendingDialog {
    dialog_from_wire(&wire(
        "ui_dialog_request",
        json!({
            "requestId":"ui-id", "jsonRpcRequestId":response_id,
            "ui":{"purpose":"permission","acpPermission":{"options":options}}
        }),
    ))
    .unwrap()
    .unwrap()
}

fn options() -> Value {
    json!([
        {"optionId":"deny-7","name":"No","kind":"reject_once"},
        {"optionId":"allow-9","name":"Yes","kind":"allow_once"}
    ])
}

#[test]
fn snapshot_sparse_defaults_and_legacy_alias_keep_the_original_wire_shape() {
    let snapshot: Snapshot =
        serde_json::from_value(json!({"sessionId":"s","has_more":true})).unwrap();
    assert_eq!(
        serde_json::to_value(snapshot).unwrap(),
        json!({
            "sessionId":"s","status":null,"messages":[],"total":0,"truncated":false,
            "lastSeq":0,"pendingResume":false,"pendingDialog":null,"pendingDialogs":[],
            "latestSettlement":null,"leafId":null,"firstId":null,"lastId":null,"hasMore":true,"events":[]
        })
    );
}

#[test]
fn snapshot_retains_opaque_history_and_pending_request_identity() {
    let messages = json!([{"entryId":"entry","role":"assistant","content":[
        {"type":"thinking","thinking":"opaque runtime history"},
        {"type":"text","text":"public"},
        {"type":"image","data":"fixture-image","mimeType":"image/png"},
        {"type":"toolCall","id":"call","arguments":{"future":true}}
    ]}]);
    let ui = json!({"question":"Choose","options":["A"],"future":{"version":2}});
    let dialogs = json!([
        {"requestId":"one","responseId":7,"toolCallId":"call","ui":ui},
        {"requestId":"two","responseId":"7","ui":ui}
    ]);
    let snapshot: Snapshot = serde_json::from_value(json!({
        "sessionId":"s","status":"awaiting_input","messages":messages,
        "pendingDialog":dialogs[0],"pendingDialogs":dialogs,"lastSeq":9,
        "events":[{"seq":9,"event":{"type":"ready","opaque":true}}]
    }))
    .unwrap();
    let encoded = serde_json::to_value(snapshot).unwrap();
    assert_eq!(encoded["messages"], messages);
    assert_eq!(encoded["pendingDialogs"][0]["responseId"], 7);
    assert_eq!(encoded["pendingDialogs"][1]["responseId"], "7");
    assert_eq!(encoded["pendingDialog"]["ui"], ui);
    assert_eq!(encoded["events"][0]["event"]["opaque"], true);
}

#[test]
fn dialog_decoding_preserves_raw_ids_and_rejects_only_the_existing_invalid_shape() {
    for id in [json!(7), json!("7")] {
        let dialog = permission(options(), id.clone());
        assert_eq!(dialog.response_id, Some(id));
        assert_eq!(dialog.ui.raw["acpPermission"]["options"], options());
    }
    assert!(
        dialog_from_wire(&wire("ui_dialog_request", json!({"ui":[]})))
            .unwrap()
            .is_none()
    );
    assert!(
        dialog_from_wire(&wire("ui_dialog_request", json!({"requestId":"r","ui":[]}))).is_err()
    );
}

#[test]
fn wire_identity_prefers_explicit_id_then_sequence_then_exact_fingerprint() {
    let event = WireEvent {
        id: Some("native-id".into()),
        seq: Some(4),
        ..wire("ready", json!({}))
    };
    let event = event.into_core_event().unwrap();
    assert_eq!(event.id, "native-id");
    assert_eq!(event.seq, Some(4));
    assert_eq!(
        event.kind,
        EventKind::ConnectionChanged(ConnectionState::Online)
    );
    let event = WireEvent {
        seq: Some(4),
        ..wire("ready", json!({}))
    };
    assert_eq!(event.into_core_event().unwrap().id, "seq-4");
    assert_eq!(
        wire("ready", json!({"future":1}))
            .into_core_event()
            .unwrap()
            .id,
        "event-ready-{\"future\":1}"
    );
}

#[test]
fn required_tool_fields_fail_without_echoing_the_event_payload() {
    for kind in [
        "tool_execution_start",
        "tool_execution_update",
        "tool_execution_end",
    ] {
        for id in [Value::Null, json!(7)] {
            let error = normalize_event(kind, &json!({"toolCallId":id,"secret":"do-not-echo"}))
                .unwrap_err();
            assert_eq!(error.to_string(), "event is missing toolCallId");
            assert!(!format!("{error:?}").contains("do-not-echo"));
        }
    }
}

#[test]
fn missing_tool_name_does_not_replace_an_observed_name() {
    let mut run = work_core::RunProjection::new("run");
    for (index, payload) in [
        json!({"toolCallId":"call"}),
        json!({"toolCallId":"call","toolName":"vendor.inspect"}),
        json!({"toolCallId":"call","toolName":null}),
    ]
    .into_iter()
    .enumerate()
    {
        let kind = normalize_event("tool_execution_start", &payload).unwrap();
        if payload["toolName"].is_null() {
            assert!(matches!(&kind, EventKind::ToolStarted { name, .. } if name.is_empty()));
        }
        run.apply(work_core::Event {
            id: index.to_string(),
            seq: None,
            kind,
        });
    }
    assert!(
        matches!(&run.blocks[..], [work_core::MessageBlock::ToolCall { name, .. }] if name == "vendor.inspect")
    );
}

#[test]
fn connection_end_and_settlement_remain_distinct() {
    assert_eq!(
        normalize_event("ready", &json!({})).unwrap(),
        EventKind::ConnectionChanged(ConnectionState::Online)
    );
    assert_eq!(
        normalize_event("agent_start", &json!({})).unwrap(),
        EventKind::Accepted
    );
    assert_eq!(
        normalize_event("agent_end", &json!({})).unwrap(),
        EventKind::AgentEnd
    );
    let event = normalize_event(
        "agent_settled",
        &json!({
            "aborted":true,"usage":{"inputTokens":3,"output":4,"cacheRead":5,"cache_write":6}
        }),
    )
    .unwrap();
    let EventKind::AgentSettled {
        outcome,
        usage: Some(usage),
        ..
    } = event
    else {
        panic!("expected settlement usage")
    };
    assert_eq!(outcome, SettlementOutcome::Interrupted);
    assert_eq!(usage.input_tokens, Some(3));
    assert_eq!(usage.output_tokens, Some(4));
    assert_eq!(usage.cache_read_tokens, Some(5));
    assert_eq!(usage.cache_write_tokens, Some(6));
}

#[test]
fn only_public_assistant_text_is_presented() {
    let event = normalize_event(
        "message_end",
        &json!({"message":{
            "role":"assistant","entryId":"m","content":[
                {"type":"thinking","text":"private"},
                {"type":"image","text":"not public","data":"fixture"},
                {"type":"unknown","text":"not public"},
                {"type":"text","text":"public"}
            ]
        }}),
    )
    .unwrap();
    assert_eq!(
        event,
        EventKind::TextSnapshots {
            message_id: "m".into(),
            snapshots: vec![("m-text-3".into(), "public".into())],
            thinking: Vec::new(),
            authoritative: true,
            failure: None,
        }
    );
    for role in ["user", "tool", "toolResult"] {
        assert_eq!(
            normalize_event(
                "message_end",
                &json!({"message":{"role":role,"content":"text"}})
            )
            .unwrap(),
            EventKind::Ignored
        );
    }
}

#[test]
fn reasoning_and_tool_deltas_stay_separate_from_public_prose() {
    // Reasoning streams as its own block so the UI can render it collapsed
    // instead of appending it to the assistant's public prose.
    assert_eq!(
        normalize_event(
            "message_update",
            &json!({"eventType":"thinking_delta","contentIndex":0,"delta":"private"})
        )
        .unwrap(),
        EventKind::ThinkingDelta {
            block_id: "assistant-message-thinking-0".into(),
            delta: "private".into(),
        }
    );
    assert_eq!(
        normalize_event(
            "message_update",
            &json!({"eventType":"tool_call_delta","delta":"private"})
        )
        .unwrap(),
        EventKind::Ignored
    );
    let event = normalize_event(
        "message_end",
        &json!({"message":{
            "role":"assistant","entryId":"m","content":[
                {"type":"thinking","thinking":"plan"},
                {"type":"text","text":"answer"}
            ]
        }}),
    )
    .unwrap();
    assert_eq!(
        event,
        EventKind::TextSnapshots {
            message_id: "m".into(),
            snapshots: vec![("m-text-1".into(), "answer".into())],
            thinking: vec![("m-thinking-0".into(), "plan".into())],
            authoritative: true,
            failure: None,
        }
    );
}

#[test]
fn image_tool_results_are_unchanged() {
    let result = json!({"content":[{"type":"image","data":"fixture","mimeType":"image/png"},{"type":"text","text":"caption"}]});
    let event = normalize_event(
        "tool_execution_update",
        &json!({"toolCallId":"t","partialResult":result}),
    )
    .unwrap();
    let EventKind::ToolOutput {
        tool_id,
        content,
        mode,
        ..
    } = event
    else {
        panic!("expected tool output")
    };
    assert_eq!(tool_id, "t");
    assert_eq!(mode, OutputMode::Snapshot);
    assert_eq!(serde_json::from_str::<Value>(&content).unwrap(), result);

    let result = json!({"content":[{"type":"file","data":"fixture","mediaType":"image/png"},{"type":"text","text":"caption"}]});
    let EventKind::ToolFinished {
        result: content, ..
    } = normalize_event(
        "tool_execution_end",
        &json!({"toolCallId":"t","result":result}),
    )
    .unwrap()
    else {
        panic!("expected tool result")
    };
    assert_eq!(serde_json::from_str::<Value>(&content).unwrap(), result);
}

#[test]
fn delegation_estimate_survives_replay_without_becoming_tool_text() {
    use work_core::{Event, MessageBlock, RunProjection};

    let mut run = RunProjection::new("session");
    let apply = |run: &mut RunProjection, kind: &str, data: Value, seq: u64| {
        run.apply(Event {
            id: seq.to_string(),
            seq: Some(seq),
            kind: normalize_event(kind, &data).unwrap(),
        });
    };
    for (seq, id, name) in [
        (1, "delegate", "functions.delegate_task"),
        (2, "other", "read"),
    ] {
        apply(
            &mut run,
            "tool_execution_start",
            json!({"toolCallId":id,"toolName":name}),
            seq,
        );
    }
    for (seq, id, progress) in [
        (3, "delegate", 65),
        (4, "other", 20),
        (5, "delegate", 100),
        (2, "delegate", 4),
    ] {
        apply(
            &mut run,
            "tool_execution_update",
            json!({"toolCallId":id,"partialResult":{
                "content":[{"type":"text","text":"Observed text"}],
                "details":{"kind":"rpi-delegation-progress","progressPercent":progress}
            }}),
            seq,
        );
    }
    assert_eq!(run.estimated_tool_progress_percent("delegate"), Some(65));
    assert_eq!(
        run.display_snapshot()
            .estimated_tool_progress_percent("delegate"),
        Some(65)
    );
    assert_eq!(run.estimated_tool_progress_percent("other"), None);
    assert!(
        matches!(&run.blocks[0], MessageBlock::ToolCall { output, .. } if output == "Observed text")
    );
    apply(
        &mut run,
        "tool_execution_end",
        json!({"toolCallId":"delegate","result":"complete"}),
        6,
    );
    assert_eq!(run.estimated_tool_progress_percent("delegate"), None);
    assert!(
        matches!(&run.blocks[0], MessageBlock::ToolCall { output, .. } if output == "complete")
    );
}

#[test]
fn final_delegate_percent_is_separate_from_output_and_survives_settlement() {
    use work_core::{DelegateProgress, Event, MessageBlock, RunProjection};
    for (name, percent, expected) in [
        ("functions.delegate_task", json!(0), Some(0)),
        ("delegate_task", json!(100), Some(100)),
        ("delegate_task", json!(73), Some(73)),
        ("delegate_task", json!(101), None),
        ("delegate_task", json!("42"), None),
        ("read", json!(20), None),
    ] {
        let mut run = RunProjection::new("test");
        for (index, (kind, data)) in [
            (
                "tool_execution_start",
                json!({"toolCallId":"call","toolName":name}),
            ),
            (
                "tool_execution_end",
                json!({"toolCallId":"call","result":{
                    "content":[{"type":"text","text":"Review complete"}],
                    "details":{"progressPercent":percent}
                }}),
            ),
            ("agent_settled", json!({"outcome":"completed"})),
        ]
        .into_iter()
        .enumerate()
        {
            run.apply(Event {
                id: index.to_string(),
                seq: Some(index as u64),
                kind: normalize_event(kind, &data).unwrap(),
            });
        }
        assert_eq!(
            run.display_snapshot().delegate_progress("call"),
            expected.map(DelegateProgress::Reported)
        );
        assert_eq!(run.estimated_tool_progress_percent("call"), None);
        assert!(
            matches!(&run.blocks[0], MessageBlock::ToolCall { output, .. } if output == "Review complete")
        );
        run.apply(Event {
            id: "restart".into(),
            seq: Some(4),
            kind: normalize_event(
                "tool_execution_start",
                &json!({"toolCallId":"call","toolName":name}),
            )
            .unwrap(),
        });
        assert_eq!(run.delegate_progress("call"), None);
    }
}

#[test]
fn compaction_survives_connection_loss_until_main_lane_completion() {
    use work_core::{Event, RunProjection};

    let mut run = RunProjection::new("session");
    for (index, (name, data, expected)) in [
        (
            "compaction_progress",
            json!({"lane":"main","active":true}),
            Some(true),
        ),
        (
            "compaction_progress",
            json!({"lane":"child","active":false}),
            Some(true),
        ),
        ("connection_reconnecting", json!({}), Some(true)),
        ("resync_required", json!({}), Some(true)),
        ("connection_online", json!({}), Some(true)),
        ("compaction_progress", json!({"active":false}), Some(false)),
        ("compaction_progress", json!({"active":true}), Some(true)),
        ("agent_settled", json!({"outcome":"completed"}), Some(false)),
        ("operation_accepted", json!({"command":"prompt"}), None),
        ("compaction_progress", json!({"active":true}), Some(true)),
        ("agent_start", json!({}), Some(true)),
    ]
    .into_iter()
    .enumerate()
    {
        run.apply(Event {
            id: index.to_string(),
            seq: Some(index as u64),
            kind: normalize_event(name, &data).unwrap(),
        });
        assert_eq!(
            run.display_snapshot().compaction_active,
            expected,
            "{name} {data}"
        );
    }
}

#[test]
fn acp_selection_uses_exact_ids_and_cancel_is_never_inferred_allow() {
    let dialog = permission(options(), json!(7));
    for (name, id) in [("No", "deny-7"), ("Yes", "allow-9")] {
        assert_eq!(
            dialog
                .acp_permission_result(Some(&json!({"kind":"selector","values":[name]})))
                .unwrap(),
            json!({"outcome":{"outcome":"selected","optionId":id}})
        );
    }
    let cancelled = json!({"outcome":{"outcome":"cancelled"}});
    assert_eq!(dialog.acp_permission_result(None).unwrap(), cancelled);
    assert_eq!(dialog.acp_permission_policy(false).unwrap(), cancelled);
    assert_eq!(
        dialog.acp_permission_policy(true).unwrap(),
        json!({"outcome":{"outcome":"selected","optionId":"allow-9"}})
    );
    let denied_only = permission(
        json!([{"optionId":"deny","name":"No","kind":"reject_always"}]),
        json!("id"),
    );
    assert_eq!(denied_only.acp_permission_policy(true).unwrap(), cancelled);
}

#[test]
fn acp_rejects_ambiguous_and_forged_answers_without_changing_policy_semantics() {
    let dialog = permission(options(), json!(7));
    for answer in [
        json!({}),
        json!({"kind":"input","values":["Yes"]}),
        json!({"kind":"selector","values":[]}),
        json!({"kind":"selector","values":["Yes","No"]}),
        json!({"kind":"selector","values":["unlisted"]}),
    ] {
        assert!(dialog.acp_permission_result(Some(&answer)).is_err());
    }
    for result in [
        json!({}),
        json!({"outcome":{"outcome":"selected","optionId":"forged"}}),
        json!({"outcome":{"outcome":"cancelled","optionId":"allow-9"}}),
    ] {
        assert!(dialog.validate_acp_permission_result(&result).is_err());
    }
    let mut ambiguous = options();
    ambiguous[1]["name"] = json!("No");
    assert!(
        permission(ambiguous, json!(7))
            .acp_permission_result(Some(&json!({"kind":"selector","values":["No"]})))
            .is_err()
    );
    let mut duplicate = options();
    duplicate[1]["optionId"] = json!("deny-7");
    assert!(
        permission(duplicate, json!(7))
            .acp_permission_policy(true)
            .is_err()
    );
    let unknown = permission(
        json!([{"optionId":"x","name":"Yes","kind":"unknown"}]),
        json!(7),
    );
    assert!(
        unknown
            .acp_permission_result(Some(&json!({"kind":"selector","values":["Yes"]})))
            .is_err()
    );
    let mut missing = dialog;
    missing.response_id = None;
    assert!(missing.acp_permission_result(None).is_err());
    assert!(missing.acp_permission_policy(false).is_err());
    // Preserve the original opt-in policy helper: it validates the negotiated
    // option payload, not the transport's outstanding request/response identity.
    assert_eq!(
        missing.acp_permission_policy(true).unwrap(),
        json!({"outcome":{"outcome":"selected","optionId":"allow-9"}})
    );
}
