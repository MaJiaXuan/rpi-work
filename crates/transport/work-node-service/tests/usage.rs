//! HTTP usage contract and opt-in test with the installed native saved-session reader.
#[path = "../../../../tests/support/legacy_fixture.rs"]
mod legacy_fixture;

use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use work_client::WorkClient;
use work_core::api::usage::{
    UsageBatchQuery, UsageChanges, UsageEntriesQuery, UsageQuery, UsageReport,
};
use work_node_runtime::workspace::LocalWorkspace;
use work_node_service::{HttpServer, ServerConfig};

#[tokio::test]
async fn usage_requires_authentication_and_validates_the_range() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let owner = Arc::new(
                LocalWorkspace::new(root.path().join("no-host"), root.path().join("data")).unwrap(),
            );
            let mut server = serve(owner.clone());
            let origin = format!("http://{}/", server.address());
            let query = UsageQuery {
                start_ms: 100,
                end_ms: 200,
            };
            let client = WorkClient::new(&origin).unwrap();
            let unauthenticated = reqwest::Client::new()
                .post(format!("{origin}api/v1/usage/query"))
                .header("x-rpi-web", "1")
                .json(&query)
                .send()
                .await
                .unwrap();
            assert_eq!(unauthenticated.status(), 401);
            let unauthorized = reqwest::Client::new()
                .post(format!("{origin}api/v1/usage/entries"))
                .header("x-rpi-web", "1")
                .json(&query)
                .send()
                .await
                .unwrap();
            assert_eq!(unauthorized.status(), 401);
            client.login("usage-fixture").await.unwrap();
            let batch = |ranges| UsageBatchQuery {
                start_ms: 100,
                end_ms: 200,
                ranges,
            };
            assert!(client.usage_batch(batch(vec![query; 169])).await.is_err());
            assert!(
                client
                    .usage_batch(batch(vec![UsageQuery {
                        start_ms: 50,
                        end_ms: 200
                    }]))
                    .await
                    .is_err()
            );
            assert!(
                client
                    .usage_entries(UsageEntriesQuery {
                        start_ms: 100,
                        end_ms: 200,
                        cursor: None,
                        limit: Some(0)
                    })
                    .await
                    .is_err()
            );
            let empty = client
                .usage_entries(UsageEntriesQuery {
                    start_ms: 100,
                    end_ms: 200,
                    cursor: Some("expired".into()),
                    limit: None,
                })
                .await
                .unwrap();
            assert!(empty.reset && !empty.has_more && empty.entries.is_empty());
            assert!(!empty.next_cursor.is_empty());
            assert_eq!(
                client.usage_query(query).await.unwrap(),
                UsageReport::default()
            );
            assert!(
                client
                    .usage_query(UsageQuery {
                        start_ms: 200,
                        end_ms: 200
                    })
                    .await
                    .is_err()
            );
            server.drain().await.unwrap();
            owner.shutdown().await;
        })
        .await;
}

