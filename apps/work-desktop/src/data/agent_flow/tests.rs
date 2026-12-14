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
    assert!(
        registry
            .find(&Owner {
                digest: "other".into(),
                ..owner()
            })
            .is_none()
    );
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
