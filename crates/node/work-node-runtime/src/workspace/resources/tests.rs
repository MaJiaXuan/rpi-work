use super::{NativeBinding, ResourceObservation, Value, immutable, json, observation_matches};

#[test]
fn shipped_prompt_upgrade_keeps_previous_sources_immutable() {
    use super::{BASE, BASE_VERSION, DEVELOPER, ORIGINAL_VERSION, shipped_files};

    let root = tempdir();
    let (old_version, old) = shipped_files(false, Some("1.0.0"));
    assert_eq!(old_version, ORIGINAL_VERSION);
    assert_eq!(shipped_files(false, None), (BASE_VERSION, BASE));
    assert_eq!(
        shipped_files(false, Some(BASE_VERSION)),
        (BASE_VERSION, BASE)
    );
    assert_eq!(shipped_files(true, None), (ORIGINAL_VERSION, DEVELOPER));
    for (version, files) in [(old_version, old), (BASE_VERSION, BASE), (old_version, old)] {
        let source = root.path().join(version).join("rpi-work-base");
        for (path, bytes) in files {
            immutable(&source.join(path), bytes.as_bytes()).unwrap();
        }
        assert!(files[0].1.lines().next().unwrap().ends_with(version));
        assert!(files[2].1.contains(version));
    }
    assert_ne!(old[0].1, BASE[0].1);
    assert_ne!(old[1].1, BASE[1].1);
}

#[test]
fn fresh_native_null_operation_matches_typed_omitted_optional_binding() {
    let body = json!({"hostId":"real-generation","binding":{"revision":1,"fingerprint":"a".repeat(64),"operationId":null}});
    let binding: NativeBinding = serde_json::from_value(body["binding"].clone()).unwrap();
    assert!(
        serde_json::to_value(&binding)
            .unwrap()
            .get("operationId")
            .is_none()
    );
    let saved = ResourceObservation {
        generation: "real-generation".into(),
        session_id: "same-id".into(),
        binding,
        body: body.clone(),
    };
    assert!(observation_matches("same-id", &body, &saved));
    assert!(!observation_matches("other-session", &body, &saved));
    let mut old = body.clone();
    old["hostId"] = json!("old-generation");
    assert!(!observation_matches("same-id", &old, &saved));
    let mut stale = body.clone();
    stale["binding"]["revision"] = json!(2);
    assert!(!observation_matches("same-id", &stale, &saved));
    let mut invalid = body;
    invalid["binding"]["revision"] = json!("1");
    assert!(!observation_matches("same-id", &invalid, &saved));
}

#[test]
fn selection_rejects_other_project_references_and_unverified_bytes() {
    use super::{
        LocalWorkspace, NativeCatalog, NativeKind, NativeResource, NativeScope, resource_reference,
    };

    let verified = "a".repeat(64);
    for (kind, selectable) in [
        (
            NativeKind::Package,
            json!({"main_package":{"name":"demo","scope":"project"}}),
        ),
        (
            NativeKind::Skill,
            json!({"skills":["/project/.rpi/skills/demo/SKILL.md"]}),
        ),
        (
            NativeKind::Extension,
            json!({"extensions":["/project/.rpi/extensions/demo"]}),
        ),
    ] {
        let facts = json!({
            "installed": true,
            "ownership": "resource",
            "recordedDigest": verified,
            "observed": {"sha256": verified},
            "selectable": selectable,
        });
        let scope = NativeScope::Project;
        let reference = resource_reference("alpha", scope, kind, "demo", &facts).unwrap();
        let other = resource_reference("beta", scope, kind, "demo", &facts).unwrap();
        let mut catalog = NativeCatalog {
            profile: Value::Null,
            diagnostics: Vec::new(),
            protects_saved_references: true,
            manages_global_resources: true,
            resources: vec![NativeResource {
                reference: reference.clone(),
                scope,
                kind,
                name: "demo".into(),
                facts,
            }],
        };
        assert!(LocalWorkspace::resolve_selectable(&catalog, &reference, kind).is_ok());
        assert!(LocalWorkspace::resolve_selectable(&catalog, &other, kind).is_err());
        catalog.resources[0].facts["observed"]["sha256"] = json!("b".repeat(64));
        assert!(LocalWorkspace::resolve_selectable(&catalog, &reference, kind).is_err());
        catalog.resources[0].facts["observed"] = Value::Null;
        assert!(LocalWorkspace::resolve_selectable(&catalog, &reference, kind).is_err());
    }
}

