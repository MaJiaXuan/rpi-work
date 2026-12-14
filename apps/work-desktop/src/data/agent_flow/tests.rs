use super::*;

fn plan() -> Plan {
    Plan::parse(json!({"goal":"flow fixture", "parallel":2,"tasks":[
        {"role":"alpha","task":"alpha-task","deps":[]},
        {"role":"beta","task":"beta-task","deps":[]},
        {"role":"review","task":"review-task","deps":[1,2]}
    ]}))
    .unwrap()
}
fn owner() -> Owner {
    Owner {
        plugin: "rpi-agent-flow".into(),
        digest: "local".into(),
        session: "parent".into(),
        project: "project".into(),
    }
}
#[test]
fn rejects_arbitrary_checkout_and_invalid_dependencies() {
    let mut p = json!({"goal":"x","parallel":2,"tasks":[{"role":"a","task":"x","deps":[]}]});
    for d in [0, 1, 2] {
        p["tasks"][0]["deps"] = json!([d]);
        assert!(Plan::parse(p.clone()).is_err());
    }
    p["tasks"][0]["deps"] = json!([]);
    p["path"] = json!("outside");
    assert!(Plan::parse(p).is_err());
}
#[test]
fn no_cross_owner_reads_and_no_duplicate_launch() {
    let registry = Registry::default();
    let spec = plan();
    let batch = registry.insert(Batch::new(owner(), &spec)).unwrap();
    assert!(registry.insert(Batch::new(owner(), &spec)).is_err());
    let upgraded = Owner {
        digest: "other".into(),
        ..owner()
    };
    let error = registry
        .insert(Batch::new(upgraded.clone(), &spec))
        .err()
        .unwrap();
    assert!(!error.contains("重启"));
    assert!(registry.find(&upgraded).is_none());
    assert!(
        registry
            .find(&Owner {
                session: "other".into(),
                ..owner()
            })
            .is_none()
    );
    let mut b = batch.lock().unwrap();
    assert_eq!(b.next().unwrap().0, 0);
    assert_eq!(b.next().unwrap().0, 1);
    assert!(b.next().is_none());
    b.finish(0, State::Unknown, "lost".into());
    assert!(b.next().is_none());
    assert!(b.workers[2].state == State::Blocked);
    b.finish(1, State::Done, "ok".into());
    b.scheduling = false;
    assert!(!b.active());
}
fn repository(dir: &Path) -> PathBuf {
    let root = dir.join("demo project");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]).unwrap();
    std::fs::write(root.join("file.txt"), "base").unwrap();
    git(&root, &["add", "file.txt"]).unwrap();
    git(
        &root,
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "base",
        ],
    )
    .unwrap();
    std::fs::write(root.join("file.txt"), "private edit").unwrap();
    root
}
#[test]
fn refuses_nested_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = repository(dir.path());
    let nested = root.join("sub");
    std::fs::create_dir(&nested).unwrap();
    assert!(prepare(&nested).is_err());
}

