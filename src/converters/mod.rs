//! Repository rows ↔ proto messages.

use crate::manager::repository::{NoteRow, VersionRow};
use crate::manager::validate::excerpt;
use crate::pb::service::notes as pb;

pub fn note_to_pb(n: &NoteRow) -> pb::Note {
    let source = if n.body.is_empty() {
        &n.excerpt
    } else {
        &n.body
    };
    pb::Note {
        id: n.id.clone(),
        org_id: n.org_id.clone(),
        title: n.title.clone(),
        body: n.body.clone(),
        excerpt: excerpt(source, 200),
        tags: n.tags.clone(),
        pinned: n.pinned,
        archived: n.archived,
        links: n
            .links
            .iter()
            .map(|(kind, ref_id)| pb::NoteLink {
                kind: kind.clone(),
                ref_id: ref_id.clone(),
            })
            .collect(),
        created_by: n.created_by.clone(),
        updated_by: n.updated_by.clone(),
        created_at: n.created_at,
        updated_at: n.updated_at,
        version: n.version,
    }
}

pub fn version_to_pb(v: &VersionRow) -> pb::NoteVersion {
    pb::NoteVersion {
        version: v.version,
        title: v.title.clone(),
        body: v.body.clone(),
        tags: v.tags.clone(),
        created_by: v.created_by.clone(),
        created_at: v.created_at,
        size: v.size,
    }
}
