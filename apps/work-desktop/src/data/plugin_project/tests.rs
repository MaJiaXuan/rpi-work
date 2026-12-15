use super::query::page;
use super::*;
use std::{fs, sync::Arc};

#[test]
fn operations_bind_arguments_to_the_granted_capability() {
    let cases = [
        ("desktop.files.list", json!({"path":""}), false),
        ("desktop.files.read", json!({"path":"src/lib.rs"}), false),
        (
            "desktop.files.search",
            json!({"mode":"text","directory":"","query":"demo"}),
            false,
        ),
        (
            "desktop.files.save",
            json!({"path":"notes.md","content":"new","expectedSha256":"0".repeat(64)}),
            true,
        ),
        ("desktop.git.status", json!({}), false),
        (
            "desktop.git.diff",
            json!({"path":"notes.md","staged":false}),
            false,
        ),
        ("desktop.git.history", json!({"path":"notes.md"}), false),
        ("desktop.tasks.run", json!({"suite":"git"}), true),
        ("desktop.tasks.status", json!({}), false),
        (
            "desktop.network.get",
            json!({"url":"https://example.org/"}),
            true,
        ),
        (
            "desktop.agent.run",
            json!({"model":{"id":"demo","provider":"example"},"prompt":"Review"}),
            true,
        ),
    ];
    assert_eq!(cases.len(), work_plugin_api::PROJECT_OPERATIONS.len());
    for (name, mut args, confirm) in cases {
        assert!(work_plugin_api::PROJECT_OPERATIONS.contains(&name));
        let op = Operation::parse(name, args.clone()).unwrap();
        assert_eq!(op.review().is_some(), confirm, "{name}");
        args["projectId"] = json!("foreign");
        assert!(Operation::parse(name, args).is_err(), "{name}");
    }
    for path in [
        "",
        "../a",
        "src//b",
        "/abs",
        "C:/file",
        "a\\b",
        ".env.test",
        "a/.Git/config",
        ".rpi/settings",
        "target/a",
        "node_modules/a",
        "a/./b",
        "a/.deploy/c",
    ] {
        assert!(
            Operation::parse("desktop.files.read", json!({"path":path})).is_err(),
            "{path}"
        );
    }
    for (name, args) in [
        (
            "desktop.tasks.run",
            json!({"suite":"cargo","args":["publish"]}),
        ),
        ("desktop.tasks.run", json!({"suite":"sh"})),
        ("desktop.files.save", json!({"path":"a","content":"b"})),
        (
            "desktop.agent.run",
            json!({"model":{"provider":"demo","id":"model"},"prompt":"/cmd"}),
        ),
        (
            "desktop.files.read",
            json!({"path":"a","capability":"desktop.files.save"}),
        ),
    ] {
        assert!(Operation::parse(name, args).is_err())
    }
}

#[test]
fn panel_only_operations_cannot_enter_desktop_queries() {
    for name in [
        "desktop.tasks.status",
        "desktop.tasks.run",
        "desktop.agent.run",
        "desktop.files.save",
        "desktop.network.get",
    ] {
        let kind = ProjectCapability::parse(name).unwrap();
        assert!(!matches!(kind, ProjectCapability::Query(_)), "{name}");
    }
    assert!(Operation::parse("desktop.files.remove", json!({"path":"a"})).is_err());
    for name in work_plugin_api::PROJECT_OPERATIONS {
        assert!(Operation::parse(name, json!([])).is_err(), "{name}");
        assert!(Operation::parse(name, Value::Null).is_err(), "{name}");
    }
}

#[test]
fn pages_keep_utf8_boundaries_and_full_revision() {
    let text = format!("{}鱼", "x".repeat(8191));
    let first = page(&text, 0).unwrap();
    let last = page(&text, 8191).unwrap();
    assert_eq!(first["nextOffset"], 8191);
    assert_eq!(last["content"], "鱼");
    assert_eq!(first["sha256"], last["sha256"]);
    assert!(last["nextOffset"].is_null());
    assert!(page(&text, 8192).is_err());
    assert!(page(&text, usize::MAX).is_err());
}