#[tokio::test]
#[ignore = "requires WORK_TEST_USAGE_RPI pointing to a native rpi binary with --resource-session-read"]
async fn usage_reads_saved_native_sessions_and_deduplicates_a_fork() {
    tokio::task::LocalSet::new().run_until(async {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let sessions = root.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let rpi = std::env::var_os("WORK_TEST_USAGE_RPI").expect("native rpi executable");
        let owner = Arc::new(LocalWorkspace::with_session_dir(rpi.into(), data.clone(), Some(sessions.clone())).unwrap());
        let project = owner.create_project("Usage fixture", None, false).await.unwrap();
        let cwd = Path::new(&project.path);
        let ids = ["usage-parent", "usage-fork"];
        for id in ids { legacy_fixture::seed_legacy(&data, &project.id, id); }
        let shared = "019a0000-0000-7000-8000-000000000001";
        let entry = |id: &str, seq: u64, parent: Value, time: u64, model: &str, input: u64| json!({
            "kind":"entry", "lane":"main", "type":"message", "id":id, "seq":seq,
            "timestamp":time, "parentId":parent,
            "message": {"kind":"assistant", "role":"assistant", "api":"openai-completions",
                "provider":"openai", "model":model, "timestamp":time, "stopReason":"stop",
                "content":[{"type":"text","text":"private fixture transcript"}],
                "usage":{"input":input,"output":4,"cacheRead":2,"cacheWrite":1,"totalTokens":input + 7,
                    "cost":{"input":0.1,"output":0.1,"cacheRead":0.01,"cacheWrite":0.04,"total":0.25}}}
        });
        let first = entry(shared, 1, Value::Null, 100, "base-model", 11);
        let mut fork = Vec::with_capacity(130);
        fork.push(first.clone());
        let mut parent = shared.to_owned();
        for seq in 2..=129 {
            let id = format!("nonusage-{seq}");
            fork.push(json!({"kind":"entry","lane":"main","type":"message","id":id,"seq":seq,
                "timestamp":100,"parentId":parent,"message":{"kind":"user","role":"user","content":"fixture","timestamp":100}}));
            parent = id;
        }
        fork.push(entry("019a0000-0000-7000-8000-000000000002", 130, json!(parent), 115, "other-model", 19));
        let original = [saved(&sessions, cwd, ids[0], 0, &[first]), saved(&sessions, cwd, ids[1], 1, &fork)];
        let mut server = serve(owner.clone());
        let client = WorkClient::new(&format!("http://{}/", server.address())).unwrap();
        client.login("usage-fixture").await.unwrap();
        let query = UsageQuery { start_ms: 100, end_ms: 120 };
        let report = client.usage_query(query).await.unwrap();
        assert_eq!(report, owner.usage_query(query).await.unwrap());
        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(report.incomplete_sessions, 0, "{wire}");
        assert_eq!(report.sessions.len(), 2, "{wire}");
        assert!(!report.truncated && report.skipped_records == 0);
        assert_eq!(report.sessions.iter().map(|row| row.requests).sum::<u64>(), 2);
        assert_eq!(report.sessions.iter().map(|row| row.input.unwrap()).sum::<u64>(), 30);
        assert!(report.sessions.iter().all(|row| row.cache_read == Some(2) && row.cache_write == Some(1) && row.cost == Some(0.25)));
        assert!(!wire.to_string().contains("private fixture transcript"));
        for (path, before) in &original { assert_eq!(&std::fs::read_to_string(path).unwrap(), before); }
        let batch = client.usage_batch(UsageBatchQuery { start_ms: 100, end_ms: 120,
            ranges:vec![query,UsageQuery{start_ms:100,end_ms:115},UsageQuery{start_ms:115,end_ms:120}]}).await.unwrap();
        assert_eq!(batch.sessions, report.sessions);
        assert_eq!(batch.buckets.iter().map(|b| b.requests).collect::<Vec<_>>(), [2,1,1]);
        assert_eq!(batch.buckets[0].metrics.cost,Some(0.5));
        assert_eq!(batch.buckets[1].metrics.input,Some(11));
        let mut sync = UsageEntriesQuery {start_ms:100, end_ms:120, cursor:None, limit:Some(1)};
        let first = client.usage_entries(sync.clone()).await.unwrap();
        assert!(first.reset && first.has_more);
        sync.cursor = Some(first.next_cursor.clone());
        let mut wrong = sync.clone(); wrong.end_ms += 1;
        assert!(client.usage_entries(wrong).await.is_err());
        let next = client.usage_entries(sync.clone()).await.unwrap();
        assert_eq!(next,client.usage_entries(sync.clone()).await.unwrap());
        sync.cursor = Some(next.next_cursor.clone());
        let mut entries = first.entries;
        entries.extend(next.entries);
        if next.has_more { entries.extend(poll(&client,&mut sync).await.entries); }
        assert_eq!(entries.len(),2);
        let owner_id = &report.sessions.iter().find(|row| row.model.as_deref() == Some("base-model")).unwrap().session_id;
        assert!(entries.iter().any(|row| row.key.entry_id == shared && &row.key.session_id == owner_id), "{entries:?} vs {owner_id}");
        assert!(!serde_json::to_string(&entries).unwrap().contains("private fixture transcript"));
        let unchanged = poll(&client,&mut sync).await;
        assert!(unchanged.entries.is_empty() && unchanged.removed.is_empty());
        // A failed read is not a tombstone. A later valid branch replaces the old entry
        // with a backdated record, even though no registry timestamp moved.
        std::fs::write(&original[1].0, "corrupt").unwrap();
        let failed = poll(&client,&mut sync).await;
        assert!(failed.incomplete_sessions > 0 && failed.removed.is_empty());
        let old = fork.pop().unwrap();
        let replacement = "019a0000-0000-7000-8000-000000000003";
        fork.push(entry(replacement,130,old["parentId"].clone(),101,"late",5));
        saved(&sessions,cwd,ids[1],1,&fork);
        let delta = poll(&client,&mut sync).await;
        assert_eq!(delta.removed.len(),1);
        assert_eq!(delta.removed[0].entry_id,old["id"].as_str().unwrap());
        assert_eq!(delta.entries.len(),1);
        assert_eq!(delta.entries[0].key.entry_id,replacement);
        assert_eq!(delta.entries[0].timestamp,101);
        sync.start_ms = 101;
        let expired = poll(&client,&mut sync).await;
        assert_eq!(expired.removed.len(),1);
        assert_eq!(expired.removed[0].entry_id,shared);
        assert!(owner.sessions().await.unwrap().iter().all(|summary| !matches!(summary.status.as_str(), "running" | "ready")));
        server.drain().await.unwrap();
        owner.shutdown().await;
    }).await;
}

