//! Business rules of the notes service.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use tonic::Status;

use crate::converters::{note_to_pb, version_to_pb};
use crate::manager::client::{OrgDirectory, Role};
use crate::manager::repository::{NoteFilter, NoteRow, NotesRepository};
use crate::manager::validate;
use crate::pb::service::notes as pb;

/// Module key in identity's `org_modules` (ADR-0002).
pub const MODULE: &str = "notes";
/// A save keeps the state it replaces once the last kept version is this old.
pub const CHECKPOINT_SECONDS: i64 = 600;

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct NotesBiz {
    pub(crate) repo: NotesRepository,
    pub(crate) orgs: Arc<dyn OrgDirectory>,
    pub(crate) clock: Clock,
}

/// The caller inside one org (ADR-0001 §8).
#[derive(Debug, Clone)]
pub struct Scope {
    pub org_id: String,
    pub user_id: String,
    pub role: Role,
}

impl Scope {
    /// Members edit what they created; owner/admin edit everything (ADR-0001 §4).
    pub fn can_edit(&self, created_by: &str) -> bool {
        self.role.manages() || created_by == self.user_id
    }
}

pub(crate) fn db_err(e: impl std::fmt::Display) -> Status {
    tracing::error!("notes database error: {e}");
    Status::internal("database error")
}

/// Whether a save should keep the state it replaces as a version.
pub fn keep_snapshot(prev: &NoteRow, user_id: &str, last_kept_at: Option<i64>, now: i64) -> bool {
    prev.updated_by != user_id || last_kept_at.is_none_or(|at| now - at >= CHECKPOINT_SECONDS)
}

fn conflict() -> Status {
    Status::aborted("the note was changed by someone else: reload it before saving")
}

impl NotesBiz {
    pub fn new(repo: NotesRepository, orgs: Arc<dyn OrgDirectory>) -> Self {
        Self {
            repo,
            orgs,
            clock: Arc::new(Utc::now),
        }
    }

    /// For tests: a controlled "now".
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    fn now(&self) -> i64 {
        (self.clock)().timestamp()
    }

    /// Resolves the caller in `org_id`. Not a member → NotFound; module off → FailedPrecondition.
    pub async fn scope(&self, user_id: &str, org_id: &str) -> Result<Scope, Status> {
        validate::id("org_id", org_id)?;
        let role = self.orgs.role(user_id, org_id).await?;
        if !role.is_member() {
            return Err(Status::not_found("organization not found"));
        }
        if !self.orgs.module_enabled(org_id, MODULE).await? {
            return Err(Status::failed_precondition(
                "the notes module is off for this organization",
            ));
        }
        Ok(Scope {
            org_id: org_id.to_string(),
            user_id: user_id.to_string(),
            role,
        })
    }

    /// A note and the caller resolved in its org; unknown or other-org notes are NotFound.
    async fn note_scope(&self, user_id: &str, id: &str) -> Result<(NoteRow, Scope), Status> {
        validate::id("id", id)?;
        let n = self
            .repo
            .get(id)
            .await
            .map_err(db_err)?
            .ok_or_else(|| Status::not_found("note not found"))?;
        let scope = self.scope(user_id, &n.org_id).await.map_err(|e| {
            if e.code() == tonic::Code::NotFound {
                Status::not_found("note not found")
            } else {
                e
            }
        })?;
        Ok((n, scope))
    }

    fn editable(scope: &Scope, n: &NoteRow) -> Result<(), Status> {
        if scope.can_edit(&n.created_by) {
            Ok(())
        } else {
            Err(Status::permission_denied(
                "only its author, owners and admins change this note",
            ))
        }
    }

    pub async fn list_notes(
        &self,
        user_id: &str,
        r: pb::ListNotesRequest,
    ) -> Result<pb::ListNotesResponse, Status> {
        let scope = self.scope(user_id, &r.org_id).await?;
        let link = match (r.link_kind.trim(), r.link_id.trim()) {
            ("", "") => None,
            (k, i) if validate::LINK_KINDS.contains(&k) && !i.is_empty() && i.len() <= 36 => {
                Some((k.to_string(), i.to_string()))
            }
            _ => {
                return Err(Status::invalid_argument(
                    "link_kind and link_id go together",
                ))
            }
        };
        let filter = NoteFilter {
            q: r.q.chars().take(200).collect(),
            tag: validate::normalize_tag(&r.tag),
            link,
            include_archived: r.include_archived,
            limit: if r.limit <= 0 {
                100
            } else {
                r.limit.min(500) as i64
            },
        };
        let notes = self
            .repo
            .list(&scope.org_id, &filter)
            .await
            .map_err(db_err)?;
        Ok(pb::ListNotesResponse {
            notes: notes.iter().map(note_to_pb).collect(),
        })
    }

    pub async fn get_note(&self, user_id: &str, id: &str) -> Result<pb::Note, Status> {
        let (n, _) = self.note_scope(user_id, id).await?;
        Ok(note_to_pb(&n))
    }

    pub async fn create_note(
        &self,
        user_id: &str,
        r: pb::CreateNoteRequest,
    ) -> Result<pb::Note, Status> {
        let scope = self.scope(user_id, &r.org_id).await?;
        let f = validate::note_input(r.note.as_ref())?;
        let now = self.now();
        let n = NoteRow {
            id: uuid::Uuid::new_v4().to_string(),
            org_id: scope.org_id,
            title: f.title,
            excerpt: String::new(),
            body: f.body,
            pinned: f.pinned,
            archived: f.archived,
            created_by: user_id.to_string(),
            updated_by: user_id.to_string(),
            created_at: now,
            updated_at: now,
            version: 1,
            tags: f.tags,
            links: f.links,
        };
        self.repo.insert(&n).await.map_err(db_err)?;
        Ok(note_to_pb(&n))
    }

