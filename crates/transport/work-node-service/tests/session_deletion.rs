#[path = "../../../../tests/support/legacy_fixture.rs"]
mod legacy_fixture;

use fs2::FileExt;
use std::{fs, path::PathBuf, time::Duration};
use work_node_runtime::workspace::{LocalError, LocalWorkspace, WorkspaceError};

#[derive(Clone, Copy, Debug)]
enum Read {
    State,
    Snapshot,
    Observer,
}

async fn session_fixture(temp: &tempfile::TempDir) -> (LocalWorkspace, String, PathBuf, PathBuf) {
    let root = temp.path().canonicalize().unwrap();
    let data = root.join("data");
    let transcripts = root.join("transcripts");
    let owner = LocalWorkspace::with_session_dir(
        env!("CARGO_BIN_EXE_work-server-rpc-fixture").into(),
        data.clone(),
        Some(transcripts.clone()),
    )
    .unwrap();
    let project = owner
        .create_project_directory("Delete fixture", &root.join("project"), false)
        .await
        .unwrap();
    let cwd = PathBuf::from(project.path);
    fs::write(cwd.join("test-session-deletion"), []).unwrap();
    let id =
        legacy_fixture::seed_legacy(&data, &project.id, "f736be4c-776c-41cb-9188-07cd5afba701");
    let dir = transcripts.join("--deletion-fixture--");
    fs::create_dir_all(&dir).unwrap();
    let history = dir.join(format!("2026-01-01_{id}.jsonl"));
    let header = serde_json::json!({"kind":"header","version":4,"id":id,"progressFormat":"assistant-progress-v1"});
    fs::write(&history, format!("{header}\n")).unwrap();
    (owner, id, cwd, history)
}