#[test]
#[ignore = "run via tests/e2e/agent-flow.py with an isolated loopback provider"]
fn real_worktree_sessions() {
    let exe = PathBuf::from(std::env::var_os("FLOW_FIXTURE_RPI").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let source = repository(&path);
    let runtime = Arc::new(Node::runtime().unwrap());
    runtime.block_on(async {
        let local=Arc::new(work_client::LocalWorkspace::with_session_dir(exe,path.join("data"),Some(path.join("sessions"))).unwrap());
        let client=WorkspaceClient::Local(local.clone());let plan=plan();
        let node=Node{runtime:runtime.clone(),client:client.clone(),flows:Default::default(),certificate_pin:None,_connection:None};
        let shared=node.flows.insert(Batch::new(owner(),&plan)).unwrap();
        let monitor=shared.clone();let task=tokio::spawn(schedule(client.clone(),shared.clone(),source.clone()));
        let mut partial=false;
        let result=tokio::time::timeout(Duration::from_secs(55),async{
            while !task.is_finished(){
                partial |= monitor.lock().unwrap().workers.iter().any(|w|w.state==State::Running && w.text.contains("working"));
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            task.await.unwrap();
            let (batch,id,branch)={let b=shared.lock().unwrap();
              eprintln!("After question {}", json!(&*b));
              assert!(b.workers[0].state==State::Question && b.workers[1].state==State::Done && b.workers[2].state==State::Blocked);
              (b.id.clone(),b.workers[0].session.clone(),b.workers[0].branch.clone())};
            let reply=json!({"id":batch,"index":0,"operation":"continue","attempt":1,"text":"answer-fixture"});
            assert!(node.control_flow(&owner(),Control::parse(reply.clone()).unwrap()).is_ok());
            assert!(node.control_flow(&owner(),Control::parse(reply).unwrap()).is_err());
            while shared.lock().unwrap().scheduling {tokio::time::sleep(Duration::from_millis(20)).await;}
            {let b=shared.lock().unwrap();assert_eq!(b.workers[0].session,id);assert_eq!(b.workers[0].branch,branch);
            assert_eq!(b.workers[0].attempt,2);assert_eq!(b.workers[1].attempt,1);}
            let extra=json!({"id":batch,"operation":"add","index":3,"attempt":0,"task":{"role":"extra","task":"extra-task","deps":[3]}});
            node.control_flow(&owner(),Control::parse(extra.clone()).unwrap()).unwrap();
            assert!(node.control_flow(&owner(),Control::parse(extra).unwrap()).is_err());
            while !shared.lock().unwrap().workers[3].text.contains("working"){tokio::time::sleep(Duration::from_millis(20)).await;}
            for (op,text) in [("steer","steer-fixture"),("stop","")] {
                let req=json!({"id":batch,"operation":op,"index":3,"attempt":1,"text":text});
                node.control_flow(&owner(),Control::parse(req).unwrap()).unwrap();
                while shared.lock().unwrap().workers[3].pending {tokio::time::sleep(Duration::from_millis(20)).await;}
            }
            while shared.lock().unwrap().scheduling {tokio::time::sleep(Duration::from_millis(20)).await;}
            let before={let b=shared.lock().unwrap();assert!(b.workers[3].state==State::Stopped,"{}",json!(&*b));b.workers[3].session.clone()};
            let retry=json!({"id":batch,"index":3,"operation":"retry","attempt":1});
            node.control_flow(&owner(),Control::parse(retry).unwrap()).unwrap();
            while shared.lock().unwrap().scheduling {tokio::time::sleep(Duration::from_millis(20)).await;}
            let b=shared.lock().unwrap();assert_eq!(b.workers[3].session,before);assert_eq!(b.workers[3].attempt,2);
        }).await;
        let snapshot=json!(&*shared.lock().unwrap());eprintln!("{snapshot}");
        let sessions=client.sessions().await.unwrap();local.shutdown().await;
        assert!(result.is_ok());assert!(partial,"no streaming text before settlement");
        let b=shared.lock().unwrap();assert!(b.workers[..3].iter().all(|w|w.state==State::Done));
        assert_eq!(b.inbox.iter().filter(|m|m["kind"]=="节点已受理").count(),2);
        assert!(b.workers[3].state==State::Done);
        assert_eq!(sessions.len(),4);
        for w in &b.workers {
            assert!(sessions.iter().any(|s|Some(&s.session_id)==w.session.as_ref() && s.project_id==w.project));
            assert_eq!(git(Path::new(&w.path),&["branch","--show-current"]).unwrap(),w.branch);
            assert_eq!(std::fs::read_to_string(Path::new(&w.path).join("file.txt")).unwrap(),"base");
        }
        assert_ne!(b.workers[0].session,b.workers[1].session);
        assert!(b.inbox.iter().any(|m|m["kind"]=="需要答复"));
        assert!(b.workers[2].start>=b.workers[0].end.max(b.workers[1].end));
        assert_eq!(std::fs::read_to_string(source.join("file.txt")).unwrap(),"private edit");
    });
}

#[test]
fn control_rejects_stale_attempts_and_unknown_targets() {
    let mut b = Batch::new(owner(), &plan());
    let args = json!({"id":b.id,"index":0,"attempt":1,"operation":"retry"});
    let mut injected = args.clone();
    injected["session"] = json!("foreign");
    assert!(Control::parse(injected).is_err());
    let retry = Control::parse(args).unwrap();
    b.workers[0].session = Some("owned".into());
    for state in [State::Running, State::Approval, State::Unknown, State::Done] {
        b.workers[0].state = state;
        assert!(retry.confirmation(&b).is_err());
    }
    b.workers[0].state = State::Failed;
    b.workers[1].state = State::Done;
    b.workers[2].state = State::Blocked;
    b.requeue(&retry).unwrap();
    assert!(retry.confirmation(&b).is_err());
    assert!(b.workers[2].state == State::Waiting && b.workers[1].state == State::Done);
}
#[test]
fn downstream_uses_delivery_after_repeated_peer_turns_and_recovery() {
    let mut b = Batch::new(owner(), &plan());
    b.workers[0].session = Some("local".into());
    b.finish(0, State::Done, "original delivery".into());
    b.finish(1, State::Done, "second delivery".into());
    for attempt in 1..=2 {
        let mut args =
            json!({"operation":"continue","id":b.id,"index":0,"attempt":attempt,"text":"question"});
        let mut req = Control::parse(args.clone()).unwrap();
        args["assisting"] = json!(true);
        assert!(Control::parse(args).is_err());
        req.assisting = true;
        b.requeue(&req).unwrap();
        assert_eq!(b.next().unwrap().0, 0);
        b.finish(0, State::Done, format!("peer answer {attempt}"));
        b = serde_json::from_value(json!(b)).unwrap();
        assert_eq!(b.workers[0].report(), "original delivery");
    }
    let (index, prompt) = b.next().unwrap();
    assert_eq!(index, 2);
    assert!(prompt.contains("original delivery") && !prompt.contains("peer answer"));
    let request = Control::parse(
        json!({"operation":"continue","id":b.id,"index":0,"attempt":3,"text":"new task"}),
    )
    .unwrap();
    b.requeue(&request).unwrap();
    b.finish(0, State::Done, "revised delivery".into());
    assert_eq!(b.workers[0].report(), "revised delivery");
}
#[test]
fn mailbox_is_bounded_and_attempts_do_not_leak_instructions() {
    let mut b = Batch::new(owner(), &plan());
    for _ in 0..50 {
        b.note(0, "事件", &"\"".repeat(500));
    }
    assert_eq!(b.inbox.len(), 40);
    assert_eq!(b.inbox[0]["seq"], 11);
    b.workers[0].resume = Some("unpublished".into());
    b.workers[0].path = "p".repeat(65536);
    let state = b.snapshot().to_string();
    assert!(state.len() < 65536);
    assert!(!state.contains("unpublished"));
}

#[test]
#[ignore = "run via tests/e2e/agent-flow.py with an isolated loopback provider"]
fn restart_worktree_sessions() {
    let exe = PathBuf::from(std::env::var_os("FLOW_FIXTURE_RPI").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let source = repository(&path);
    let runtime = Arc::new(Node::runtime().unwrap());
    let open = || {
        let local = work_client::LocalWorkspace::with_session_dir(
            exe.clone(),
            path.join("data"),
            Some(path.join("sessions")),
        )
        .unwrap();
        Node {
            runtime: runtime.clone(),
            client: WorkspaceClient::Local(Arc::new(local)),
            flows: Default::default(),
            certificate_pin: None,
            _connection: None,
        }
    };
    runtime.block_on(async {
        let mut spec = plan();
        spec.tasks[2].task = "uncertain-task".into();
        spec.tasks[2].deps = vec![2];
        let (id, sessions) = {
            let node = open();
            let shared = node.flows.insert(Batch::new(owner(), &spec)).unwrap();
            schedule(node.client.clone(), shared.clone(), source.clone()).await;
            node.client.shutdown().await;
            let mut b = shared.lock().unwrap();
            assert!(b.workers[0].state == State::Question && b.workers[1].state == State::Done);
            // Keep two confirmed results and simulate a lost receipt for the third worker.
            assert!(b.workers[2].state == State::Done);
            b.workers[2].state = State::Running;
            b.workers[2].text.clear();
            b.workers[2].end = None;
            b.inbox.pop_back();
            let next = Worker::new(
                &b.id,
                3,
                &Task {
                    model: None,
                    tools: Tools::Default,
                    role: "review".into(),
                    task: "resume-task".into(),
                    deps: vec![2],
                },
            );
            b.workers.push(next);
            let dependent = Worker::new(
                &b.id,
                4,
                &Task {
                    model: None,
                    tools: Tools::Default,
                    role: "gated".into(),
                    task: "never-dispatch".into(),
                    deps: vec![3],
                },
            );
            b.workers.push(dependent);
            b.checkpoint();
            assert_eq!(b.storage_error, None);
            (
                b.id.clone(),
                b.workers[..2]
                    .iter()
                    .map(|w| w.session.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let node = open();
        let history = node.flow_history(owner()).await.unwrap().unwrap();
        assert_eq!(history[0]["id"], id);
        assert_eq!(history[0]["waiting"], 2);
        assert!(
            Recovery::load(
                &Owner {
                    digest: "other".into(),
                    ..owner()
                },
                &id,
                &source
            )
            .is_err()
        );
        assert!(Recovery::load(&owner(), &id, &path).is_err());
        assert!(Recovery::load(&owner(), "../invalid", &source).is_err());
        let load = || Recovery::load(&owner(), &id, &source).unwrap();
        let stale = load();
        let checkpoint = history::file(&owner(), &id).unwrap();
        let original = std::fs::read(&checkpoint).unwrap();
        let mut changed = original.clone();
        changed.push(b' ');
        std::fs::write(&checkpoint, &changed).unwrap();
        assert!(node.restore_flow(stale).is_err());
        assert!(node.flows.find(&owner()).is_none());
        let mut corrupt: Value = serde_json::from_slice(&original).unwrap();
        corrupt["batch"]["workers"][3]["deps"] = json!([0]);
        std::fs::write(&checkpoint, corrupt.to_string()).unwrap();
        assert!(Recovery::load(&owner(), &id, &source).is_err());
        std::fs::write(&checkpoint, original).unwrap();
        let saved = load();
        assert!(saved.review().contains("resume-task"));
        node.restore_flow(saved).unwrap();
        let shared = node.flows.find(&owner()).unwrap();
        tokio::time::timeout(Duration::from_secs(12), async {
            while shared.lock().unwrap().scheduling {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(node.restore_flow(load()).is_err());
        let worktree = shared.lock().unwrap().workers[0].path.clone();
        git(Path::new(&worktree), &["switch", "-c", "other-branch"]).unwrap();
        let second = Node {
            runtime: runtime.clone(),
            client: node.client.clone(),
            flows: Default::default(),
            certificate_pin: None,
            _connection: None,
        };
        second.restore_flow(load()).unwrap();
        let rechecked = second.flows.find(&owner()).unwrap();
        while rechecked.lock().unwrap().scheduling {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(rechecked.lock().unwrap().workers[0].state == State::Unknown);
        let all = node.client.sessions().await.unwrap();
        node.client.shutdown().await;
        let b = shared.lock().unwrap();
        eprintln!("Restart {}", b.snapshot());
        assert!(b.workers[0].state == State::Question && b.workers[0].text.contains("Clarify"));
        assert!(b.workers[1].state == State::Done && b.workers[3].state == State::Done);
        assert!(b.workers[2].state == State::Unknown && b.workers[4].state == State::Blocked);
        assert!(b.inbox.iter().any(|m| m["kind"] == "需要答复"));
        assert_eq!(all.len(), 4);
        assert_eq!(
            b.workers[..2]
                .iter()
                .map(|w| w.session.clone())
                .collect::<Vec<_>>(),
            sessions
        );
        assert!(b.workers.iter().all(|w| w.attempt == 1));
    });
}

#[test]
#[ignore = "run via tests/e2e/agent-flow.py with a loopback provider"]
fn coordinator_rounds() {
    let exe = PathBuf::from(std::env::var_os("FLOW_FIXTURE_RPI").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let source = repository(&path);
    let runtime = Arc::new(Node::runtime().unwrap());
    let test = async {
        let local = work_client::LocalWorkspace::with_session_dir(
            exe,
            path.join("data"),
            Some(path.join("sessions")),
        )
        .unwrap();
        let client = WorkspaceClient::Local(Arc::new(local));
        let project = client
            .create_project("source", source.to_str(), false)
            .await
            .unwrap();
        let owner = Owner {
            project: project.id,
            ..owner()
        };
        let node = Node {
            runtime: runtime.clone(),
            client: client.clone(),
            flows: Default::default(),
            certificate_pin: None,
            _connection: None,
        };
        let shared = node
            .flows
            .insert(Batch::new(owner.clone(), &plan()))
            .unwrap();
        schedule(client.clone(), shared.clone(), source).await;
        let id = shared.lock().unwrap().id.clone();
        let coordinate = || {
            Control::parse(json!({"id":id,"index":8,"operation":"coordinate","attempt":0})).unwrap()
        };
        assert!(
            node.flow_control_review(&owner, &coordinate())
                .unwrap()
                .contains("3 轮")
        );
        node.control_flow(&owner, coordinate()).unwrap();
        assert!(node.control_flow(&owner, coordinate()).is_err());
        async fn idle(shared: &Shared) -> Value {
            for _ in 0..750 {
                {
                    let b = shared.lock().unwrap();
                    if !b.active() {
                        let state = b.snapshot();
                        assert!(
                            state["coordinator"]["error"].is_null(),
                            "{}",
                            state["coordinator"]
                        );
                        return state["coordinator"].clone();
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("Coordinator timeout");
        }
        let first = idle(&shared).await;
        eprintln!("Coordinator {}", shared.lock().unwrap().snapshot());
        assert_eq!(first["remaining"], 2);
        assert_eq!(first["advice"]["replies"][0]["text"], "answer-fixture");
        let session = first["session"].as_str().unwrap();
        assert!(client.active_tools_state(session).await.unwrap().is_empty());
        assert_eq!(node.agent_flow_worker(&owner, &id, 8).unwrap().1, session);
        assert_eq!(client.sessions().await.unwrap().len(), 3);
        let reply=Control::parse(json!({"id":id,"index":0,"operation":"continue","attempt":1,"text":first["advice"]["replies"][0]["text"]})).unwrap();
        node.control_flow(&owner, reply).unwrap();
        let second = idle(&shared).await;
        assert_eq!(second["session"], session);
        assert_eq!(second["remaining"], 1);
        assert_eq!(second["advice"]["next"]["role"], "followup");
        let add=Control::parse(json!({"id":id,"index":3,"operation":"add","attempt":0,"task":second["advice"]["next"]})).unwrap();
        node.control_flow(&owner, add).unwrap();
        let third = idle(&shared).await;
        assert_eq!(third["session"], session);
        assert_eq!(third["remaining"], 0);
        assert_eq!(third["advice"]["summary"], "all clear");
        let reply = Control::parse(
            json!({"id":id,"index":0,"operation":"continue","attempt":2,"text":"answer-fixture"}),
        )
        .unwrap();
        node.control_flow(&owner, reply).unwrap();
        let end = idle(&shared).await;
        assert_eq!(end["round"], 3);
        assert!(end["advice"].is_null());
        assert_eq!(client.sessions().await.unwrap().len(), 5);
        client.shutdown().await;
    };
    runtime.block_on(test);
}

#[test]
fn delivery_rejects_untrusted_inputs() {
    for args in [
        json!({"operation":"inspect","id":"x","path":"/elsewhere"}),
        json!({"operation":"integrate","id":"x","selection":[]}),
        json!({"operation":"integrate","id":"x","selection":[{"index":8,"attempt":1,"digest":"a".repeat(64)}]}),
        json!({"operation":"integrate","id":"x","selection":[{"index":0,"attempt":1,"digest":"abc"}]}),
    ] {
        assert!(Delivery::parse(args).is_err());
    }
}

#[test]
#[ignore = "run via tests/e2e/agent-flow.py in a disposable native workspace"]
fn delivery_worktrees() {
    let exe = PathBuf::from(std::env::var_os("FLOW_FIXTURE_RPI").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let root = repository(&path);
    let project = root.to_str().unwrap();
    let runtime = Arc::new(Node::runtime().unwrap());
    let test = async {
        let local = work_client::LocalWorkspace::with_session_dir(
            exe,
            path.join("data"),
            Some(path.join("sessions")),
        )
        .unwrap();
        let client = WorkspaceClient::Local(Arc::new(local));
        let project_id = client
            .create_project("source", Some(project), false)
            .await
            .unwrap()
            .id;
        let source_owner = Owner {
            project: project_id,
            ..owner()
        };
        let owner = || source_owner.clone();
        let node = Node {
            runtime: runtime.clone(),
            client: client.clone(),
            flows: Default::default(),
            certificate_pin: None,
            _connection: None,
        };
        let mut spec = plan();
        spec.tasks.truncate(2);
        let shared = node.flows.insert(Batch::new(owner(), &spec)).unwrap();
        schedule(client.clone(), shared.clone(), root.clone()).await;
        let (id, a, b) = {
            let mut batch = shared.lock().unwrap();
            batch.finish(0, State::Done, "ready".into());
            (
                batch.id.clone(),
                PathBuf::from(&batch.workers[0].path),
                PathBuf::from(&batch.workers[1].path),
            )
        };
        let execute = |value| {
            let mut req = Delivery::parse(value).unwrap();
            node.delivery_review(&owner(), &mut req, project).unwrap();
            node.deliver(&owner(), req, project).unwrap()
        };
        let inspect = || execute(json!({"operation":"inspect","id":id}));
        let request = |view: &Value| {
            let selection:Vec<_>=view["items"].as_array().unwrap().iter().map(|row|json!({"index":row["index"],"attempt":row["attempt"],"digest":row["digest"]})).collect();
            json!({"operation":"integrate","id":id,"selection":selection})
        };
        use std::fs::{read_to_string, write};
        write(a.join("file.txt"), "committed\n").unwrap();
        git(&a, &["add", "file.txt"]).unwrap();
        git(
            &a,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "change",
            ],
        )
        .unwrap();
        write(a.join("staged.txt"), "staged\n").unwrap();
        git(&a, &["add", "staged.txt"]).unwrap();
        write(a.join("file.txt"), "working\n").unwrap();
        write(b.join("new file.txt"), "untracked\n").unwrap();
        write(b.join("test_flow.py"),"import unittest\nclass Flow(unittest.TestCase):\n def test_result(self):\n  self.fail('local-only-output')\n").unwrap();
        let status = git(&a, &["status", "--porcelain"]).unwrap();
        let view = inspect().await.unwrap().unwrap();
        eprintln!("Delivery {view}");
        assert!(
            view["items"][0]["patch"]
                .as_str()
                .unwrap()
                .contains("+working")
        );
        assert!(
            view["items"][1]["patch"]
                .as_str()
                .unwrap()
                .contains("+untracked")
        );
        assert_eq!(view["items"][1]["check"], "");
        let integrate = request(&view);
        write(b.join("new file.txt"), "stale\n").unwrap();
        assert!(execute(integrate.clone()).await.unwrap().is_err());
        assert_eq!(
            git(&root, &["worktree", "list", "--porcelain"])
                .unwrap()
                .matches("worktree ")
                .count(),
            3
        );
        write(b.join("new file.txt"), "untracked\n").unwrap();
        let result = execute(integrate.clone()).await.unwrap().unwrap();
        eprintln!("Integration {result}");
        assert!(result["error"].is_null());
        assert_eq!(result["applied"], json!([1, 2]));
        assert!(Recovery::load(&owner(), &id, &root).is_ok());
        let merged = Path::new(result["path"].as_str().unwrap());
        assert_eq!(
            read_to_string(merged.join("file.txt")).unwrap(),
            "working\n"
        );
        assert_eq!(
            read_to_string(merged.join("staged.txt")).unwrap(),
            "staged\n"
        );
        assert_eq!(
            read_to_string(merged.join("new file.txt")).unwrap(),
            "untracked\n"
        );
        assert_eq!(
            git(merged, &["diff", "--cached", "--name-only"])
                .unwrap()
                .lines()
                .count(),
            4
        );
        assert_eq!(git(&a, &["status", "--porcelain"]).unwrap(), status);
        assert_eq!(
            read_to_string(root.join("file.txt")).unwrap(),
            "private edit"
        );
        assert!(
            node.delivery_review(&owner(), &mut Delivery::parse(integrate).unwrap(), project)
                .is_err()
        );
        assert!(
            !shared
                .lock()
                .unwrap()
                .snapshot()
                .to_string()
                .contains("+working")
        );
        async fn settle(shared: &Shared) -> Value {
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    {
                        let b = shared.lock().unwrap();
                        if !b.active() {
                            return b.snapshot();
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap()
        }
        let verify = |token: &Value, suite: &str| {
            Verification::parse(json!({"operation":"verify","id":id,"token":token,"suite":suite}))
                .unwrap()
        };
        let run = |token: &Value, suite: &str| {
            let req = verify(token, suite);
            node.verification_review(&owner(), &req, project).unwrap();
            node.verify_flow(&owner(), req, project).unwrap()
        };
        run(&result["token"], "git");
        assert!(
            node.verify_flow(&owner(), verify(&result["token"], "git"), project)
                .is_err()
        );
        let passed = settle(&shared).await;
        assert_eq!(
            passed["integration"]["verification"]["status"], "passed",
            "{passed}"
        );
        run(&passed["integration"]["token"], "python");
        let failed = settle(&shared).await;
        eprintln!("Verification {failed}");
        assert_eq!(failed["integration"]["verification"]["status"], "failed");
        assert!(
            failed["testLog"]
                .as_str()
                .unwrap()
                .contains("local-only-output")
        );
        let file = history::file(&owner(), &id).unwrap();
        assert!(!read_to_string(file).unwrap().contains("local-only-output"));
        assert!(Recovery::load(&owner(), &id, &root).is_ok());
        let diagnosis = || {
            Verification::parse(json!({"operation":"diagnose","id":id,"token":failed["integration"]["token"],"text":"edited-failure-fixture"})).unwrap()
        };
        let review = node
            .verification_review(&owner(), &diagnosis(), project)
            .unwrap();
        assert!(
            review.1.contains("edited-failure-fixture") && !review.1.contains("local-only-output")
        );
        node.verify_flow(&owner(), diagnosis(), project).unwrap();
        let advised = settle(&shared).await;
        assert_eq!(
            advised["coordinator"]["advice"]["replies"][0]["worker"], 2,
            "{}",
            advised["coordinator"]
        );
        assert_eq!(advised["coordinator"]["remaining"], 0);
        assert!(node.verify_flow(&owner(), diagnosis(), project).is_err());
        write(merged.join("file.txt"), "changed after review").unwrap();
        run(&advised["integration"]["token"], "python");
        let rejected = settle(&shared).await;
        assert_eq!(rejected["integration"]["verification"]["status"], "error");
        assert!(
            !rejected["testLog"]
                .as_str()
                .unwrap()
                .contains("local-only-output")
        );
        let draft = &advised["coordinator"]["advice"]["replies"][0];
        let fix = Control::parse(
            json!({"id":id,"index":1,"attempt":1,"operation":"continue","text":draft["text"]}),
        )
        .unwrap();
        node.control_flow(&owner(), fix).unwrap();
        let continued = settle(&shared).await;
        assert_eq!(continued["workers"][1]["attempt"], 2);
        assert_eq!(
            continued["workers"][1]["session"],
            advised["workers"][1]["session"]
        );
        assert_eq!(continued["integration"]["stale"], true);
        assert!(
            node.verification_review(
                &owner(),
                &verify(&continued["integration"]["token"], "git"),
                project
            )
            .is_err()
        );
        // The fake model has no tool calls. Apply the fixture correction in the worker checkout.
        write(b.join("test_flow.py"),"import unittest\nclass Flow(unittest.TestCase):\n def test_result(self):\n  self.assertEqual(2 + 2, 4)\n").unwrap();
        let corrected = inspect().await.unwrap().unwrap();
        let retry = execute(request(&corrected)).await.unwrap().unwrap();
        run(&retry["token"], "python");
        let rechecked = settle(&shared).await;
        assert_eq!(
            rechecked["integration"]["verification"]["status"], "passed",
            "{rechecked}"
        );
        assert_ne!(retry["path"], result["path"]);
        assert_eq!(
            read_to_string(merged.join("file.txt")).unwrap(),
            "changed after review"
        );
        write(b.join("new file.txt"), "trailing space \n").unwrap();
        let warning = inspect().await.unwrap().unwrap();
        assert!(
            warning["items"][1]["check"]
                .as_str()
                .unwrap()
                .contains("空白")
        );
        write(b.join("file.txt"), "conflicting\n").unwrap();
        let view = inspect().await.unwrap().unwrap();
        let conflict = execute(request(&view)).await.unwrap().unwrap();
        assert_eq!(conflict["applied"], json!([1]));
        assert!(conflict["error"].is_string());
        assert!(
            node.verification_review(&owner(), &verify(&conflict["token"], "python"), project)
                .is_err()
        );
        let req = Verification::parse(
            json!({"operation":"diagnose","id":id,"token":conflict["token"],"text":"核对冲突"}),
        )
        .unwrap();
        assert!(node.verification_review(&owner(), &req, project).is_ok());
        write(b.join(".env.local"), "test-only-value").unwrap();
        let blocked = inspect().await.unwrap().unwrap();
        assert!(blocked["items"][1]["error"].is_string());
        assert!(!blocked.to_string().contains("test-only-value"));
        write(a.join("large.txt"), "x".repeat(65536)).unwrap();
        let large = inspect().await.unwrap().unwrap();
        assert_eq!(large["items"][0]["truncated"], true);
        assert!(large["items"][0]["digest"].is_null());
        assert!(large.to_string().len() < 60000);
        client.shutdown().await;
    };
    runtime.block_on(test);
}

#[test]
fn verification_rejects_paths_scripts_and_oversize_excerpts() {
    for req in [
        json!({"operation":"verify","id":"batch","token":"t","suite":"shell"}),
        json!({"operation":"verify","id":"batch","token":"t","suite":"git","path":"outside"}),
        json!({"operation":"verify","id":"batch","token":"t","suite":"npm","args":["test"]}),
        json!({"operation":"diagnose","id":"batch","token":"t","text":"x".repeat(2401)}),
    ] {
        assert!(Verification::parse(req).is_err());
    }
}

#[test]
fn team_options_reject_freeform_tools_and_unqualified_models() {
    let mut p = json!(plan());
    for tools in [json!("bash"), json!(["read"]), json!({"mode":"all"})] {
        p["tasks"][0]["tools"] = tools;
        assert!(Plan::parse(p.clone()).is_err());
    }
    p["tasks"][0]["tools"] = json!("read");
    for m in [
        json!({"id":"x"}),
        json!({"id":"x","provider":""}),
        json!({"id":"a\nb","provider":"p"}),
        json!({"id":"x","provider":"p","url":"other"}),
    ] {
        p["tasks"][0]["model"] = m;
        assert!(Plan::parse(p.clone()).is_err());
    }
    p["tasks"][0]["model"] = json!({"id":"x","provider":"p"});
    p["coordinatorModel"] = json!({"id":"y","provider":"p"});
    let spec = Plan::parse(p).unwrap();
    let detail = spec.confirmation("test");
    assert!(detail.contains("p / x · read") && detail.contains("p / y"));
    let batch = Batch::new(owner(), &spec);
    assert!(batch.validate_plan(None).is_ok());
    let extra=Control::parse(json!({"id":batch.id,"index":3,"attempt":0,"operation":"add","task":{"role":"qa","task":"qa","deps":[],"tools":"develop","model":{"id":"z","provider":"p"}}})).unwrap();
    let mut batch = batch;
    batch.base = "a".repeat(40);
    assert!(
        extra
            .confirmation(&batch)
            .unwrap()
            .contains("p / z · read, edit, write, bash")
    );
}

#[test]
#[ignore = "run via tests/e2e/agent-flow.py with a loopback provider"]
fn team_sessions() {
    let exe = PathBuf::from(std::env::var_os("FLOW_FIXTURE_RPI").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let root = repository(&path);
    let runtime = Arc::new(Node::runtime().unwrap());
    let test = async {
        let local = work_client::LocalWorkspace::with_session_dir(
            exe,
            path.join("data"),
            Some(path.join("sessions")),
        )
        .unwrap();
        let client = WorkspaceClient::Local(Arc::new(local));
        let project = client
            .create_project("source", root.to_str(), false)
            .await
            .unwrap();
        let session = client
            .create_session_with_backend(Some(&project.id), "rpi")
            .await
            .unwrap();
        let owner = Owner {
            session,
            project: project.id,
            ..owner()
        };
        let node = Node {
            runtime: runtime.clone(),
            client: client.clone(),
            flows: Default::default(),
            certificate_pin: None,
            _connection: None,
        };
        let catalog = node.flow_models(owner.clone()).await.unwrap().unwrap();
        let model = |id: &str| json!({"provider":"fixture","id":id});
        assert!(
            catalog["models"]
                .as_array()
                .unwrap()
                .contains(&model("analyst")),
            "{}",
            catalog["models"].as_array().unwrap().len()
        );
        assert!(
            node.flow_models(Owner {
                project: "foreign".into(),
                ..owner.clone()
            })
            .await
            .unwrap()
            .is_err()
        );
        let plan=Plan::parse(json!({"goal":"team-fixture","parallel":2,"coordinatorModel":model("lead"),"tasks":[
            {"role":"developer","task":"dev-fixture","deps":[],"model":model("coder"),"tools":"edit"},
            {"role":"reviewer","task":"read-fixture","deps":[],"model":model("analyst"),"tools":"read"},
            {"role":"qa","task":"qa-fixture","deps":[1,2],"model":model("coder"),"tools":"develop"},
            {"role":"summary","task":"summary-fixture","deps":[3],"model":model("analyst"),"tools":"none"},
            {"role":"missing","task":"never-send","deps":[],"model":model("absent"),"tools":"none"}
        ]})).unwrap();
        let shared = node.flows.insert(Batch::new(owner.clone(), &plan)).unwrap();
        schedule(client.clone(), shared.clone(), root.clone()).await;
        let first = node.agent_flow_state(&owner);
        eprintln!("Team {first}");
        for w in &first["workers"].as_array().unwrap()[..4] {
            assert_eq!(w["state"], "done", "{w}");
        }
        assert_eq!(first["workers"][4]["state"], "failed");
        assert!(
            first["workers"][4]["text"]
                .as_str()
                .unwrap()
                .contains("absent")
        );
        let id = first["id"].as_str().unwrap();
        assert!(
            Recovery::load(&owner, id, &root)
                .unwrap()
                .review()
                .contains("fixture / coder")
        );
        let action = |args| {
            node.control_flow(&owner, Control::parse(args).unwrap())
                .unwrap()
        };
        async fn wait(shared: &Shared) {
            tokio::time::timeout(Duration::from_secs(25), async {
                while shared.lock().unwrap().active() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
        }
        action(
            json!({"id":id,"index":1,"operation":"continue","attempt":1,"text":"again-fixture"}),
        );
        wait(&shared).await;
        action(
            json!({"id":id,"operation":"add","index":5,"attempt":0,"task":{"role":"extra","task":"extra-fixture","deps":[4],"model":model("analyst"),"tools":"none"}}),
        );
        wait(&shared).await;
        action(json!({"id":id,"operation":"coordinate","index":8,"attempt":0}));
        wait(&shared).await;
        let end = node.agent_flow_state(&owner);
        assert_eq!(
            end["coordinator"]["advice"]["summary"], "team complete",
            "{end}"
        );
        assert_eq!(end["workers"][1]["attempt"], 2);
        assert_eq!(end["workers"][1]["session"], first["workers"][1]["session"]);
        assert_eq!(end["workers"][5]["state"], "done");
        assert_eq!(
            client
                .runtime_state(&owner.session)
                .await
                .unwrap()
                .model_id
                .as_deref(),
            Some("fixture")
        );
        client.shutdown().await;
    };
    runtime.block_on(test);
}

#[test]
fn room_operations_reject_implicit_recipients_and_unbound_actions() {
    let mut b = Batch::new(owner(), &plan());
    let key = uuid::Uuid::new_v4();
    assert!(RoomRequest::parse(json!({"id":b.id,"operation":"roomPost","key":key,"text":"x","messageId":key,"origin":"outside"})).is_err());
    assert!(RoomRequest::parse(json!({"id":b.id,"operation":"roomFinish","key":key,"seq":1,"text":"x","failed":false,"attemptId":key})).is_err());
    for field in ["session", "origin", "member", "replyTo", "tools", "path"] {
        let mut op = json!({"id":b.id,"operation":"roomAnswer","key":key,"from":1,"attempt":2,"to":0,"peerAttempt":3,"text":"ok"});
        op[field] = json!("untrusted");
        assert!(RoomRequest::parse(op).is_err());
    }
    b.scheduling = false;
    assert!(b.snapshot()["room"].is_null());
}

#[test]
#[ignore = "run via tests/e2e/agent-flow-mess.py with temporary memberships"]
fn mess_a2a_room() {
    let room = std::env::var("FLOW_ROOM").unwrap();
    let agent = std::env::var("FLOW_AGENT").unwrap();
    let exe = PathBuf::from(std::env::var_os("FLOW_FIXTURE_RPI").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let runtime = Arc::new(Node::runtime().unwrap());
    let test = async {
        let local = work_client::LocalWorkspace::with_session_dir(
            exe,
            path.join("data"),
            Some(path.join("sessions")),
        )
        .unwrap();
        let client = WorkspaceClient::Local(Arc::new(local));
        let node = Node {
            runtime: runtime.clone(),
            client: client.clone(),
            flows: Default::default(),
            certificate_pin: None,
            _connection: None,
        };
        let source = repository(&path);
        let spec=Plan::parse(json!({"goal":"mess fixture","parallel":1,"tasks":[{"role":"reviewer","task":"room-ready-fixture","deps":[],"tools":"none"},{"role":"author","task":"peer-question-fixture","deps":[],"tools":"none"}]})).unwrap();
        let shared = node.flows.insert(Batch::new(owner(), &spec)).unwrap();
        schedule(client.clone(), shared.clone(), source).await;
        let initial = node.agent_flow_state(&owner());
        assert_eq!(initial["workers"][0]["state"], "done", "{initial}");
        let id = shared.lock().unwrap().id.clone();
        let submit = |args| {
            let req = RoomRequest::parse(args).unwrap();
            node.room_review(&owner(), &req).unwrap();
            node.room_action(&owner(), req).unwrap()
        };
        let bind =
            |kind: &str| submit(json!({"id":id,"operation":"roomBind","room":room,"kind":kind}));
        let first = bind("human").await.unwrap().unwrap();
        assert!(
            first["receipt"]["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["id"] == agent)
        );
        assert_eq!(initial["workers"][1]["state"], "question");
        assert_eq!(
            first["binding"]["peers"].as_array().unwrap().len(),
            2,
            "{first}"
        );
        assert_eq!(
            first["receipt"]["messages"][0]["text"],
            "Review the public fixture"
        );
        let key = &first["binding"]["key"];
        let message_id = uuid::Uuid::new_v4();
        let post = json!({"id":id,"operation":"roomPost","key":key,"mention":agent,"task":true,"text":"Local assignment","messageId":message_id});
        let sent = submit(post.clone()).await.unwrap().unwrap();
        assert_eq!(sent, submit(post).await.unwrap().unwrap());
        let q = json!({"id":id,"roomPage":key,"after":1,"anchor":first["receipt"]["messages"][0]["messageId"]});
        shared.lock().unwrap().room_busy = true;
        let busy = node
            .room_page(owner(), q.clone())
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(busy, json!({"busy":true}));
        assert!(
            node.room_page(owner(), json!({"id":id,"roomPage":uuid::Uuid::new_v4()}))
                .is_err()
        );
        shared.lock().unwrap().room_busy = false;
        let page = node
            .room_page(owner(), q.clone())
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page["messages"][0]["text"], "Local assignment");
        assert!(
            node.room_page(
                Owner {
                    digest: "foreign".into(),
                    ..owner()
                },
                q.clone()
            )
            .is_err()
        );
        let mut diverged = q.clone();
        diverged["anchor"] = json!(uuid::Uuid::new_v4());
        assert!(
            node.room_page(owner(), diverged)
                .unwrap()
                .await
                .unwrap()
                .is_err()
        );
        let claim = |key: &Value| json!({"id":id,"operation":"roomClaim","key":key});
        assert!(
            node.room_review(&owner(), &RoomRequest::parse(claim(key)).unwrap())
                .is_err()
        );
        submit(json!({"id":id,"operation":"roomLeave","key":key}))
            .await
            .unwrap()
            .unwrap();
        let bound = bind("agent").await.unwrap().unwrap();
        assert!(node.room_page(owner(), q).is_err());
        let claimed = submit(claim(&bound["binding"]["key"]))
            .await
            .unwrap()
            .unwrap();
        let binding = &claimed["binding"];
        assert_eq!(binding["claim"]["text"], "Review the public fixture");
        assert!(
            node.room_review(
                &owner(),
                &RoomRequest::parse(claim(&binding["key"])).unwrap()
            )
            .is_err()
        );
        assert!(node.flows.insert(Batch::new(owner(), &plan())).is_err());
        let upgraded = Owner {
            digest: "updated".into(),
            ..owner()
        };
        let check_upgrade = || {
            let error = node
                .flows
                .insert(Batch::new(upgraded.clone(), &plan()))
                .err()
                .unwrap();
            assert!(error.contains("原插件包") && error.contains("重启"));
            assert!(node.flows.find(&upgraded).is_none());
            assert!(Arc::ptr_eq(&node.flows.find(&owner()).unwrap(), &shared));
        };
        check_upgrade();
        let stored = json!(&*shared.lock().unwrap()).to_string();
        assert!(!stored.contains(&room) && !stored.contains("public fixture"));
        // Simulate explicit approval of the edited transfer, through the existing control path.
        let msg = binding["claim"]["text"].as_str().unwrap();
        let relay=Control::parse(json!({"operation":"continue","id":id,"index":0,"attempt":1,"text":format!("Incoming room task: {msg}")})).unwrap();
        assert!(
            node.flow_control_review(&owner(), &relay)
                .unwrap()
                .contains(msg)
        );
        node.control_flow(&owner(), relay).unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while shared.lock().unwrap().scheduling {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let state = node.agent_flow_state(&owner());
        let worker = &state["workers"][0];
        assert_eq!(worker["session"], initial["workers"][0]["session"]);
        assert_eq!(worker["path"], initial["workers"][0]["path"]);
        assert_eq!(worker["attempt"], 2);
        assert_eq!(worker["text"], "Reviewed fixture");
        let finish = json!({"id":id,"operation":"roomFinish","key":binding["key"],"seq":binding["claim"]["seq"],"text":worker["text"],"failed":false});
        let done = submit(finish.clone()).await.unwrap().unwrap();
        assert!(
            node.room_review(&owner(), &RoomRequest::parse(finish).unwrap())
                .is_err()
        );
        let other = submit(claim(&done["binding"]["key"]))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other["binding"]["claim"]["text"], "Local assignment");
        let failed=submit(json!({"id":id,"operation":"roomFinish","key":other["binding"]["key"],"seq":other["binding"]["claim"]["seq"],"text":"","failed":true})).await.unwrap().unwrap();
        submit(json!({"id":id,"operation":"roomLeave","key":failed["binding"]["key"]}))
            .await
            .unwrap()
            .unwrap();
        let human = bind("human").await.unwrap().unwrap();
        let peers = &human["binding"]["peers"];
        let ask = json!({"id":id,"operation":"roomAsk","key":human["binding"]["key"],"from":1,"attempt":1,"to":0,"peerAttempt":2,"text":"Which format?"});
        let rejected = |v: Value| {
            node.room_review(&owner(), &RoomRequest::parse(v).unwrap())
                .is_err()
        };
        for (field, value) in [
            ("attempt", json!(2)),
            ("peerAttempt", json!(1)),
            ("to", json!(1)),
            ("text", json!("问".repeat(801))),
        ] {
            let mut invalid = ask.clone();
            invalid[field] = value;
            assert!(rejected(invalid));
        }
        let dir = rpi_mess::client::state_dir().unwrap().join("agent-flow");
        std::fs::rename(dir.join("worker-1"), dir.join("saved")).unwrap();
        std::fs::rename(dir.join("worker-2"), dir.join("worker-1")).unwrap();
        assert!(submit(ask.clone()).await.unwrap().is_err());
        std::fs::rename(dir.join("worker-1"), dir.join("worker-2")).unwrap();
        std::fs::rename(dir.join("saved"), dir.join("worker-1")).unwrap();
        let question = submit(ask.clone()).await.unwrap().unwrap();
        assert!(rejected(ask));
        let wait = || async {
            tokio::time::timeout(Duration::from_secs(20), async {
                while shared.lock().unwrap().scheduling {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            node.agent_flow_state(&owner())
        };
        let pending = wait().await;
        assert_eq!(pending["workers"][0]["text"], "Use JSON");
        assert_eq!(pending["workers"][0]["deliveryReport"], "Reviewed fixture");
        assert_eq!(pending["workers"][1]["state"], "question");
        assert!(shared.lock().unwrap().retained());
        check_upgrade();
        assert!(
            !json!(&*shared.lock().unwrap())
                .to_string()
                .contains(peers[0]["member"].as_str().unwrap())
        );
        let answer = json!({"id":id,"operation":"roomAnswer","key":question["binding"]["key"],"from":1,"attempt":1,"to":0,"peerAttempt":3,"text":"Use JSON"});
        let sent = submit(answer.clone()).await.unwrap().unwrap();
        assert!(rejected(answer));
        assert_eq!(sent["receipt"]["replyTo"], question["receipt"]["seq"]);
        let end = wait().await;
        assert_eq!(end["workers"][1]["text"], "Implemented JSON");
        for i in 0..2 {
            for field in ["session", "path", "branch", "tools"] {
                assert_eq!(initial["workers"][i][field], end["workers"][i][field]);
            }
        }
        assert!(end["room"]["thread"].is_null());
        let page = node
            .room_page(owner(), json!({"id":id,"roomPage":sent["binding"]["key"]}))
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        let mut latest = page["messages"].as_array().unwrap().iter().rev();
        let reply = latest.next().unwrap();
        let original = latest.next().unwrap();
        assert_eq!(original["sender"]["id"], human["binding"]["member"]);
        assert_eq!(original["mention"], peers[0]["member"]);
        assert_eq!(reply["sender"]["id"], peers[0]["member"]);
        assert_eq!(reply["replyTo"], original["seq"]);
        assert!(end["automation"].is_null());
        let initiate = |attempt: u32, text: &str| {
            let r = Control::parse(
                json!({"operation":"continue","id":id,"index":1,"attempt":attempt,"text":text}),
            )
            .unwrap();
            node.control_flow(&owner(), r).unwrap();
        };
        let grant = |v: &Value, rounds: u8| json!({"id":id,"operation":"roomAutomate","key":v["room"]["key"],"from":1,"to":0,"attempt":v["workers"][1]["attempt"],"peerAttempt":v["workers"][0]["attempt"],"rounds":rounds});
        let settled = || async {
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if !shared.lock().unwrap().active() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            node.agent_flow_state(&owner())
        };
        assert!(rejected(grant(&end, 1)));
        initiate(2, "auto-start");
        let ready = wait().await;
        assert_eq!(ready["workers"][1]["text"], "#1\nround-one");
        assert!(rejected(grant(&ready, 0)) && rejected(grant(&ready, 4)));
        let enable = grant(&ready, 2);
        let mut stale = enable.clone();
        stale["peerAttempt"] = json!(1);
        assert!(rejected(stale));
        let mut forged = enable.clone();
        forged["text"] = json!("external-trigger");
        assert!(RoomRequest::parse(forged).is_err());
        shared.lock().unwrap().workers[0].tools = Tools::Read;
        assert!(rejected(enable.clone()));
        shared.lock().unwrap().workers[0].tools = Tools::None;
        let review = node
            .room_review(&owner(), &RoomRequest::parse(enable.clone()).unwrap())
            .unwrap()
            .1;
        assert!(
            review.contains("4 次") && review.contains("round-one") && review.contains("Peer 1")
        );
        submit(json!({"id":id,"operation":"roomPost","key":ready["room"]["key"],"text":"QUESTION: #1 external-trigger","messageId":uuid::Uuid::new_v4()})).await.unwrap().unwrap();
        // A vanished profile must stop before either automatic model prompt.
        std::fs::rename(dir.join("worker-1"), dir.join("saved")).unwrap();
        submit(enable.clone()).await.unwrap().unwrap();
        let lost = settled().await;
        assert_eq!(lost["automation"]["calls"], 0);
        assert_eq!(lost["automation"]["active"], false);
        assert!(lost["room"]["thread"].is_null());
        std::fs::rename(dir.join("saved"), dir.join("worker-1")).unwrap();
        assert!(rejected(enable));
        // Start a fresh batch-local room without an existing profile or invitation.
        let create = json!({"operation":"roomCreate","id":id,"count":2});
        assert!(rejected(create.clone()));
        submit(json!({"id":id,"operation":"roomLeave","key":lost["room"]["key"]}))
            .await
            .unwrap()
            .unwrap();
        assert!(rejected(
            json!({"operation":"roomCreate","id":id,"count":1})
        ));
        for key in ["path", "origin", "bin", "room", "invite", "token"] {
            let mut forged = create.clone();
            forged[key] = json!("untrusted");
            assert!(RoomRequest::parse(forged).is_err());
        }
        let creating = submit(create.clone());
        assert!(rejected(create.clone()));
        let local = creating.await.unwrap().unwrap();
        let peers = &local["binding"]["peers"];
        assert_eq!(local["binding"]["local"], true);
        assert_ne!(local["binding"]["room"], room);
        assert_eq!(peers.as_array().unwrap().len(), 2);
        assert_ne!(peers[0]["member"], peers[1]["member"]);
        assert_eq!(local["receipt"]["messages"], json!([]));
        assert!(!local.to_string().contains("token") && !local.to_string().contains("invite"));
        assert!(rejected(create.clone()));
        assert!(rejected(
            json!({"operation":"roomPost","id":id,"key":local["binding"]["key"],"messageId":uuid::Uuid::new_v4(),"mention":peers[0]["member"],"text":"task","task":true})
        ));
        let enable = grant(&node.agent_flow_state(&owner()), 2);
        let authorized = submit(enable.clone()).await.unwrap().unwrap();
        assert!(authorized["automation"]["active"] == true && rejected(enable.clone()));
        let limited = settled().await;
        assert_eq!(limited["automation"]["calls"], 4, "{limited}");
        assert_eq!(limited["workers"][1]["text"], "#1 round-three");
        assert!(
            limited["automation"]["status"]
                .as_str()
                .unwrap()
                .contains("用完")
        );
        assert!(rejected(enable));
        let history = node
            .room_page(owner(), json!({"id":id,"roomPage":limited["room"]["key"]}))
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        let messages = history["messages"].as_array().unwrap();
        for pair in messages[messages.len() - 4..].as_chunks::<2>().0 {
            assert_eq!(pair[0]["mention"], peers[0]["member"]);
            assert_eq!(pair[1]["replyTo"], pair[0]["seq"]);
            assert_eq!(pair[1]["sender"]["id"], peers[0]["member"]);
        }
        submit(grant(&limited, 3)).await.unwrap().unwrap();
        let repeat = settled().await;
        assert_eq!(repeat["automation"]["calls"], 2);
        assert!(
            repeat["automation"]["status"]
                .as_str()
                .unwrap()
                .contains("重复")
        );
        initiate(6, "pause-start");
        let pausing = wait().await;
        let permit = submit(grant(&pausing, 1)).await.unwrap().unwrap();
        let revoke = |token: &Value| json!({"id":id,"operation":"roomRevoke","token":token});
        assert!(rejected(revoke(&authorized["automation"]["token"])));
        tokio::time::timeout(Duration::from_secs(8), async {
            while shared.lock().unwrap().workers[0].state != State::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let saved = json!(&*shared.lock().unwrap());
        assert!(saved.get("automation").is_none() && saved.get("room").is_none());
        let cancel = revoke(&permit["automation"]["token"]);
        submit(cancel.clone()).await.unwrap().unwrap();
        assert!(rejected(cancel));
        let stopped = settled().await;
        assert_eq!(stopped["automation"]["active"], false);
        assert_eq!(stopped["automation"]["calls"], 1);
        assert_eq!(stopped["workers"][1]["state"], "question");
        assert_eq!(stopped["workers"][0]["text"], "ANSWER: paused-reply");
        assert_eq!(stopped["workers"][0]["deliveryReport"], "Reviewed fixture");
        assert_eq!(saved["workers"][0]["deliveryReport"], "Reviewed fixture");
        assert!(stopped["room"]["thread"].is_object());
        for i in 0..2 {
            for field in ["session", "path", "branch", "tools"] {
                assert_eq!(initial["workers"][i][field], stopped["workers"][i][field]);
            }
        }
        let close = |key: &Value| submit(json!({"id":id,"operation":"roomLeave","key":key}));
        close(&stopped["room"]["key"]).await.unwrap().unwrap();
        assert!(node.agent_flow_state(&owner())["room"].is_null());
        let fresh = submit(create).await.unwrap().unwrap();
        assert_ne!(fresh["binding"]["room"], local["binding"]["room"]);
        assert_ne!(fresh["binding"]["peers"][0]["member"], peers[0]["member"]);
        // A burst between the empty initial read and the first poll spans two pages.
        let key = &fresh["binding"]["key"];
        for seq in 1..=9 {
            submit(json!({"operation":"roomPost","id":id,"key":key,"messageId":uuid::Uuid::new_v4(),"text":format!("burst-{seq}")}))
                .await.unwrap().unwrap();
        }
        let read = |args| node.room_page(owner(), args).unwrap();
        let latest = read(json!({"id":id,"roomPage":key}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(latest["messages"][0]["text"], "burst-2");
        let first = read(json!({"id":id,"roomPage":key,"after":0}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first["messages"][0]["text"], "burst-1");
        assert_eq!(first["hasMore"], true);
        let last = &first["messages"][7];
        assert_eq!(last["text"], "burst-8");
        let next =
            read(json!({"id":id,"roomPage":key,"after":last["seq"],"anchor":last["messageId"]}))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(next["messages"][0]["text"], "burst-9");
        assert_eq!(next["hasMore"], false);
        close(key).await.unwrap().unwrap();
        let original = bind("human").await.unwrap().unwrap();
        assert_eq!(original["binding"]["member"], human["binding"]["member"]);
        assert_eq!(original["binding"]["peers"], human["binding"]["peers"]);
        close(&original["binding"]["key"]).await.unwrap().unwrap();
        assert!(node.flows.insert(Batch::new(upgraded, &plan())).is_ok());
        node.client.shutdown().await;
    };
    runtime.block_on(test);
}