    /// Writes `next` over `prev` (optimistic check on `prev.version`).
    async fn write(
        &self,
        prev: &NoteRow,
        mut next: NoteRow,
        user_id: &str,
        force_snapshot: bool,
    ) -> Result<pb::Note, Status> {
        let now = self.now();
        next.updated_by = user_id.to_string();
        next.updated_at = now;
        next.version = prev.version + 1;
        let snapshot = force_snapshot || {
            let last = self.repo.last_version_at(&prev.id).await.map_err(db_err)?;
            keep_snapshot(prev, user_id, last, now)
        };
        if !self
            .repo
            .save(prev, &next, snapshot)
            .await
            .map_err(db_err)?
        {
            return Err(conflict());
        }
        Ok(note_to_pb(&next))
    }

    pub async fn update_note(
        &self,
        user_id: &str,
        r: pb::UpdateNoteRequest,
    ) -> Result<pb::Note, Status> {
        let (prev, scope) = self.note_scope(user_id, &r.id).await?;
        Self::editable(&scope, &prev)?;
        if r.expected_version != 0 && r.expected_version != prev.version {
            return Err(conflict());
        }
        let f = validate::note_input(r.note.as_ref())?;
        let next = NoteRow {
            title: f.title,
            body: f.body,
            pinned: f.pinned,
            archived: f.archived,
            tags: f.tags,
            links: f.links,
            ..prev.clone()
        };
        // Autosave with nothing new: no version bump.
        if next.title == prev.title
            && next.body == prev.body
            && next.pinned == prev.pinned
            && next.archived == prev.archived
            && next.tags == prev.tags
            && next.links == prev.links
        {
            return Ok(note_to_pb(&prev));
        }
        self.write(&prev, next, user_id, false).await
    }

    pub async fn delete_note(
        &self,
        user_id: &str,
        id: &str,
    ) -> Result<pb::DeleteNoteResponse, Status> {
        let (n, scope) = self.note_scope(user_id, id).await?;
        Self::editable(&scope, &n)?;
        let deleted = self
            .repo
            .delete(&scope.org_id, &n.id, self.now())
            .await
            .map_err(db_err)?;
        Ok(pb::DeleteNoteResponse { deleted })
    }

    pub async fn list_versions(
        &self,
        user_id: &str,
        note_id: &str,
    ) -> Result<pb::ListVersionsResponse, Status> {
        let (n, _) = self.note_scope(user_id, note_id).await?;
        let versions = self.repo.versions(&n.id).await.map_err(db_err)?;
        Ok(pb::ListVersionsResponse {
            versions: versions.iter().map(version_to_pb).collect(),
        })
    }

    pub async fn get_version(
        &self,
        user_id: &str,
        r: pb::GetVersionRequest,
    ) -> Result<pb::NoteVersion, Status> {
        let (n, _) = self.note_scope(user_id, &r.note_id).await?;
        let v = self
            .repo
            .version(&n.id, r.version)
            .await
            .map_err(db_err)?
            .ok_or_else(|| Status::not_found("version not found"))?;
        Ok(version_to_pb(&v))
    }

    /// Puts an earlier version back as a new save; the replaced state is kept as a version.
    pub async fn restore_version(
        &self,
        user_id: &str,
        r: pb::RestoreVersionRequest,
    ) -> Result<pb::Note, Status> {
        let (prev, scope) = self.note_scope(user_id, &r.note_id).await?;
        Self::editable(&scope, &prev)?;
        if r.expected_version != 0 && r.expected_version != prev.version {
            return Err(conflict());
        }
        let v = self
            .repo
            .version(&prev.id, r.version)
            .await
            .map_err(db_err)?
            .ok_or_else(|| Status::not_found("version not found"))?;
        let next = NoteRow {
            title: v.title,
            body: v.body,
            tags: v.tags,
            ..prev.clone()
        };
        self.write(&prev, next, user_id, true).await
    }

    pub async fn list_tags(
        &self,
        user_id: &str,
        org_id: &str,
    ) -> Result<pb::ListTagsResponse, Status> {
        let scope = self.scope(user_id, org_id).await?;
        let tags = self.repo.tags(&scope.org_id).await.map_err(db_err)?;
        Ok(pb::ListTagsResponse {
            tags: tags
                .into_iter()
                .map(|(tag, count)| pb::TagCount {
                    tag,
                    count: count as i32,
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(by: &str) -> NoteRow {
        NoteRow {
            id: "n".into(),
            org_id: "o".into(),
            title: "t".into(),
            body: String::new(),
            excerpt: String::new(),
            pinned: false,
            archived: false,
            created_by: by.into(),
            updated_by: by.into(),
            created_at: 0,
            updated_at: 0,
            version: 3,
            tags: vec![],
            links: vec![],
        }
    }

    #[test]
    fn autosave_makes_checkpoints() {
        assert!(
            keep_snapshot(&row("a"), "a", None, 100),
            "the first save keeps the original"
        );
        assert!(
            !keep_snapshot(&row("a"), "a", Some(100), 400),
            "same person, within 10 minutes"
        );
        assert!(
            keep_snapshot(&row("a"), "a", Some(100), 700),
            "10 minutes later"
        );
        assert!(
            keep_snapshot(&row("a"), "b", Some(100), 101),
            "someone else's state is always kept"
        );
    }
}
