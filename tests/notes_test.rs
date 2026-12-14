//! Notes against MySQL (plan M7 "done when": versions restore, two editors don't overwrite each
//! other, links find notes, other orgs get 404). Needs `DATABASE_URL`; skipped without it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use notes::manager::biz::NotesBiz;
use notes::manager::client::{OrgDirectory, Role};
use notes::manager::repository::NotesRepository;
use notes::pb::service::notes as pb;
use tonic::{Code, Status};

#[derive(Default)]
struct FakeOrgs {
    roles: Mutex<HashMap<(String, String), Role>>,
}

#[async_trait]
impl OrgDirectory for FakeOrgs {
    async fn role(&self, user_id: &str, org_id: &str) -> Result<Role, Status> {
        Ok(*self
            .roles
            .lock()
            .unwrap()
            .get(&(user_id.to_string(), org_id.to_string()))
            .unwrap_or(&Role::None))
    }
    async fn module_enabled(&self, _org_id: &str, _module: &str) -> Result<bool, Status> {
        Ok(true)
    }
}

struct Ctx {
    biz: NotesBiz,
    now: Arc<AtomicI64>,
    org: String,
    owner: String,
    member: String,
    outsider: String,
}

/// The lock serialises the migration. `tokio::sync::OnceCell::get_or_init` does not:
/// every `#[tokio::test]` gets its own runtime, so several tests can enter the
/// initialiser at once and run `run_idempotent` concurrently. sqlx locking is off
/// in that helper, so two migrators race and the second one's ALTER fails with
/// "Duplicate column name", so the columns it was adding never land.
static MIGRATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static MIGRATED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

async fn setup() -> Option<Ctx> {
    // Repository errors are logged, the caller only sees "database error": show the log.
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set: skipping notes integration tests");
        return None;
    };
    // Migrate once, under the lock, so only one migrator touches the schema.
    if !MIGRATED.load(std::sync::atomic::Ordering::Relaxed) {
        let _guard = MIGRATE_LOCK.lock().await;
        if !MIGRATED.load(std::sync::atomic::Ordering::Relaxed) {
            NotesRepository::new(&url).await.expect("migrate");
            MIGRATED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let repo = NotesRepository::from_pool(sqlx::MySqlPool::connect(&url).await.unwrap());
    let orgs = Arc::new(FakeOrgs::default());
    let id = || uuid::Uuid::new_v4().to_string();
    let (org, owner, member, outsider) = (id(), id(), id(), id());
    {
        let mut r = orgs.roles.lock().unwrap();
        r.insert((owner.clone(), org.clone()), Role::Owner);
        r.insert((member.clone(), org.clone()), Role::Member);
    }
    let now = Arc::new(AtomicI64::new(
        Utc.with_ymd_and_hms(2026, 12, 2, 2, 0, 0)
            .unwrap()
            .timestamp(),
    ));
    let n2 = now.clone();
    let biz = NotesBiz::new(repo, orgs).with_clock(Arc::new(move || {
        Utc.timestamp_opt(n2.load(Ordering::SeqCst), 0).unwrap()
    }));
    Some(Ctx {
        biz,
        now,
        org,
        owner,
        member,
        outsider,
    })
}

fn input(body: &str, tags: &[&str]) -> pb::NoteInput {
    pb::NoteInput {
        title: String::new(),
        body: body.into(),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn versions_and_conflicts() {
    let Some(c) = setup().await else { return };
    let n = c
        .biz
        .create_note(
            &c.member,
            pb::CreateNoteRequest {
                org_id: c.org.clone(),
                note: Some(input("# Đi Đà Lạt\nv1", &["du lịch"])),
            },
        )
        .await
        .unwrap();
    assert_eq!((n.title.as_str(), n.version), ("Đi Đà Lạt", 1));

    // Autosave: the first save keeps v1, the next ones within 10 minutes keep nothing.
    let save = |body: &str, v: i32| pb::UpdateNoteRequest {
        id: n.id.clone(),
        note: Some(input(body, &["du lịch"])),
        expected_version: v,
    };
    let n2 = c
        .biz
        .update_note(&c.member, save("# Đi Đà Lạt\nv2", 1))
        .await
        .unwrap();
    c.now.fetch_add(60, Ordering::SeqCst);
    let n3 = c
        .biz
        .update_note(&c.member, save("# Đi Đà Lạt\nv3", 2))
        .await
        .unwrap();
    assert_eq!(n3.version, 3);
    let same = c
        .biz
        .update_note(&c.member, save("# Đi Đà Lạt\nv3", 3))
        .await
        .unwrap();
    assert_eq!(same.version, 3, "nothing changed: no new version");
    let versions = c
        .biz
        .list_versions(&c.member, &n.id)
        .await
        .unwrap()
        .versions;
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![1]
    );

    // A stale editor is told, not silently overwritten.
    let e = c
        .biz
        .update_note(&c.member, save("old tab", 2))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Code::Aborted);

    // The owner edits: the member's state is kept.
    let n4 = c
        .biz
        .update_note(&c.owner, save("# Đi Đà Lạt\nowner", 3))
        .await
        .unwrap();
    let versions = c
        .biz
        .list_versions(&c.member, &n.id)
        .await
        .unwrap()
        .versions;
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![3, 1]
    );
    assert_eq!(versions[0].tags, vec!["du lịch".to_string()]);

    let v1 = c
        .biz
        .get_version(
            &c.member,
            pb::GetVersionRequest {
                note_id: n.id.clone(),
                version: 1,
            },
        )
        .await
        .unwrap();
    assert!(v1.body.ends_with("v1"));
    let restored = c
        .biz
        .restore_version(
            &c.member,
            pb::RestoreVersionRequest {
                note_id: n.id.clone(),
                version: 1,
                expected_version: n4.version,
            },
        )
        .await
        .unwrap();
    assert!(restored.body.ends_with("v1"));
    assert_eq!(restored.version, 5);
    let versions = c
        .biz
        .list_versions(&c.member, &n.id)
        .await
        .unwrap()
        .versions;
    assert_eq!(versions[0].version, 4, "restoring keeps what it replaced");
    let _ = n2;
}

