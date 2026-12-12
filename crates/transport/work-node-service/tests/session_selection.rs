//! A restarted native host must use its own session's confirmed selections.

#[path = "../../../../tests/support/legacy_fixture.rs"]
mod legacy_fixture;

use serde_json::{Value, json};
use std::path::PathBuf;
use work_client::LocalWorkspace;

#[tokio::test]
async fn native_model_and_thinking_survive_host_and_node_restarts() {
    // The optional native smoke run uses an isolated rpi agent directory with
    // provider-a and provider-b both supplying shared-model, and defaults a/low.
    let runtime = std::env::var_os("WORK_TEST_SESSION_SELECTION_RPI").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_work-server-rpc-fixture")),
        PathBuf::from,
    );
    let real_runtime = std::env::var_os("WORK_TEST_SESSION_SELECTION_RPI").is_some();
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("node");
    let make_owner = || {
        LocalWorkspace::with_session_dir(
            runtime.clone(),
            data.clone(),
            Some(root.path().join("sessions")),
        )
        .unwrap()
    };
    let owner = make_owner();
    let project = owner
        .create_project("model memory", None, false)
        .await
        .unwrap();
    let seed = |slot: &str| {
        let id = if real_runtime {
            format!("12345678-abcd-4abc-8def-12345678900{slot}")
        } else {
            format!("session-selection-fixture-{slot}")
        };
        legacy_fixture::seed_legacy(&data, &project.id, &id)
    };
    let first = seed("1");
    let second = seed("2");

    let initial: Value = owner
        .command_data(&first, "get_state", Value::Null)
        .await
        .unwrap();
    assert_eq!(initial["provider"], "provider-a");
    owner
        .set_model_with_provider(&first, "shared-model", "provider-b")
        .await
        .unwrap();
    owner.set_thinking_level(&first, "high").await.unwrap();
    owner.set_thinking_level(&second, "medium").await.unwrap();
    assert!(
        owner
            .set_model_with_provider(&first, "shared-model", "missing-provider")
            .await
            .is_err()
    );

    owner.suspend().await;
    // A command is also an entry point for a cold session, before the UI reads it.
    assert_selection(&owner, &first, "provider-b", "high").await;
    owner.shutdown().await;
    drop(owner);

    let reopened = make_owner();
    reopened.open_session(&first).await.unwrap();
    assert_selection(&reopened, &first, "provider-b", "high").await;
    assert_selection(&reopened, &second, "provider-a", "medium").await;
    if !real_runtime {
        // Older hosts can acknowledge set_model without returning the identifiers.
        reopened.set_model(&second, "shared-model").await.unwrap();
        reopened.suspend().await;
        assert_selection(&reopened, &second, "provider-b", "medium").await;

        let fallback = PathBuf::from(&project.path).join("provider-b-fallback");
        std::fs::write(&fallback, []).unwrap();
        assert!(
            reopened
                .command_data::<Value>(&first, "prompt", json!({"message":"fixture only"}))
                .await
                .is_err(),
            "a successful RPC for a different provider must not unlock the run"
        );
        std::fs::remove_file(fallback).unwrap();
        let disabled = PathBuf::from(project.path).join("provider-b-disabled");
        std::fs::write(disabled, []).unwrap();
        reopened.suspend().await;
        assert!(
            reopened
                .command_data::<Value>(&first, "prompt", json!({"message":"fixture only"}))
                .await
                .is_err()
        );
        reopened
            .set_model_with_provider(&first, "shared-model", "provider-a")
            .await
            .unwrap();
        assert_selection(&reopened, &first, "provider-a", "high").await;
    }
    reopened.shutdown().await;
}

#[test]
fn model_defaults_use_an_isolated_agent_directory() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let worker = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "global_model_selection_worker", "--nocapture"])
        .env("WORK_TEST_MODEL_DEFAULT_ROOT", root.path())
        .env("RPI_CODING_AGENT_DIR", root.path().join("agent"))
        .output()
        .unwrap();
    assert!(
        worker.status.success(),
        "worker failed: {}\n{}",
        String::from_utf8_lossy(&worker.stdout),
        String::from_utf8_lossy(&worker.stderr)
    );
}

#[tokio::test]
async fn global_model_selection_worker() {
    let Some(root) = std::env::var_os("WORK_TEST_MODEL_DEFAULT_ROOT").map(PathBuf::from) else {
        return;
    };
    let agent = root.join("agent");
    std::fs::create_dir(&agent).unwrap();
    let settings = agent.join("settings.json");
    std::fs::write(
        &settings,
        br#"{"defaultProvider":"provider-a","defaultModel":"shared-model","theme":"dark"}"#,
    )
    .unwrap();
    let data = root.join("node");
    let owner = LocalWorkspace::with_session_dir(
        env!("CARGO_BIN_EXE_work-server-rpc-fixture").into(),
        data.clone(),
        Some(root.join("sessions")),
    )
    .unwrap();
    let project = owner
        .create_project("Default model", None, false)
        .await
        .unwrap();
    let first = legacy_fixture::seed_legacy(
        &data,
        &project.id,
        "session-selection-fixture-default-first",
    );
    let second = legacy_fixture::seed_legacy(
        &data,
        &project.id,
        "session-selection-fixture-default-second",
    );
    let fresh = legacy_fixture::seed_legacy(
        &data,
        &project.id,
        "session-selection-fixture-default-fresh",
    );
    assert_selection(&owner, &second, "provider-a", "low").await;
    owner
        .command_data::<Value>(
            &first,
            "set_model",
            json!({"modelId":"shared-model","provider":"provider-b","rememberDefault":true}),
        )
        .await
        .unwrap();
    owner
        .command_data::<Value>(
            &first,
            "set_thinking_level",
            json!({"level":"high","rememberDefault":true}),
        )
        .await
        .unwrap();
    assert_selection(&owner, &first, "provider-b", "high").await;
    assert_selection(&owner, &second, "provider-a", "low").await;
    assert_selection(&owner, &fresh, "provider-b", "high").await;
    assert!(owner.command_data::<Value>(&first, "set_model", json!({"modelId":"shared-model","provider":"missing-provider","rememberDefault":true})).await.is_err());
    let saved: Value = serde_json::from_slice(&std::fs::read(settings).unwrap()).unwrap();
    assert_eq!(
        saved,
        json!({"defaultProvider":"provider-b","defaultModel":"shared-model","defaultThinkingLevel":"high","theme":"dark"})
    );
    owner.shutdown().await;
}

async fn assert_selection(owner: &LocalWorkspace, session: &str, provider: &str, thinking: &str) {
    let actual = owner.runtime_state(session).await.unwrap();
    assert_eq!(actual.model_id.as_deref(), Some("shared-model"));
    assert_eq!(actual.provider.as_deref(), Some(provider));
    assert_eq!(actual.thinking_level.as_deref(), Some(thinking));
}