async fn poll(client: &WorkClient, sync: &mut UsageEntriesQuery) -> UsageChanges {
    let mut result = UsageChanges::default();
    for _ in 0..12 {
        let page = client.usage_entries(sync.clone()).await.unwrap();
        assert!(!page.reset && !page.truncated);
        assert!(page.entries.len() + page.removed.len() <= sync.limit.unwrap());
        sync.cursor = Some(page.next_cursor);
        result.entries.extend(page.entries);
        result.removed.extend(page.removed);
        result.incomplete_sessions = page.incomplete_sessions;
        if !page.has_more {
            return result;
        }
    }
    panic!("nonterminating usage cursor");
}

fn serve(owner: Arc<LocalWorkspace>) -> HttpServer {
    HttpServer::start(
        owner,
        ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            password: "usage-fixture".into(),
            allowed_hosts: vec![],
            node_id: "usage-isolated".into(),
            assets: None,
            web_proxy: false,
            allow_sharing: true,
        },
    )
    .unwrap()
}

fn saved(
    root: &Path,
    cwd: &Path,
    session: &str,
    created: u64,
    entries: &[Value],
) -> (std::path::PathBuf, String) {
    let header = json!({"kind":"header","version":4,"id":session,"createdAt":created,"cwd":cwd,"progressFormat":"assistant-progress-v1"});
    let text = std::iter::once(&header)
        .chain(entries)
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let path = root.join(format!("fixture_{session}.jsonl"));
    std::fs::write(&path, &text).unwrap();
    std::fs::write(path.with_extension("jsonl.lock"), "native writer identity").unwrap();
    std::fs::write(path.with_extension("jsonl.progress.jsonl"), format!("{}\n", json!({
        "format":"assistant-progress-v1","session_id":session,"state":{"sequence":0,"frames":[]}
    }))).unwrap();
    (path, text)
}

#[tokio::test]
#[ignore = "requires WORK_TEST_USAGE_RPI and real saved history byte limits"]
async fn saved_history_halves_oversize_pages_and_respects_the_message_budget() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let sessions = root.path().join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    let rpi = std::env::var_os("WORK_TEST_USAGE_RPI").unwrap();
    let owner =
        LocalWorkspace::with_session_dir(rpi.into(), data.clone(), Some(sessions.clone())).unwrap();
    let project = owner
        .create_project("Page sizes", None, false)
        .await
        .unwrap();
    let id = "usage-pages";
    legacy_fixture::seed_legacy(&data, &project.id, id);
    let query = UsageQuery {
        start_ms: 1,
        end_ms: 10,
    };
    for (count, size) in [(129, 43 * 1024), (1025, 1)] {
        let mut parent = Value::Null;
        let messages = (1..=count).map(|seq| {
            let key = format!("019a0000-0000-7000-8000-{seq:012x}");
            let row=json!({"kind":"entry","lane":"main","type":"message","id":key,"seq":seq,
                "timestamp":3,"parentId":parent,
                "message":{"kind":"assistant","role":"assistant","api":"openai-completions",
                    "provider":"openai","model":"test-model","timestamp":3,"stopReason":"stop",
                    "content":[{"type":"text","text":"x".repeat(size)}],
                    "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,
                        "cost":{"input":0.0,"output":0.0,"cacheRead":0.0,"cacheWrite":0.0,"total":0.0}}}});
            parent=json!(key);
            row
        }).collect::<Vec<_>>();
        saved(&sessions, Path::new(&project.path), id, 1, &messages);
        let report = owner.usage_query(query).await.unwrap();
        assert_eq!(report.sessions.len(), 1, "{report:?}");
        assert_eq!(report.sessions[0].requests, count.min(1024));
        assert_eq!(report.truncated, count > 1024);
        assert_eq!(report.incomplete_sessions, u64::from(count > 1024));
    }
    owner.shutdown().await;
}
