//! Local project metadata, not a second studio or an authorization source.
//! The host supplies a scope *before* reading project data. Never take this
//! scope from tool arguments, paths, display names or an imported manifest.
use crate::{
    state::Workspace,
    sync::{Store, generation::GenerationEvent},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    io::{Error, ErrorKind, Result},
};

const MAX_BYTES: usize = 512 * 1024;
const MAX_SESSIONS: usize = 512;
const MAX_REFERENCES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    Illustration,
    Comic,
}

impl ProjectKind {
    pub fn workspace(self) -> Workspace {
        match self {
            Self::Illustration => Workspace::Illustration,
            Self::Comic => Workspace::Comic,
        }
    }
}

// Opaque, case-sensitive identifiers only. Never turn these into filenames.
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u16,
    project_id: String,
    kind: ProjectKind,
    sessions: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    session_id: String,
    asset_ids: Vec<String>,
}

fn invalid() -> Error {
    // Do not echo unknown keys, injected paths or document contents in errors.
    Error::new(ErrorKind::InvalidData, "项目清单格式、标识或容量无效")
}

fn parse(bytes: &[u8]) -> Result<Manifest> {
    if bytes.len() > MAX_BYTES {
        return Err(invalid());
    }
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if manifest.version != 1 {
        return Err(Error::new(ErrorKind::Unsupported, "不支持的项目清单版本"));
    }
    if !valid_id(&manifest.project_id)
        || manifest.sessions.is_empty()
        || manifest.sessions.len() > MAX_SESSIONS
    {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    let mut references = 0;
    for session in &manifest.sessions {
        references += session.asset_ids.len();
        if !valid_id(&session.session_id)
            || !ids.insert(&session.session_id)
            || references > MAX_REFERENCES
            || !session.asset_ids.iter().all(|id| valid_id(id))
        {
            return Err(invalid());
        }
    }
    // Serde can decode a struct from a positional tuple or a unit enum
    // from an object. Reject those alternate wire formats to keep the JSON
    // contract unambiguous for TSX. Decode the typed record first: decoding
    // *via* Value would silently accept duplicate keys. Both passes are bounded.
    let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if !shape["kind"].is_string()
        || !shape["sessions"]
            .as_array()
            .is_some_and(|items| items.iter().all(serde_json::Value::is_object))
    {
        return Err(invalid());
    }
    Ok(manifest)
}

/// An inventory, never a permit to open or replace a workspace.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ImportPreview {
    pub project_id: String,
    pub kind: ProjectKind,
    pub sessions: usize,
    pub references: usize,
    pub unique_assets: usize,
    /// Absent, offline and not shared are deliberately indistinguishable.
    pub unresolved_asset_ids: Vec<String>,
}

/// Trusted local UI only. Supply the studio's occupied IDs and *only* asset
/// IDs authorized for this preview. No walk of the gallery, network or writes.
pub fn preview_import(
    bytes: &[u8],
    occupied_projects: &HashSet<String>,
    available_assets: &HashSet<String>,
) -> Result<ImportPreview> {
    let manifest = parse(bytes)?;
    if occupied_projects.contains(&manifest.project_id) {
        return Err(Error::new(
            ErrorKind::AlreadyExists,
            "项目标识冲突，不能覆盖已有项目",
        ));
    }
    let assets: BTreeSet<_> = manifest
        .sessions
        .iter()
        .flat_map(|s| &s.asset_ids)
        .collect();
    Ok(ImportPreview {
        project_id: manifest.project_id,
        kind: manifest.kind,
        sessions: manifest.sessions.len(),
        references: manifest.sessions.iter().map(|s| s.asset_ids.len()).sum(),
        unique_assets: assets.len(),
        unresolved_asset_ids: assets
            .into_iter()
            .filter(|id| !available_assets.contains(*id))
            .cloned()
            .collect(),
    })
}

/// A host-bound creation session. Not an Agent chat session or a document
/// revision. Does not select a different shared editor or authorize generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectScope {
    kind: ProjectKind,
    project_id: String,
    session_id: String,
}

impl ProjectScope {
    pub fn new(kind: ProjectKind, project_id: &str, session_id: &str) -> Result<Self> {
        if !valid_id(project_id) || !valid_id(session_id) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "需要明确的项目和创作会话标识",
            ));
        }
        Ok(Self {
            kind,
            project_id: project_id.into(),
            session_id: session_id.into(),
        })
    }

    pub fn kind(&self) -> ProjectKind {
        self.kind
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Project an already trusted manifest. Never use a preview to infer grants.
    /// Preserve repeated references and their order; no implicit asset import.
    pub fn session_assets(
        &self,
        bytes: &[u8],
        available_assets: &HashSet<String>,
    ) -> Result<Vec<String>> {
        let manifest = parse(bytes)?;
        let denied = || Error::new(ErrorKind::PermissionDenied, "项目、会话或引用资产不可用");
        if manifest.kind != self.kind || manifest.project_id != self.project_id {
            return Err(denied());
        }
        let session = manifest
            .sessions
            .into_iter()
            .find(|s| s.session_id == self.session_id)
            .ok_or_else(denied)?;
        if !session
            .asset_ids
            .iter()
            .all(|id| available_assets.contains(id))
        {
            return Err(denied());
        }
        Ok(session.asset_ids)
    }

    /// The host must bind Store and scope to the same studio. Cursor belongs
    /// to that binding only. Reuse A04's event page, no second queue.
    pub fn generation_changes(&self, store: &Store, after: i64) -> Result<Vec<GenerationEvent>> {
        store.generation_changes(&self.project_id, &self.session_id, after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_bounded_opaque_and_not_paths() {
        assert!(valid_id(&"a".repeat(128)));
        assert!(!valid_id(&"a".repeat(129)));
        for value in [
            "", ".", "..", "./foo", "a/b", r"c:\a", "a:b", "a\0b", "a\nb", " a", "a ", "_a", "标题",
        ] {
            assert!(!valid_id(value));
            assert!(ProjectScope::new(ProjectKind::Comic, "p", value).is_err());
            assert!(ProjectScope::new(ProjectKind::Comic, value, "s").is_err());
        }
        assert_eq!(ProjectKind::Comic.workspace(), Workspace::Comic);
        assert_eq!(
            ProjectKind::Illustration.workspace(),
            Workspace::Illustration
        );
    }
}
