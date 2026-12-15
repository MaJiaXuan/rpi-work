//! Install a verified archive through the same global native resource owner.
use super::{
    LocalError, LocalWorkspace, NativeCatalog, NativeResource, NativeScope, WorkspaceError,
    conflict, invalid, kind, plain_directory, workspace,
};
use rpi_extcore::resources::{
    ResourceScope,
    local::{LocalResourceOperation, LocalResourceRequest},
};
mod plan;
use plan::{Action, plan_resource, verified_resource};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use work_plugin_api::{
    Archive, ExtensionChanges, Manifest, NativeKind, PluginResourceResult, Resource, is_digest,
    kind_name,
};

impl LocalWorkspace {
    /// The in-process caller presents the archive and obtains trust before calling.
    pub async fn install_local_plugin_resources(
        &self,
        archive: Arc<Archive>,
    ) -> Result<Vec<PluginResourceResult>, WorkspaceError> {
        self.install_local_plugin_with_changes(archive, ExtensionChanges::new())
            .await
    }

    /// The local control caller holds the registry lock and supplies the previous
    /// snapshot identities. An archive cannot grant itself replacement rights.
    pub async fn install_local_plugin_with_changes(
        &self,
        archive: Arc<Archive>,
        changes: ExtensionChanges,
    ) -> Result<Vec<PluginResourceResult>, WorkspaceError> {
        let lease = self.inner.lifecycle.clone().write_owned().await;
        let owner = self.clone();
        // Retain ownership until all native operations and readback settle.
        tokio::spawn(async move {
            let _lease = lease;
            owner.install_global_archive(&archive, &changes).await
        })
        .await
        .map_err(|_| LocalError::Initialization("plugin installer worker failed".into()))?
    }

    async fn install_global_archive(
        &self,
        archive: &Arc<Archive>,
        changes: &ExtensionChanges,
    ) -> Result<Vec<PluginResourceResult>, WorkspaceError> {
        let manifest = archive.manifest();
        let resources = &manifest.resources;
        if !manifest.needs_local_resources() {
            return Ok(Vec::new());
        }
        let service = self.service_for_root(&self.inner.control_root)?;
        let project = workspace::Project::new(&service.config.project)
            .map_err(LocalError::from)?
            .id;
        let catalog = self
            .catalog_for_scopes(&service, &[NativeScope::Global])
            .await?;
        let dependencies = resolve_external_dependencies(&catalog, manifest)?;
        if resources.is_empty() {
            return Ok(dependencies);
        }
        let stage = self.inner.data.join("artifacts/work-plugins");
        let archive_copy = archive.clone();
        let sources = tokio::task::spawn_blocking(move || stage_sources(&stage, &archive_copy))
            .await
            .map_err(|_| LocalError::Initialization("plugin snapshot worker failed".into()))??;
        let plan = resources
            .iter()
            .zip(&sources)
            .map(|(resource, source)| {
                let action = plan_resource(
                    &catalog,
                    resource,
                    source.as_deref(),
                    changes.get(&resource.name),
                )?;
                if let Action::Replace(entry, _) = action {
                    self.check_resource_references(&project, entry)?;
                }
                Ok(action)
            })
            .collect::<Result<Vec<_>, WorkspaceError>>()?;

        let needs_readback = plan.iter().any(|action| !matches!(action, Action::Reuse));
        let mut installed = Vec::new();
        for ((resource, source), action) in resources.iter().zip(&sources).zip(plan) {
            if matches!(action, Action::Reuse) {
                continue;
            }
            let source = source
                .clone()
                .ok_or_else(|| invalid("missing staged plugin source"))?;
            let request = LocalResourceRequest {
                project_id: project.clone(),
                scope: ResourceScope::Global,
                operation: action.operation(resource, source),
            };
            let receipt = self
                .run_resource_mutation(
                    &project,
                    NativeScope::Global,
                    matches!(action, Action::Replace(..)),
                    || {
                        self.manage_local_resource(
                            &service,
                            request.clone(),
                            Some(&catalog.profile),
                        )
                    },
                )
                .await
                .map_err(|error| installation_error(resource, &installed, &error.to_string()))?;
            let outcome = receipt.observation["data"]["outcome"].as_str();
            if !receipt.success || !action.accepts(outcome) {
                let error = receipt.observation["error"]
                    .as_str()
                    .unwrap_or("native result unconfirmed");
                return Err(installation_error(resource, &installed, error));
            }
            if outcome != Some("unchanged") {
                installed.push(resource_label(resource));
            }
        }
        let observed = if needs_readback {
            self.catalog_for_scopes(&service, &[NativeScope::Global]).await.map_err(|error| {
                conflict(&format!("Global readback failed after native installation. Retry the same archive. {error}"))
            })?
        } else {
            catalog
        };
        let mut results = verified_results(resources, &sources, &observed, &installed)?;
        let dependencies = if needs_readback {
            resolve_external_dependencies(&observed, manifest)?
        } else {
            dependencies
        };
        results.extend(dependencies);
        Ok(results)
    }
}