#[tokio::test]
async fn lists_tags_links_and_rights() {
    let Some(c) = setup().await else { return };
    let mut a = input("Mua tủ lạnh\nBảo hành 24 tháng", &["Nhà", "mua sắm"]);
    a.links = vec![pb::NoteLink {
        kind: "task".into(),
        ref_id: "task-1".into(),
    }];
    a.pinned = true;
    let a = c
        .biz
        .create_note(
            &c.member,
            pb::CreateNoteRequest {
                org_id: c.org.clone(),
                note: Some(a),
            },
        )
        .await
        .unwrap();
    let b = c
        .biz
        .create_note(
            &c.owner,
            pb::CreateNoteRequest {
                org_id: c.org.clone(),
                note: Some(input("Họp phụ huynh 100%_đủ", &["nhà"])),
            },
        )
        .await
        .unwrap();

    let list = |q: &str, tag: &str, kind: &str, id: &str| pb::ListNotesRequest {
        org_id: c.org.clone(),
        q: q.into(),
        tag: tag.into(),
        link_kind: kind.into(),
        link_id: id.into(),
        ..Default::default()
    };
    let all = c
        .biz
        .list_notes(&c.member, list("", "", "", ""))
        .await
        .unwrap()
        .notes;
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, a.id, "pinned first");
    assert!(all[0].body.is_empty() && all[0].excerpt.starts_with("Mua tủ lạnh"));
    assert_eq!(
        c.biz
            .list_notes(&c.member, list("bảo hành", "", "", ""))
            .await
            .unwrap()
            .notes
            .len(),
        1
    );
    assert_eq!(
        c.biz
            .list_notes(&c.member, list("100%_", "", "", ""))
            .await
            .unwrap()
            .notes[0]
            .id,
        b.id
    );
    assert_eq!(
        c.biz
            .list_notes(&c.member, list("", "", "task", "task-1"))
            .await
            .unwrap()
            .notes[0]
            .id,
        a.id
    );
    // "Nhà" and "nhà" are one tag.
    assert_eq!(
        c.biz
            .list_notes(&c.member, list("", "nhà", "", ""))
            .await
            .unwrap()
            .notes
            .len(),
        2
    );
    let tags = c.biz.list_tags(&c.member, &c.org).await.unwrap().tags;
    assert_eq!(
        tags.iter()
            .find(|t| t.tag.to_lowercase() == "nhà")
            .unwrap()
            .count,
        2
    );

    // Members don't edit the owner's note; outsiders see nothing.
    let e = c
        .biz
        .update_note(
            &c.member,
            pb::UpdateNoteRequest {
                id: b.id.clone(),
                note: Some(input("x", &[])),
                expected_version: 0,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), Code::PermissionDenied);
    assert_eq!(
        c.biz.get_note(&c.outsider, &a.id).await.unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(
        c.biz
            .list_notes(&c.outsider, list("", "", "", ""))
            .await
            .unwrap_err()
            .code(),
        Code::NotFound
    );

    assert!(c.biz.delete_note(&c.owner, &a.id).await.unwrap().deleted);
    assert_eq!(
        c.biz.get_note(&c.member, &a.id).await.unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(
        c.biz
            .list_notes(&c.member, list("", "", "", ""))
            .await
            .unwrap()
            .notes
            .len(),
        1
    );
}

/// MySQL 8 CI: two notes created at once deadlocked (1213). Saving started with
/// `DELETE … WHERE note_id = ?`, which matches nothing for a new note and takes a gap lock;
/// both inserts then waited on each other. Twenty at once must all go through.
#[tokio::test]
async fn notes_saved_at_the_same_time_do_not_deadlock() {
    let Some(c) = setup().await else { return };
    let biz = Arc::new(c.biz);
    let runs: Vec<_> = (0..20)
        .map(|i| {
            let biz = biz.clone();
            let (user, org) = (c.member.clone(), c.org.clone());
            tokio::spawn(async move {
                let mut n = input(
                    &format!("Ghi chú {i}"),
                    &["Nhà", "mua sắm", &format!("t{i}")],
                );
                n.links = vec![pb::NoteLink {
                    kind: "task".into(),
                    ref_id: format!("task-{i}"),
                }];
                let made = biz
                    .create_note(
                        &user,
                        pb::CreateNoteRequest {
                            org_id: org.clone(),
                            note: Some(n.clone()),
                        },
                    )
                    .await?;
                n.tags = vec!["Nhà".into(), format!("u{i}")];
                n.links = vec![];
                biz.update_note(
                    &user,
                    pb::UpdateNoteRequest {
                        id: made.id,
                        note: Some(n),
                        expected_version: made.version,
                    },
                )
                .await
            })
        })
        .collect();
    for run in runs {
        let saved = run.await.unwrap().expect("no deadlock");
        assert_eq!(saved.tags.len(), 2);
        assert!(saved.links.is_empty());
    }
}
