//! Decide every native operation before the first mutation. Reuse also works
//! for shared installations. Only an exclusive prebuilt extension can change.
use super::{
    LocalResourceOperation, NativeCatalog, NativeKind, NativeResource, NativeScope, Path, PathBuf,
    Resource, WorkspaceError, conflict, is_digest, kind, resource_label,
};
use semver::Version;
use std::cmp::Ordering;
use work_plugin_api::{ExtensionChange, Source, matches_extension_source};

#[derive(Clone, Copy, Debug)]
pub(super) enum Action<'a> {
    Reuse,
    Install,
    Replace(&'a NativeResource, Replacement),
}
#[derive(Clone, Copy, Debug)]
pub(super) enum Replacement {
    Update,
    Reinstall,
}

impl Action<'_> {
    pub(super) fn operation(self, resource: &Resource, source: PathBuf) -> LocalResourceOperation {
        let kind = kind(resource.kind);
        let name = resource.name.clone();
        let version = Some(resource.version.clone());
        match self {
            Self::Install => LocalResourceOperation::Install {
                kind,
                name,
                source,
                version,
            },
            Self::Replace(_, Replacement::Update) => LocalResourceOperation::Update {
                kind,
                name,
                source,
                version,
            },
            Self::Replace(_, Replacement::Reinstall) => LocalResourceOperation::Reinstall {
                kind,
                name,
                source,
                version,
            },
            Self::Reuse => unreachable!("reuse requires no native operation"),
        }
    }
    pub(super) fn accepts(self, outcome: Option<&str>) -> bool {
        matches!(
            (self, outcome),
            (Self::Install, Some("installed" | "unchanged"))
                | (Self::Replace(..), Some("replaced"))
        )
    }
}

fn problem(resource: &Resource, detail: &str) -> WorkspaceError {
    conflict(&format!(
        "Global {} {}: {detail}. Review the installed resource in the local catalog.",
        resource_label(resource),
        resource.version
    ))
}

fn lookup<'a>(
    catalog: &'a NativeCatalog,
    resource: &Resource,
) -> Result<Option<&'a NativeResource>, WorkspaceError> {
    let mut items = catalog.resources.iter().filter(|entry| {
        entry.scope == NativeScope::Global
            && entry.kind == resource.kind
            && entry.name.eq_ignore_ascii_case(&resource.name)
    });
    match (items.next(), items.next()) {
        (None, _) => Ok(None),
        (Some(entry), None) if entry.name == resource.name => Ok(Some(entry)),
        _ => Err(problem(
            resource,
            "ambiguous or differently cased global name",
        )),
    }
}

fn observed<'a>(entry: &'a NativeResource, resource: &Resource) -> Result<&'a str, WorkspaceError> {
    let facts = &entry.facts;
    if facts["installed"] != true {
        return Err(problem(resource, "not installed or unmanaged"));
    }
    let digest = facts["observed"]["sha256"]
        .as_str()
        .filter(|v| is_digest(v))
        .ok_or_else(|| problem(resource, "installed SHA-256 unavailable"))?;
    if facts["ownership"] == "resource" {
        if facts["recordedDigest"] != digest {
            return Err(problem(
                resource,
                "installed content modified (SHA-256 mismatch)",
            ));
        }
    } else if !(matches!(resource.source, Source::Global { .. })
        && facts["ownership"] == "legacy-native")
    {
        return Err(problem(resource, "managed by a different installer"));
    }
    Ok(digest)
}

fn exact(
    entry: &NativeResource,
    resource: &Resource,
    source: Option<&Path>,
) -> Result<(), WorkspaceError> {
    let facts = &entry.facts;
    let version = facts["version"].as_str().unwrap_or("unknown");
    if version != resource.version {
        return Err(problem(
            resource,
            &format!(
                "installed version {version} differs from requested {}",
                resource.version
            ),
        ));
    }
    match &resource.source {
        Source::Global { sha256 } if facts["observed"]["sha256"] == *sha256 => Ok(()),
        Source::Global { .. } => Err(problem(
            resource,
            "global SHA-256 differs from requested digest",
        )),
        _ if source.is_some_and(|path| facts["source"].as_str().map(Path::new) == Some(path)) => {
            Ok(())
        }
        _ => Err(problem(resource, "different installation source or build")),
    }
}

pub(super) fn verified_resource(
    catalog: &NativeCatalog,
    resource: &Resource,
    source: Option<&Path>,
) -> Result<String, WorkspaceError> {
    let entry = lookup(catalog, resource)?
        .ok_or_else(|| problem(resource, "missing from global catalog"))?;
    let digest = observed(entry, resource)?;
    exact(entry, resource, source)?;
    Ok(digest.to_owned())
}

