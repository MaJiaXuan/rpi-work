use serde_json::json;
use std::{fs, path::PathBuf};
use work_node_runtime::workspace::LocalWorkspace;

const ID: &str = "f736be4c-776c-41cb-9188-07cd5afba702";

#[tokio::test]
async fn project_catalog_preview_and_continuation_are_scoped() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let transcripts = root.join("transcripts");
    let owner = LocalWorkspace::with_session_dir(
        env!("CARGO_BIN_EXE_work-server-rpc-fixture").into(),
        root.join("data"),
        Some(transcripts.clone()),
    )
    .unwrap();
    let project = owner
        .create_project_directory("CLI", &root.join("project"), false)
        .await
        .unwrap();
    let other = owner
        .create_project_directory("Other", &root.join("other"), false)
        .await
        .unwrap();
    let cwd = PathBuf::from(&project.path).canonicalize().unwrap();
    let path = project.path.trim_start_matches(r"\\?\");
    let dir = transcripts.join(format!(
        "--{}--",
        path.strip_prefix(['/', '\\'])
            .unwrap_or(path)
            .replace(['/', '\\', ':'], "-")
    ));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("cli_{ID}.jsonl"));
    let header = json!({"kind":"header","id":ID,"cwd":cwd,"version":4,"createdAt":1234});
    let msg = json!({"kind":"entry","id":"u","type":"message","lane":"main","message":{"role":"user","content":"CLI message"}});
    let other_branch = json!({"kind":"entry","id":"a","parentId":"u","type":"message","lane":"main","message":{"role":"assistant","content":"old answer"}});
    let rewind = json!({"kind":"lane","lane":"main","leafId":"u"});
    let original = format!("{header}\n{msg}\n{other_branch}\n{rewind}\n{{");
    fs::write(&file, &original).unwrap();
    let lock = fs::File::create(dir.join(format!("cli_{ID}.jsonl.lock"))).unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    assert_eq!(owner.saved_conversations(&other.id).await.unwrap(), vec![]);
    assert!(
        owner
            .preview_saved_conversation(&other.id, ID)
            .await
            .is_err()
    );
    assert!(
        owner
            .continue_saved_conversation(&other.id, ID)
            .await
            .is_err()
    );
    let list = owner.saved_conversations(&project.id).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "CLI message");
    let preview = owner
        .preview_saved_conversation(&project.id, ID)
        .await
        .unwrap();
    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0]["content"], "CLI message");
    assert_eq!(owner.sessions().await.unwrap(), vec![]);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    drop(lock);
    // A failed identity handshake must not publish the new session.
    assert!(
        owner
            .continue_saved_conversation(&project.id, ID)
            .await
            .is_err()
    );
    assert_eq!(owner.sessions().await.unwrap(), vec![]);
    fs::write(cwd.join("test-saved-session"), ID).unwrap();
    let opened = owner
        .continue_saved_conversation(&project.id, ID)
        .await
        .unwrap();
    assert_eq!(opened.session_id, ID);
    assert_eq!(opened.project_id, Some(project.id));
    assert_eq!(owner.sessions().await.unwrap().len(), 1);
    owner.shutdown().await;
}

#[tokio::test]
#[ignore = "requires WORK_TEST_RPI and an isolated RPI_CODING_AGENT_DIR"]
async fn real_native_writer_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let bin = PathBuf::from(std::env::var_os("WORK_TEST_RPI").unwrap());
    let sessions = root.join("sessions");
    let owner =
        LocalWorkspace::with_session_dir(bin.clone(), root.join("data"), Some(sessions.clone()))
            .unwrap();
    let project = owner
        .create_project_directory("CLI", &root.join("project"), false)
        .await
        .unwrap();
    let cli = || {
        use std::io::{BufRead, BufReader};
        let mut child = std::process::Command::new(&bin)
            .args([
                "--mode",
                "rpc",
                "--offline",
                "--no-extensions",
                "--session-id",
                ID,
                "--session-dir",
            ])
            .arg(&sessions)
            .current_dir(&project.path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.contains("ready"), "{line}");
        child
    };
    let mut child = cli();
    assert_eq!(
        owner.saved_conversations(&project.id).await.unwrap()[0].id,
        ID
    );
    owner
        .preview_saved_conversation(&project.id, ID)
        .await
        .unwrap();
    assert!(
        owner
            .continue_saved_conversation(&project.id, ID)
            .await
            .is_err()
    );
    assert_eq!(owner.sessions().await.unwrap(), vec![]);
    child.stdin.take();
    child.wait().unwrap();
    let opened = owner
        .continue_saved_conversation(&project.id, ID)
        .await
        .unwrap();
    assert_eq!(opened.session_id, ID);
    owner.close_idle_session(ID).await.unwrap();
    let mut child = cli();
    child.stdin.take();
    child.wait().unwrap();
    owner.shutdown().await;
}