fn verified_results(
    resources: &[Resource],
    sources: &[Option<PathBuf>],
    observed: &NativeCatalog,
    installed: &[String],
) -> Result<Vec<PluginResourceResult>, WorkspaceError> {
    resources
        .iter()
        .zip(sources)
        .map(|(resource, source)| {
            Ok(PluginResourceResult {
                name: resource.name.clone(),
                kind: resource.kind,
                reused: !installed.contains(&resource_label(resource)),
                sha256: verified_resource(observed, resource, source.as_deref())?,
            })
        })
        .collect()
}

fn resolve_external_dependencies(
    catalog: &NativeCatalog,
    manifest: &Manifest,
) -> Result<Vec<PluginResourceResult>, WorkspaceError> {
    let mut results = Vec::new();
    let mut problems = Vec::new();
    for dependency in manifest.external_dependencies() {
        let requirement = semver::VersionReq::parse(&dependency.version)
            .map_err(|_| invalid("invalid plugin dependency version requirement"))?;
        let mut candidates = catalog.resources.iter().filter(|entry| {
            entry.scope == NativeScope::Global
                && entry.kind == dependency.kind
                && entry.name == dependency.name
                && entry.facts["installed"] == true
        });
        let result = match (candidates.next(), candidates.next()) {
            (None, _) => Err("missing from the local global catalog".into()),
            (Some(_), Some(_)) => Err("multiple installed resources have this name".into()),
            (Some(entry), None) => {
                verify_dependency(entry, &requirement, dependency.sha256.as_deref())
            }
        };
        match result {
            Ok(sha256) => results.push(PluginResourceResult {
                kind: dependency.kind,
                name: dependency.name.clone(),
                reused: true,
                sha256: sha256.to_owned(),
            }),
            Err(problem) => problems.push(format!(
                "{} {} ({}): {problem}",
                kind_name(dependency.kind),
                dependency.name,
                dependency.version
            )),
        }
    }
    if problems.is_empty() {
        Ok(results)
    } else {
        Err(conflict(&format!(
            "Unresolved plugin dependencies: {}",
            problems.join("; ")
        )))
    }
}

fn verify_dependency<'a>(
    entry: &'a NativeResource,
    requirement: &semver::VersionReq,
    pinned: Option<&str>,
) -> Result<&'a str, String> {
    let facts = &entry.facts;
    let version = facts["version"]
        .as_str()
        .ok_or("installed version is unavailable")?;
    let version = semver::Version::parse(version).map_err(|_| "installed version is invalid")?;
    if !requirement.matches(&version) {
        return Err(format!("installed version {version} does not match"));
    }
    let digest = facts["observed"]["sha256"]
        .as_str()
        .filter(|digest| is_digest(digest))
        .ok_or("installed SHA-256 is unavailable")?;
    if pinned.is_some_and(|expected| expected != digest) {
        return Err("installed SHA-256 does not match".into());
    }
    if (facts["ownership"] == "resource" && facts["recordedDigest"] == digest)
        || (facts["ownership"] == "legacy-native" && pinned.is_some())
    {
        Ok(digest)
    } else {
        Err("installed content has changed or requires a verified global SHA-256".into())
    }
}