#[tokio::test]
async fn deletion_drains_native_reads_and_protects_active_sessions() {
    for (read, active) in [
        (Read::State, false),
        (Read::Snapshot, false),
        (Read::Observer, false),
        (Read::State, true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (owner, id, cwd, history) = session_fixture(&temp).await;
        owner.open_session(&id).await.unwrap();
        if active {
            owner
                .prompt(&id, "headless-owner-hold-fixture")
                .await
                .unwrap();
        }
        let command = match read {
            Read::State => "get_state",
            Read::Observer | Read::Snapshot => "get_messages",
        };
        fs::write(cwd.join(format!("hold-{command}")), []).unwrap();
        let reader = tokio::spawn({
            let owner = owner.clone();
            let id = id.clone();
            async move {
                match read {
                    Read::State => owner.runtime_state(&id).await.map(drop),
                    Read::Snapshot => owner.snapshot_with_limit(&id, 12).await.map(drop),
                    Read::Observer => owner.observer_snapshot(&id, Some(12)).await.map(drop),
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !cwd.join("read-started").exists() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("native fixture must receive the read before deletion");
        let deletion = owner.delete_session(&id);
        tokio::pin!(deletion);
        let early = tokio::time::timeout(Duration::from_millis(25), &mut deletion).await;
        // Poll once while the deletion is already queued. A fresh background
        // refresh must not reclaim or reopen the session ahead of deletion.
        let late_read = owner.runtime_state(&id);
        tokio::pin!(late_read);
        assert!(futures_util::poll!(&mut late_read).is_pending());
        fs::write(cwd.join("release-read"), []).unwrap();
        reader.await.unwrap().unwrap();
        assert!(
            early.is_err(),
            "{read:?}: delete returned during the read: {early:?}"
        );
        let (result, late_result) = tokio::join!(deletion, late_read);
        if active {
            assert!(
                matches!(result, Err(WorkspaceError::Local(LocalError::Service { ref message, .. })) if message == "Session is busy")
            );
            late_result.unwrap();
            assert!(history.exists());
            assert_eq!(owner.get_session(&id).await.unwrap().status, "running");
        } else {
            result.unwrap();
            assert!(late_result.is_err());
            assert!(!history.exists());
            assert!(owner.get_session(&id).await.is_err());
        }
        owner.shutdown().await;
    }
}

#[tokio::test]
async fn deletion_waits_for_its_retired_host_to_release_the_history_writer() {
    let temp = tempfile::tempdir().unwrap();
    let (owner, id, _, history) = session_fixture(&temp).await;
    owner.open_session(&id).await.unwrap();
    let writer = fs::File::create(history.with_extension("jsonl.lock")).unwrap();
    writer.lock_exclusive().unwrap();

    let deletion = owner.delete_session(&id);
    tokio::pin!(deletion);
    let retire = async {
        while owner.get_session(&id).await.unwrap().status != "offline" {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::select! {
        result = &mut deletion => panic!("deletion returned before the owned writer exited: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(5), retire) => result.expect("the RPC host must retire"),
    }
    // The RPC client can exit before its Host worker releases the history writer.
    assert!(
        tokio::time::timeout(Duration::from_millis(1500), &mut deletion)
            .await
            .is_err()
    );
    assert!(history.exists());
    FileExt::unlock(&writer).unwrap();
    drop(writer);
    deletion.await.unwrap();
    assert!(!history.exists());
    assert!(owner.get_session(&id).await.is_err());
    owner.shutdown().await;
}

#[tokio::test]
async fn deletion_keeps_the_agent_closed_if_the_writer_handoff_times_out() {
    let temp = tempfile::tempdir().unwrap();
    let (owner, id, _, history) = session_fixture(&temp).await;
    owner.open_session(&id).await.unwrap();
    let writer = fs::File::create(history.with_extension("jsonl.lock")).unwrap();
    writer.lock_exclusive().unwrap();

    let result = tokio::time::timeout(Duration::from_secs(10), owner.delete_session(&id))
        .await
        .expect("the writer handoff must be bounded");
    assert!(matches!(result,
        Err(WorkspaceError::Local(LocalError::Service { ref message, .. }))
            if message == "Native session is in use"));
    assert!(history.exists());
    FileExt::unlock(&writer).unwrap();
    drop(writer);

    assert!(owner.runtime_state(&id).await.is_err());
    assert_eq!(owner.get_session(&id).await.unwrap().status, "offline");
    owner.delete_session(&id).await.unwrap();
    assert!(!history.exists());
    owner.shutdown().await;
}

#[tokio::test]
async fn deletion_leaves_an_external_history_writer_and_its_session_intact() {
    let temp = tempfile::tempdir().unwrap();
    let (owner, id, _, history) = session_fixture(&temp).await;
    let writer = fs::File::create(history.with_extension("jsonl.lock")).unwrap();
    writer.lock_exclusive().unwrap();
    let original = fs::read(&history).unwrap();

    assert!(matches!(owner.delete_session(&id).await,
        Err(WorkspaceError::Local(LocalError::Service { ref message, .. }))
            if message == "Native session is in use"));
    assert_eq!(fs::read(&history).unwrap(), original);
    assert_eq!(owner.get_session(&id).await.unwrap().status, "offline");
    FileExt::unlock(&writer).unwrap();
    drop(writer);
    owner.delete_session(&id).await.unwrap();
    assert!(!history.exists());
    owner.shutdown().await;
}

#[tokio::test]
async fn interrupted_delete_keeps_resource_apply_and_authoring_out_of_the_writer_handoff() {
    use serde_json::{Value, json};
    use work_node_api::api::{AuthoringRequest, NativeKind};

    let temp = tempfile::tempdir().unwrap();
    let (owner, id, cwd, history) = session_fixture(&temp).await;
    let project = owner.projects().await.unwrap().pop().unwrap();
    let other = legacy_fixture::seed_legacy(
        &temp.path().join("data"),
        &project.id,
        "76907a29-1421-4110-bb84-c11022680c5a",
    );
    let state = owner
        .authoring(
            &project.id,
            AuthoringRequest::Create {
                id: "draft".into(),
                kind: NativeKind::Skill,
            },
        )
        .await
        .unwrap();
    let draft = &state.drafts[0];
    let store_path = cwd.join(".rpi/work-authoring/store.json");
    let mut store: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
    store["state"]["drafts"][0]["tests"] = json!([{
        "id":"test","revision":draft.revision,"digest":draft.digest,
        "snapshot":draft.path,"sessionId":id,"readback":{},"evidence":null
    }]);
    fs::write(store_path, serde_json::to_vec(&store).unwrap()).unwrap();
    owner.open_session(&id).await.unwrap();
    let writer = fs::File::create(history.with_extension("jsonl.lock")).unwrap();
    writer.lock_exclusive().unwrap();
    let client_request = tokio::spawn({
        let owner = owner.clone();
        let id = id.clone();
        async move { owner.delete_session(&id).await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while owner.get_session(&id).await.unwrap().status != "offline" {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("the native owner must exit before the writer handoff");
    client_request.abort();
    assert!(client_request.await.unwrap_err().is_cancelled());

    let apply = serde_json::from_value(json!({
        "expectedRevision":0,"operationId":"shared-session-race",
        "target":{"mainPackage":"test-package","tools":{"mode":"default"}},
    }))
    .unwrap();
    let apply = owner.native_apply(&id, apply);
    // The second session shares a project and service with the retired one.
    tokio::time::timeout(Duration::from_secs(1), owner.open_session(&other))
        .await
        .expect("another session must remain accessible")
        .unwrap();
    let execute = async {
        loop {
            let result = owner
                .authoring(
                    &project.id,
                    AuthoringRequest::ExecuteTest {
                        id: "draft".into(),
                        test_id: "test".into(),
                        prompt: "fixture test".into(),
                    },
                )
                .await;
            // Project authoring can refuse admission during a native lock probe.
            // Exercise the session open stage after that independent check passes.
            if !matches!(&result, Err(WorkspaceError::Local(LocalError::Service { message, .. })) if message == "session lifecycle busy")
            {
                return result;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::pin!(apply, execute);
    tokio::select! {
        result = &mut apply => panic!("resource apply entered an outstanding handoff: {result:?}"),
        result = &mut execute => panic!("authoring entered an outstanding handoff: {result:?}"),
        () = tokio::time::sleep(Duration::from_millis(25)) => {}
    }
    assert!(history.exists());
    FileExt::unlock(&writer).unwrap();
    drop(writer);
    let (applied, executed) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(apply, execute)
    })
    .await
    .expect("both waiters must finish after native writer release");
    assert!(matches!(
        applied,
        Err(WorkspaceError::Local(LocalError::NotFound(_)))
    ));
    assert!(
        matches!(executed, Err(WorkspaceError::Local(LocalError::Service { ref message, .. })) if message == "unknown session")
    );
    assert!(!history.exists());
    assert_eq!(owner.get_session(&other).await.unwrap().status, "ready");
    owner.shutdown().await;
}

#[tokio::test]
async fn releasing_agent_refuses_busy_and_blocks_background_reacquisition() {
    for busy in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (owner, id, _, history) = session_fixture(&temp).await;
        owner.open_session(&id).await.unwrap();
        if busy {
            owner
                .prompt(&id, "headless-owner-hold-fixture")
                .await
                .unwrap();
        }
        let result = owner.close_idle_session(&id).await;
        assert!(history.exists());
        if busy {
            assert!(result.is_err());
            assert_eq!(owner.get_session(&id).await.unwrap().status, "running");
        } else {
            result.unwrap();
            assert!(owner.session_access(&id).await.is_err());
            assert!(owner.subscribe(&id, 0).await.is_err());
            assert!(owner.runtime_state(&id).await.is_err());
            assert_eq!(owner.get_session(&id).await.unwrap().status, "offline");
            owner.open_session(&id).await.unwrap();
            owner.session_access(&id).await.unwrap();
        }
        owner.shutdown().await;
    }
}