#[test]
fn immutable_identity_never_overwrites_and_bounds_inputs() {
    let root = tempdir();
    let path = root.path().join("deep/file");
    immutable(&path, b"original").unwrap();
    immutable(&path, b"original").unwrap();
    assert!(immutable(&path, b"different").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert!(
        immutable(
            &root.path().join("too-large"),
            &vec![0; 8 * 1024 * 1024 + 1]
        )
        .is_err()
    );
    assert!(!root.path().join("too-large").exists());
}
#[test]
fn symlink_or_junction_ancestor_cannot_escape_source_root() {
    let root = tempdir();
    let outside = tempdir();
    let link = root.path().join("escape");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    #[cfg(windows)]
    {
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(outside.path())
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(immutable(&link.join("should-not-exist"), b"escape").is_err());
    assert!(!outside.path().join("should-not-exist").exists());
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
}

fn tempdir() -> tempfile::TempDir {
    // macOS exposes its temp directory through /var, which is a system symlink.
    // Resolve that parent so explicit fixture links exercise the path checks.
    tempfile::Builder::new()
        .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
        .unwrap()
}

#[test]
fn concurrent_project_resource_writes_compete_for_one_revision() {
    use super::{
        NativeApply, NativeSelection, NativeTools, commit_project_resource_intent,
        read_project_resource_intent,
    };
    use std::sync::Barrier;

    let directory = tempdir();
    let path = directory
        .path()
        .join("project-resource-config/project.json");
    let request = |operation: &str, revision, package: &str| NativeApply {
        expected_revision: revision,
        operation_id: operation.into(),
        supersedes_operation_id: None,
        target: NativeSelection {
            main_package: package.into(),
            package_instructions: Vec::new(),
            skills: Vec::new(),
            extensions: Vec::new(),
            tools: NativeTools::Default {},
            supplementary_instructions: String::new(),
        },
    };
    let first = request("first", 0, "package-a");
    let second = request("second", 0, "package-b");
    let barrier = Barrier::new(2);
    let [one, two] = std::thread::scope(|scope| {
        let (barrier, path) = (&barrier, &path);
        let start = |request| {
            scope.spawn(move || {
                barrier.wait();
                commit_project_resource_intent(path, request, None)
            })
        };
        let a = start(&first);
        let b = start(&second);
        [a.join().unwrap(), b.join().unwrap()]
    });
    let (winner, loser) = match (one, two) {
        (Ok(1), Err(_)) => (&first, &second),
        (Err(_), Ok(1)) => (&second, &first),
        outcomes => panic!("expected exactly one write, got {outcomes:?}"),
    };
    let saved = read_project_resource_intent(&path).unwrap().unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.operation_id, winner.operation_id);
    assert_eq!(saved.target, winner.target);
    assert_eq!(
        commit_project_resource_intent(&path, winner, None).unwrap(),
        1
    );
    assert!(commit_project_resource_intent(&path, loser, None).is_err());
    let same_id = request(&winner.operation_id, 1, &loser.target.main_package);
    assert!(commit_project_resource_intent(&path, &same_id, None).is_err());
    let next = request("next", 1, &loser.target.main_package);
    assert_eq!(
        commit_project_resource_intent(&path, &next, None).unwrap(),
        2
    );
    assert_eq!(
        read_project_resource_intent(&path).unwrap().unwrap().target,
        next.target
    );
}

#[tokio::test]
async fn clearing_stale_project_defaults_preserves_revision() {
    use super::{
        LocalWorkspace, NativeApply, NativeOperationStatus, NativeSelection,
        commit_project_resource_intent,
    };

    let root = tempdir();
    let workspace = LocalWorkspace::new("unused".into(), root.path().join("node")).unwrap();
    let project = workspace
        .create_project("Project", Some(root.path().to_str().unwrap()), false)
        .await
        .unwrap();
    let stale_request = NativeApply {
        expected_revision: 0,
        operation_id: "stale".into(),
        target: NativeSelection {
            main_package: "missing-package".into(),
            skills: vec!["missing-skill".into()],
            ..NativeSelection::empty()
        },
        supersedes_operation_id: None,
    };
    commit_project_resource_intent(
        &workspace.project_resource_path(&project.id),
        &stale_request,
        None,
    )
    .unwrap();
    let clear = NativeApply {
        expected_revision: 1,
        operation_id: "clear".into(),
        target: NativeSelection::empty(),
        supersedes_operation_id: None,
    };
    for _ in 0..2 {
        let operation = workspace
            .native_apply_project(&project.id, clear.clone())
            .await
            .unwrap();
        assert_eq!(operation.status, NativeOperationStatus::Applied);
        assert_eq!(operation.result_revision, Some(2));
    }
    let state = workspace
        .native_project_resources(&project.id)
        .await
        .unwrap();
    assert_eq!(state.revision, 2);
    assert!(state.selection.is_none());
    assert!(state.diagnostic.is_none());
    let outdated = NativeApply {
        operation_id: "outdated".into(),
        ..clear
    };
    assert!(
        workspace
            .native_apply_project(&project.id, outdated)
            .await
            .is_err()
    );
}

#[test]
fn global_mutations_protect_other_projects_and_offline_session_intents() {
    use super::{
        LocalWorkspace, NativeApply, NativeKind, NativeResource, NativeResourceUsage, NativeScope,
        NativeSelection, NativeTools, commit_project_resource_intent, resource_reference,
    };

    let root = tempdir();
    let workspace = LocalWorkspace::new("unused".into(), root.path().join("node")).unwrap();
    let beta = workspace.registry_path("beta");
    std::fs::create_dir_all(beta.parent().unwrap()).unwrap();
    let facts = json!({"recordedDigest":"original","path":root.path().join("global/skill")});
    let mut skill = NativeResource {
        reference: resource_reference(
            "alpha",
            NativeScope::Global,
            NativeKind::Skill,
            "example",
            &facts,
        )
        .unwrap(),
        scope: NativeScope::Global,
        kind: NativeKind::Skill,
        name: "example".into(),
        facts,
    };
    let beta_reference =
        resource_reference("beta", skill.scope, skill.kind, &skill.name, &skill.facts).unwrap();
    assert_ne!(beta_reference, skill.reference);
    let mut request = NativeApply {
        expected_revision: 0,
        operation_id: "select-skill".into(),
        supersedes_operation_id: None,
        target: NativeSelection {
            main_package: "package".into(),
            package_instructions: Vec::new(),
            skills: vec![beta_reference],
            extensions: Vec::new(),
            tools: NativeTools::Default {},
            supplementary_instructions: String::new(),
        },
    };
    let configured = workspace.project_resource_path("beta");
    commit_project_resource_intent(&configured, &request, None).unwrap();
    assert_eq!(
        workspace
            .resource_references("alpha", NativeScope::Global, &[&skill], 128)
            .unwrap(),
        [NativeResourceUsage::ProjectDefault {
            project_id: "beta".into()
        }]
    );
    assert!(
        workspace
            .check_resource_references("alpha", &skill)
            .unwrap_err()
            .to_string()
            .contains("saved project")
    );
    skill.scope = NativeScope::Project;
    assert!(workspace.check_resource_references("alpha", &skill).is_ok());
    skill.scope = NativeScope::Global;
    request.expected_revision = 1;
    request.operation_id = "unselect-skill".into();
    request.target.skills.clear();
    commit_project_resource_intent(&configured, &request, None).unwrap();
    assert!(workspace.check_resource_references("alpha", &skill).is_ok());

    protect_offline_session_intents(&workspace, &beta, &skill, root.path());
}

fn protect_offline_session_intents(
    workspace: &super::LocalWorkspace,
    registry_path: &std::path::Path,
    skill: &super::NativeResource,
    root: &std::path::Path,
) {
    use super::{NativeResourceUsage, NativeScope};

    let target = json!({"version":1,"main_package":{"name":"example-package","scope":"project"},"skills":[root.join("global/skill/SKILL.md")],"tools":{"mode":"default"}});
    let baseline = json!({"version":1,"tools":{"mode":"default"}});
    let mut cleared_selection = target.clone();
    cleared_selection["skills"] = json!([]);
    let pending = pending_offline_skill(&target);
    for (snapshot, saved, pending) in [
        (
            offline_skill_registry(&baseline, 0, &json!([pending])),
            false,
            true,
        ),
        (offline_skill_registry(&target, 1, &json!([])), true, false),
    ] {
        std::fs::write(registry_path, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_eq!(
            workspace
                .resource_references("alpha", NativeScope::Global, &[skill], 128)
                .unwrap(),
            [NativeResourceUsage::Session {
                project_id: "beta".into(),
                session_id: "offline".into(),
                title: Some("Archived review".into()),
                archived: true,
                saved,
                pending,
            }],
        );
        assert!(
            workspace
                .check_resource_references("alpha", skill)
                .unwrap_err()
                .to_string()
                .contains("saved session")
        );
    }
    let cleared = offline_skill_registry(&cleared_selection, 1, &json!([]));
    std::fs::write(registry_path, serde_json::to_vec(&cleared).unwrap()).unwrap();
    workspace.check_resource_references("alpha", skill).unwrap();
}

fn offline_skill_registry(selection: &Value, revision: u64, operations: &Value) -> Value {
    json!({
        "sessions":[{"sessionId":"offline","projectId":"beta","title":"Archived review"}],
        "preferences":{"offline":{"archived":true}},
        "resources":{"offline":{"selection":selection,"revision":revision,"observation":null,"operations":operations}}
    })
}

fn pending_offline_skill(target: &Value) -> Value {
    json!({
        "request":{"expected_revision":0,"operation_id":"apply-skill","target":target},
        "transition":{"version":1,"operation_id":"apply-skill","expected":{"revision":0,"fingerprint":null},"target":target},
        "status":"pending","result_revision":null,"observation":null,"error":null
    })
}