pub(super) fn plan_resource<'a>(
    catalog: &'a NativeCatalog,
    resource: &Resource,
    source: Option<&Path>,
    change: Option<&ExtensionChange>,
) -> Result<Action<'a>, WorkspaceError> {
    let Some(entry) = lookup(catalog, resource)? else {
        return source
            .map(|_| Action::Install)
            .ok_or_else(|| problem(resource, "missing from global catalog"));
    };
    observed(entry, resource)?;
    let Err(mismatch) = exact(entry, resource, source) else {
        return Ok(Action::Reuse);
    };
    let (Some(source), Some(change)) = (source, change) else {
        return Err(mismatch);
    };
    if resource.kind != NativeKind::Extension || !matches!(resource.source, Source::Prebuilt { .. })
    {
        return Err(mismatch);
    }
    let expected = match change {
        ExtensionChange::Shared => {
            return Err(problem(
                resource,
                "another plugin references this extension",
            ));
        }
        ExtensionChange::Upgrade(id) | ExtensionChange::Reinstall(id) => id,
    };
    let version = entry.facts["version"].as_str().unwrap_or_default();
    if !source
        .parent()
        .and_then(Path::parent)
        .is_some_and(|root| matches_extension_source(&entry.facts, root, expected))
    {
        return Err(problem(
            resource,
            "installed source or version differs from the previous plugin archive",
        ));
    }
    let (Ok(new), Ok(old)) = (Version::parse(&resource.version), Version::parse(version)) else {
        return Err(mismatch);
    };
    match new.cmp_precedence(&old) {
        Ordering::Greater => Ok(Action::Replace(entry, Replacement::Update)),
        Ordering::Equal if matches!(change, ExtensionChange::Reinstall(_)) => {
            Ok(Action::Replace(entry, Replacement::Reinstall))
        }
        Ordering::Equal => Err(problem(
            resource,
            "different build of the same version requires explicit reinstall confirmation",
        )),
        Ordering::Less => Err(problem(
            resource,
            &format!("cannot downgrade installed version {old}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_plugin_api::extension_identity;

    fn fixture() -> (NativeCatalog, Resource, PathBuf, String) {
        let file = format!("library.{}", std::env::consts::DLL_EXTENSION);
        let root = Path::new("staged");
        let old = "a".repeat(64);
        let next = root.join("b".repeat(64)).join(&file);
        let sha = "c".repeat(64);
        let resource = Resource {
            kind: NativeKind::Extension,
            name: "test-extension".into(),
            version: "0.7.11".into(),
            source: Source::Prebuilt {
                targets: std::collections::BTreeMap::new(),
            },
        };
        let entry = NativeResource {
            kind: resource.kind,
            scope: NativeScope::Global,
            name: resource.name.clone(),
            reference: "fixture".into(),
            facts: json!({
                "installed":true,"ownership":"resource","version":"0.7.10","source":root.join(&old).join(file),
                "recordedDigest":sha,"observed":{"sha256":sha}
            }),
        };
        let catalog = NativeCatalog {
            resources: vec![entry],
            profile: json!({}),
            diagnostics: vec![],
            protects_saved_references: true,
            manages_global_resources: true,
        };
        (catalog, resource, next, extension_identity("0.7.10", &old))
    }

    #[test]
    fn only_the_verified_previous_snapshot_can_be_replaced() {
        let (mut catalog, resource, path, key) = fixture();
        let approve = ExtensionChange::Upgrade(key);
        let plan = |catalog: &NativeCatalog, change: Option<&ExtensionChange>| {
            plan_resource(catalog, &resource, Some(&path), change)
                .map(|action| matches!(action, Action::Replace(_, Replacement::Update)))
        };
        assert!(plan(&catalog, Some(&approve)).unwrap());
        assert!(
            plan(&catalog, None)
                .unwrap_err()
                .to_string()
                .contains("0.7.10")
        );
        assert!(plan(&catalog, Some(&ExtensionChange::Shared)).is_err());
        assert!(plan(&catalog, Some(&ExtensionChange::Upgrade("0".repeat(64)))).is_err());
        let original = catalog.resources[0].clone();
        for (field, value) in [
            ("version", json!("0.7.9")),
            (
                "source",
                json!(
                    Path::new("foreign")
                        .join("a".repeat(64))
                        .join(path.file_name().unwrap().to_str().unwrap())
                ),
            ),
            ("recordedDigest", json!("0".repeat(64))),
            ("installed", json!(false)),
            ("ownership", json!("legacy-native")),
            ("observed", json!({})),
        ] {
            catalog.resources[0] = original.clone();
            catalog.resources[0].facts[field] = value;
            assert!(plan(&catalog, Some(&approve)).is_err(), "{field}");
        }
        catalog.resources = vec![original.clone(), original];
        assert!(plan(&catalog, Some(&approve)).is_err());
    }

    #[test]
    fn same_version_requires_confirmation_and_downgrades_are_blocked() {
        let (catalog, mut resource, path, key) = fixture();
        let approve = ExtensionChange::Reinstall(key.clone());
        resource.version = "0.7.10".into();
        assert!(
            plan_resource(
                &catalog,
                &resource,
                Some(&path),
                Some(&ExtensionChange::Upgrade(key))
            )
            .is_err()
        );
        assert!(matches!(
            plan_resource(&catalog, &resource, Some(&path), Some(&approve)),
            Ok(Action::Replace(_, Replacement::Reinstall))
        ));
        resource.version = "0.7.9".into();
        assert!(plan_resource(&catalog, &resource, Some(&path), Some(&approve)).is_err());
        resource.source = Source::Global {
            sha256: "c".repeat(64),
        };
        assert!(plan_resource(&catalog, &resource, None, Some(&approve)).is_err());
        resource.version = "0.7.10".into();
        assert!(matches!(
            plan_resource(&catalog, &resource, None, Some(&approve)),
            Ok(Action::Reuse)
        ));
    }
}