fn resource_label(resource: &Resource) -> String {
    format!("{} {}", kind_name(resource.kind), resource.name)
}

fn installation_error(resource: &Resource, installed: &[String], detail: &str) -> WorkspaceError {
    let prefix = format!(
        "Could not install global {}: {detail}",
        resource_label(resource)
    );
    if installed.is_empty() {
        conflict(&prefix)
    } else {
        conflict(&format!(
            "{prefix}. Already installed: {}. Retry the same archive to resume.",
            installed.join(", ")
        ))
    }
}

fn stage_sources(root: &Path, archive: &Archive) -> Result<Vec<Option<PathBuf>>, WorkspaceError> {
    archive
        .manifest()
        .resources
        .iter()
        .map(|resource| {
            let Some(path) = resource.local_path().map_err(|error| invalid(&error))? else {
                return Ok(None);
            };
            let (entry, files) = if let Some(bytes) = archive.file(path) {
                let entry = format!("library.{}", std::env::consts::DLL_EXTENSION);
                let files = BTreeMap::from([(entry.clone(), bytes)]);
                (entry, files)
            } else {
                let contents: BTreeMap<_, _> = archive.files_under(path).collect();
                if resource.kind == NativeKind::Skill {
                    let skill = contents
                        .iter()
                        .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
                        .collect();
                    if super::skill_import::validate_skill(&skill)? != resource.name {
                        return Err(invalid(
                            "bundled Skill name must match SKILL.md front matter",
                        ));
                    }
                }
                let files = contents
                    .into_iter()
                    .map(|(name, bytes)| (format!("snapshot/{name}"), bytes))
                    .collect();
                ("snapshot".into(), files)
            };
            stage_payload(root, &files).map(|root| Some(root.join(entry)))
        })
        .collect()
}

fn stage_payload(root: &Path, files: &BTreeMap<String, &[u8]>) -> Result<PathBuf, WorkspaceError> {
    plain_directory(root, true)?;
    let root = root.canonicalize().map_err(LocalError::from)?;
    let source = root.join(work_plugin_api::snapshot_digest(files));
    if !source.try_exists().map_err(LocalError::from)? {
        let stage = tempfile::tempdir_in(&root).map_err(LocalError::from)?;
        for (name, bytes) in files {
            let file = stage.path().join(name);
            let parent = file
                .parent()
                .ok_or_else(|| invalid("missing plugin payload parent"))?;
            fs::create_dir_all(parent).map_err(LocalError::from)?;
            let mut file = File::create_new(file).map_err(LocalError::from)?;
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(LocalError::from)?;
        }
        fs::rename(stage.path(), &source).map_err(LocalError::from)?;
    }
    let mut directories = BTreeSet::new();
    for name in files.keys() {
        directories.extend(name.match_indices('/').map(|(end, _)| &name[..end]));
    }
    verify_snapshot(&source, "", files, &directories)?;
    Ok(source)
}

