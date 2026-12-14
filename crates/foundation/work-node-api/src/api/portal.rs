//! Public discovery metadata is not installation or execution authority.
use std::future::Future;

use serde::{Deserialize, Serialize};

use super::{NativeCopySource, NativeKind, NativeReceipt, NativeResource, NativeScope};

/// The node rejected Portal acquisition before committing a resource write.
pub const PORTAL_ACQUISITION_FAILED: &str = "portal_acquisition_failed";

/// Stable, public download diagnoses shared with localized clients. Never pass
/// through subprocess output, which may contain credentials or node-local paths.
pub mod portal_failure {
    pub const CATALOG_INTERNAL: &str =
        "Resource catalog service error (HTTP 500). Refresh the catalog later.";
    pub const CATALOG_UNAVAILABLE: &str =
        "The resource catalog service is temporarily unavailable. Refresh the catalog later.";
    pub const MANIFEST_MISSING: &str =
        "Release manifest not found (HTTP 404). Check the published version.";
    pub const ARCHIVE_MISSING: &str =
        "Release archive not found (HTTP 404). Check the published platform files.";
    pub const TIMEOUT: &str = "Resource download timed out. Check the node's network and retry.";
    pub const MIRROR_MISS_TIMEOUT: &str = "The CDN returned HTTP 404 and the fallback download timed out. Check the node's download settings and retry.";
    pub const MIRROR_MISS_NETWORK: &str = "The CDN returned HTTP 404 and the fallback could not connect. Check the node's proxy settings.";
    pub const NETWORK: &str =
        "Could not connect to the resource server. Check the node's proxy and network.";
    pub const INTEGRITY: &str = "The downloaded archive failed verification. Check the release or change the download source.";
    pub const TARGET: &str =
        "This release has no archive for the node's platform. Choose a compatible version.";
    pub const DENIED: &str =
        "The download source denied access (HTTP 401/403). Check the node's download settings.";
    pub const INVALID_RELEASE: &str =
        "Release metadata is invalid or does not match the requested package.";
    pub const UNKNOWN: &str = "Resource acquisition failed before installation. See installer.log under the node's artifacts/portal directory.";
}

/// Portal operations on the existing node owner. The caller supplies an
/// authenticated principal for download operations. The owner scopes each
/// download to that principal and validates installation targets.
pub trait PortalApi {
    type Error;

    fn catalog(
        &self,
        query: PortalQuery,
    ) -> impl Future<Output = Result<PortalCatalog, Self::Error>>;

    fn install(
        &self,
        project: Option<&str>,
        request: PortalInstall,
    ) -> impl Future<Output = Result<PortalInstallReceipt, Self::Error>>;

    fn start_download(
        &self,
        project: Option<&str>,
        request: PortalInstall,
        download: &str,
        principal: &str,
    ) -> impl Future<Output = Result<Option<PortalInstallReceipt>, Self::Error>>;

    fn download_progress(
        &self,
        download: &str,
        principal: &str,
    ) -> Result<Option<PortalDownloadProgress>, Self::Error>;

    fn cancel_download(
        &self,
        download: &str,
        principal: &str,
    ) -> Result<PortalDownloadCancel, Self::Error>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct PortalQuery {
    #[serde(rename = "type")]
    pub kind: String,
    pub category: String,
    pub q: String,
    pub sort: String,
    pub lang: String,
    pub page: u32,
    pub per_page: u32,
}
impl Default for PortalQuery {
    fn default() -> Self {
        Self {
            kind: String::new(),
            category: String::new(),
            q: String::new(),
            sort: "name".into(),
            lang: "zh".into(),
            page: 1,
            per_page: 24,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalPackage {
    pub name: String,
    pub version: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub repository: String,
    #[serde(default)]
    pub build_mode: String,
    #[serde(default)]
    pub name_zh: String,
    #[serde(default)]
    pub name_en: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub description_zh: String,
    #[serde(default)]
    pub description_en: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub category: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalMeta {
    pub total: u64,
    pub page: u32,
    #[serde(alias = "per_page")]
    pub per_page: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PortalCatalog {
    pub items: Vec<PortalPackage>,
    pub meta: PortalMeta,
}

/// An explicitly reviewed exact identity, never a shell command or URL to execute.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PortalInstall {
    pub name: String,
    pub version: String,
    pub repository: String,
    pub scope: NativeScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NativeKind>,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<PortalUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<NativeCopySource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortalDownloadProgress {
    Queued,
    Resolving,
    Downloading,
    Transferring { received: u64, total: u64 },
    Verifying,
    WaitingForInstall,
    WaitingForScope,
    Installing,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortalDownloadCancel {
    Cancelled,
    Installing,
    Missing,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PortalUpdate {
    pub reference: String,
    pub version: String,
}

/// The verified portal identity attached by the owner to a catalog resource.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalOrigin {
    pub kind: NativeKind,
    pub repository: String,
}

impl PortalOrigin {
    #[must_use]
    pub fn installed_kind(&self) -> NativeKind {
        match self.kind {
            NativeKind::Skill | NativeKind::Package => NativeKind::Package,
            NativeKind::Extension => NativeKind::Extension,
        }
    }

    #[must_use]
    pub fn catalog_kind(&self) -> &'static str {
        match self.kind {
            NativeKind::Skill => "skill",
            NativeKind::Package => "package",
            NativeKind::Extension => "extension",
        }
    }
}

impl NativeResource {
    /// The package name in the release catalog. Legacy extension names in the
    /// native inventory are library stems, so use the registered package name.
    #[must_use]
    pub fn portal_name(&self) -> Option<&str> {
        if self.kind == NativeKind::Extension && self.facts["ownership"] == "legacy-native" {
            self.facts["uninstallPackage"].as_str()
        } else {
            Some(&self.name)
        }
    }
}

#[must_use]
pub fn newer_resource_version(candidate: &str, current: &str) -> bool {
    semver::Version::parse(candidate)
        .ok()
        .zip(semver::Version::parse(current).ok())
        .is_some_and(|(candidate, current)| candidate.cmp_precedence(&current).is_gt())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalInstallReceipt {
    pub native: NativeReceipt,
    /// Acquisition receipt from the isolated upstream installer.
    pub provenance: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_real_portal_snake_case_meta_and_camel_case_node_wire() {
        let catalog: PortalCatalog = serde_json::from_value(serde_json::json!({
            "items": [], "meta": {"total": 0, "page": 1, "per_page": 24}
        }))
        .unwrap();
        assert_eq!(catalog.meta.per_page, 24);
        let wire = serde_json::to_value(catalog).unwrap();
        assert_eq!(wire["meta"]["perPage"], 24);
        assert!(serde_json::from_value::<PortalCatalog>(wire).is_ok());
    }
}