#[test]
fn local_project_reads_edits_and_git_share_the_registered_root() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("work");
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q"]);
    git(&["config", "core.autocrlf", "false"]);
    fs::write(root.join("note.txt"), "old\n").unwrap();
    fs::write(root.join(".env"), "hidden").unwrap();
    git(&["add", "note.txt"]);
    git(&[
        "-c",
        "user.name=demo",
        "-c",
        "user.email=demo@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "first",
    ]);
    Node::runtime().unwrap().block_on(async {
        let client = WorkspaceClient::Local(Arc::new(
            work_client::LocalWorkspace::with_session_dir(
                std::env::current_exe().unwrap(),
                base.join("data"),
                Some(base.join("sessions")),
            )
            .unwrap(),
        ));
        let root = root.to_str().unwrap();
        let project = client
            .create_project("test", Some(root), false)
            .await
            .unwrap();
        // Windows registration returns a display path without the verbatim
        // prefix. Use the same registered identity as the inspector does.
        assert_eq!(
            std::fs::canonicalize(&project.path).unwrap(),
            std::path::Path::new(root)
        );
        let root = project.path.as_str();
        let checkout = base.join("linked checkout");
        git(&["worktree", "add", "--detach", "../linked checkout"]);
        let path = checkout.join("note.txt");
        fs::write(&path, "other\n").unwrap();
        let absolute = path
            .to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/");
        for (input, target, linked) in [
            ("note.txt#L1".to_owned(), "note.txt:1".to_owned(), false),
            (format!("{absolute}#L1"), format!("{absolute}:1"), true),
        ] {
            let file =
                work_viewmodel::conversation::markdown::FileReference::parse(&input).unwrap();
            let resolved = DesktopRead::Resolve(file)
                .execute(&client, &project.id)
                .await
                .unwrap();
            assert_eq!(resolved["linkPath"], target);
            assert_eq!(resolved["worktree"], linked);
            assert_eq!(resolved["path"], "note.txt");
        }
        assert_eq!(
            client
                .checkout_file(&project.id, &absolute)
                .await
                .unwrap()
                .content,
            "other\n"
        );
        let call = |name: &str, args| {
            Operation::parse(name, args).unwrap().execute(
                client.clone(),
                project.id.clone(),
                root.into(),
                "archive".into(),
            )
        };
        let read = || call("desktop.files.read", json!({"path":"note.txt"}));
        let list = call("desktop.files.list", json!({"path":""}))
            .await
            .unwrap();
        assert_eq!(list["entries"].as_array().unwrap().len(), 1);
        let old = read().await.unwrap();
        assert_eq!(old["content"], "old\n");
        let save = |content: &str| {
            call(
                "desktop.files.save",
                json!({"path":"note.txt","expectedSha256":old["sha256"],"content":content}),
            )
        };
        assert_eq!(save("changed\n").await.unwrap()["saved"], true);
        // An identical retry is idempotent, but a stale edit must not overwrite it.
        assert_eq!(save("changed\n").await.unwrap()["saved"], true);
        assert!(save("stale edit\n").await.is_err());
        assert_eq!(read().await.unwrap()["content"], "changed\n");
        let search = call(
            "desktop.files.search",
            json!({"directory":"","mode":"text","query":"changed"}),
        )
        .await
        .unwrap();
        assert_eq!(search["hits"][0]["line"], 1);
        let status = call("desktop.git.status", json!({})).await.unwrap();
        assert_eq!(status["files"].as_array().unwrap().len(), 1);
        assert!(status.get("repositoryRoot").is_none());
        let diff = call(
            "desktop.git.diff",
            json!({"path":"note.txt","staged":false}),
        )
        .await
        .unwrap();
        assert!(diff["content"].as_str().unwrap().contains("+changed"));
        let history = call("desktop.git.history", json!({"path":"note.txt"}))
            .await
            .unwrap();
        assert_eq!(history["entries"][0]["commit"]["subject"], "first");
        let test = call("desktop.tasks.run", json!({"suite":"git"}))
            .await
            .unwrap();
        assert_eq!(test["status"], "running");
        assert_eq!(
            jobs::status(&("other".into(), project.id.clone(), root.into())).unwrap()["status"],
            "idle"
        );
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let state = call("desktop.tasks.status", json!({})).await.unwrap();
                if state["status"] != "running" {
                    break state;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(result["id"], test["id"]);
        assert_eq!(result["status"], "passed");
        assert!(
            Operation::parse("desktop.git.status", json!({}))
                .unwrap()
                .execute(client, project.id, "foreign".into(), "archive".into())
                .await
                .is_err()
        );
    });
}

#[test]
#[ignore = "run via tests/e2e/plugin-agent.py with an isolated model fixture"]
fn agent_uses_an_empty_tool_list_and_returns_only_public_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let work = root.join("project");
    fs::create_dir(&work).unwrap();
    let path = work.to_str().unwrap();
    Node::runtime().unwrap().block_on(async {
        let local = work_client::LocalWorkspace::with_session_dir(
            std::env::var_os("PROJECT_FIXTURE_RPI").unwrap().into(),
            root.join("data"),
            Some(root.join("sessions")),
        )
        .unwrap();
        let client = WorkspaceClient::Local(Arc::new(local));
        let project = client
            .create_project("demo", Some(path), false)
            .await
            .unwrap();
        let req = Operation::parse(
            "desktop.agent.run",
            json!({"prompt":"panel-fixture","model":{"id":"fixture","provider":"fixture"}}),
        )
        .unwrap();
        let result = req
            .execute(client, project.id, path.into(), "archive".into())
            .await
            .unwrap();
        assert_eq!(result, json!({"text":"panel-result","truncated":false}));
    });
}