fn verify_snapshot(
    root: &Path,
    relative: &str,
    files: &BTreeMap<String, &[u8]>,
    directories: &BTreeSet<&str>,
) -> Result<(), WorkspaceError> {
    let directory = root.join(relative);
    plain_directory(&directory, false)?;
    let mut seen = 0;
    for entry in fs::read_dir(directory).map_err(LocalError::from)? {
        let entry = entry.map_err(LocalError::from)?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| invalid("non-UTF-8 plugin snapshot entry"))?;
        let name = if relative.is_empty() {
            name.to_owned()
        } else {
            format!("{relative}/{name}")
        };
        if directories.contains(name.as_str()) {
            verify_snapshot(root, &name, files, directories)?;
            continue;
        }
        let expected = files
            .get(&name)
            .ok_or_else(|| conflict("unexpected file in immutable plugin snapshot"))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(LocalError::from)?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() != expected.len() as u64
        {
            return Err(conflict("immutable plugin snapshot file changed"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(conflict("plugin snapshot reparse point rejected"));
            }
        }
        let mut actual = Vec::new();
        File::open(path)
            .and_then(|file| {
                file.take(expected.len() as u64 + 1)
                    .read_to_end(&mut actual)
            })
            .map_err(LocalError::from)?;
        if actual != *expected {
            return Err(conflict("immutable plugin snapshot content changed"));
        }
        seen += 1;
    }
    let prefix = if relative.is_empty() {
        String::new()
    } else {
        format!("{relative}/")
    };
    let expected_files = files
        .range(prefix.clone()..)
        .take_while(|(path, _)| path.starts_with(&prefix))
        .filter(|(path, _)| !path[prefix.len()..].contains('/'))
        .count();
    if seen != expected_files {
        return Err(conflict("immutable plugin snapshot is missing files"));
    }
    for expected in directories
        .iter()
        .filter(|path| path.starts_with(&prefix) && !path[prefix.len()..].contains('/'))
    {
        plain_directory(&root.join(expected), false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_global_dependencies_and_reports_all_preflight_failures() {
        let digest = "a".repeat(64);
        let manifest: Manifest = serde_json::from_value(json!({
            "schemaVersion": 2, "id": "review", "name": "Review", "version": "1.0.0",
            "engines": {"work": "*"},
            "dependencies": [
                {"kind": "skill", "name": "checklist", "version": "^1"},
                {"kind": "package", "name": "review-kit", "version": ">=2, <3"},
                {"kind": "extension", "name": "review_helper", "version": "=3.0.0", "sha256": digest}
            ],
            "contributions": [{"type": "ui", "id": "card", "slot": "home.cards", "title": "Review"}]
        })).unwrap();
        manifest.validate("0.1.37").unwrap();
        let entry = |kind, name: &str, scope, version, ownership| NativeResource {
            reference: name.into(),
            scope,
            kind,
            name: name.into(),
            facts: json!({ "installed": true, "version": version, "ownership": ownership,
                "recordedDigest": digest, "observed": {"sha256": digest} }),
        };
        let mut catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: false,
            profile: json!({}),
            diagnostics: Vec::new(),
            resources: vec![
                entry(
                    NativeKind::Skill,
                    "checklist",
                    NativeScope::Project,
                    "1.1.0",
                    "resource",
                ),
                entry(
                    NativeKind::Package,
                    "review-kit",
                    NativeScope::Global,
                    "1.5.0",
                    "resource",
                ),
                entry(
                    NativeKind::Extension,
                    "review_helper",
                    NativeScope::Global,
                    "3.0.0",
                    "legacy-native",
                ),
            ],
        };
        catalog.resources[2].facts["observed"]["sha256"] = json!("b".repeat(64));
        let error = resolve_external_dependencies(&catalog, &manifest)
            .unwrap_err()
            .to_string();
        assert!(error.contains("Skill checklist (^1): missing"));
        assert!(
            error.contains("Package review-kit (>=2, <3): installed version 1.5.0 does not match")
        );
        assert!(
            error.contains("Extension review_helper (=3.0.0): installed SHA-256 does not match")
        );

        catalog.resources[0].scope = NativeScope::Global;
        catalog.resources[1].facts["version"] = json!("2.0.1");
        catalog.resources[2].facts["observed"]["sha256"] = json!(digest);
        catalog.resources[2].facts["recordedDigest"] = serde_json::Value::Null;
        let resolved = resolve_external_dependencies(&catalog, &manifest).unwrap();
        assert_eq!(resolved.len(), 3);
        assert!(
            resolved
                .iter()
                .all(|result| result.reused && result.sha256 == digest)
        );

        let mut unpinned = manifest.clone();
        unpinned.dependencies[2].sha256 = None;
        assert!(resolve_external_dependencies(&catalog, &unpinned).is_err());
        catalog.resources[0].facts["recordedDigest"] = json!("b".repeat(64));
        let error = resolve_external_dependencies(&catalog, &manifest)
            .unwrap_err()
            .to_string();
        assert!(error.contains("installed content has changed"));
    }
}
