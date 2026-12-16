//! Framework-neutral, explicitly approved writeback for one custom storyboard note.
use super::{Change, Command, Event, Origin, Store, conflict, index, invalid};
use crate::scene_plan::SceneSnapshot;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::io::{Error, Result};

mod proof;
pub(super) use proof::{legacy_before, validate_link};

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ComicNotePreview {
    pub id: i64,
    pub scene: usize,
    pub panel: usize,
    pub before: String,
    pub after: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ComicNoteApproval {
    pub id: i64,
    /// The version of the original write, not necessarily the current studio version.
    pub applied_version: i64,
    pub undone: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    format: u32,
    before: SceneSnapshot,
    panel: usize,
    after: String,
}

fn bad_record() -> Error {
    Error::other("无法读取待确认分镜提案")
}

fn pending(raw: &str) -> Result<Pending> {
    let row: Pending = serde_json::from_str(raw)?;
    if row.format != 1
        || row.before.index >= 100
        || row.before.notes().get(index(row.panel)?).is_none()
    {
        return Err(bad_record());
    }
    Ok(row)
}

fn exists(id: i64, row: Option<ComicNoteApproval>) -> Result<ComicNoteApproval> {
    row.ok_or_else(|| Error::other(format!("提案 {id} 尚未确认")))
}

fn receipt(db: &Connection, id: i64) -> Result<Option<ComicNoteApproval>> {
    type Applied = (i64, String, Option<String>, Option<String>);
    let row: Option<Applied> = db
        .query_row(
            "SELECT a.applied_version, e.event, e.inverse, json_extract(e.event,'$.comic_note_approval')
           FROM comic_note_approvals a
           LEFT JOIN events e ON e.version=a.applied_version WHERE a.id=?1 AND a.pending IS NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(Error::other)?;
    row.map(|(applied_version, raw, inverse, witness)| {
        let inverse = inverse.as_deref().map(serde_json::from_str).transpose()?;
        validate_link(
            Some(id),
            applied_version,
            &serde_json::from_str(&raw)?,
            inverse.as_ref(),
            witness.as_deref(),
        )?;
        if witness.is_none() {
            proof::validate_order(db)?;
        }
        Ok(ComicNoteApproval {
            id,
            applied_version,
            undone: inverse.is_none(),
        })
    })
    .transpose()
}

impl Store {
    /// Stage a preview against the version the caller actually read; no canvas write or event.
    pub fn stage_comic_note(
        &mut self,
        version: i64,
        scene: usize,
        panel: usize,
        after: String,
    ) -> Result<ComicNotePreview> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        let state = Self::read(&tx)?;
        if state.version != version {
            return Err(conflict());
        }
        let before = state.board.scene_snapshot(index(scene)?)?;
        let old = before
            .notes()
            .get(index(panel)?)
            .ok_or_else(invalid)?
            .clone();
        if old == after {
            return Err(Error::other("备注没有变化"));
        }
        let mut board = state.board;
        board.set_note(index(scene)?, index(panel)?, after.clone())?;
        let row = Pending {
            format: 1,
            before,
            panel,
            after: after.clone(),
        };
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM comic_note_approvals WHERE pending IS NOT NULL)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(Error::other)?
        {
            return Err(Error::other("已有待确认提案，请先确认或丢弃"));
        }
        tx.execute(
            "INSERT INTO comic_note_approvals(pending) VALUES(?1)",
            [serde_json::to_string(&row)?],
        )
        .map_err(Error::other)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(Error::other)?;
        Ok(ComicNotePreview {
            id,
            scene,
            panel,
            before: old,
            after,
        })
    }

    /// Read-only recovery, including after process restart. Does not call a provider.
    pub fn pending_comic_note(&self) -> Result<Option<ComicNotePreview>> {
        Self::read_pending_comic_note(&self.0)
    }

    pub(super) fn read_pending_comic_note(db: &Connection) -> Result<Option<ComicNotePreview>> {
        let row: Option<(i64, String)> = db
            .query_row(
                "SELECT id,pending FROM comic_note_approvals WHERE pending IS NOT NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(Error::other)?;
        row.map(|(id, raw)| {
            let row = pending(&raw)?;
            Ok(ComicNotePreview {
                id,
                scene: row.before.scene_number(),
                panel: row.panel,
                before: row.before.notes()[row.panel - 1].clone(),
                after: row.after,
            })
        })
        .transpose()
    }

    pub fn comic_note_receipt(&self, id: i64) -> Result<Option<ComicNoteApproval>> {
        receipt(&self.0, id)
    }

    pub fn discard_comic_note(&mut self, id: i64) -> Result<()> {
        let changed = self
            .0
            .execute(
                "DELETE FROM comic_note_approvals WHERE id=?1 AND pending IS NOT NULL",
                [id],
            )
            .map_err(Error::other)?;
        if changed == 1 {
            Ok(())
        } else {
            Err(Error::other("提案已确认、丢弃或不存在"))
        }
    }

    /// The trusted host calls only after explicit approval. A duplicate returns the original receipt.
    pub fn approve_comic_note(&mut self, version: i64, id: i64) -> Result<ComicNoteApproval> {
        self.approve_comic_note_inside(version, id, || {})
    }

    fn approve_comic_note_inside(
        &mut self,
        version: i64,
        id: i64,
        before_commit: impl FnOnce(),
    ) -> Result<ComicNoteApproval> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        if let Some(applied) = receipt(&tx, id)? {
            return Ok(applied);
        }
        let raw = tx
            .query_row(
                "SELECT pending FROM comic_note_approvals WHERE id=?1 AND pending IS NOT NULL",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(Error::other)?
            .ok_or_else(bad_record)?;
        let row = pending(&raw)?;
        let state = Self::read(&tx)?;
        if version != state.version {
            return Err(conflict());
        }
        let scene = row.before.scene_number();
        if state.board.scene_snapshot(index(scene)?)? != row.before {
            return Err(Error::other("原分镜已改变，未写入提案"));
        }
        let witness = proof::Witness {
            receipt_id: id,
            scene,
            panel: row.panel,
            before: row.before.notes()[row.panel - 1].clone(),
            after: row.after.clone(),
        };
        let applied = Self::commit_inside(
            &tx,
            Some(version),
            None,
            Change::Edit(Command::Note {
                scene,
                panel: row.panel,
                text: row.after,
            }),
            Origin::Agent,
        )?;
        if applied.version <= version {
            return Err(Error::other("提案没有产生可撤销的修改"));
        }
        tx.execute(
            "UPDATE comic_note_approvals SET pending=NULL, applied_version=?1 WHERE id=?2",
            params![applied.version, id],
        )
        .map_err(Error::other)?;
        proof::store_witness(&tx, applied.version, witness)?;
        before_commit();
        tx.commit().map_err(Error::other)?;
        Ok(ComicNoteApproval {
            id,
            applied_version: applied.version,
            undone: false,
        })
    }

    /// After reopen, undo exactly the event in the receipt, never a later manual write.
    pub fn undo_comic_note(&mut self, version: i64, id: i64) -> Result<ComicNoteApproval> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        let current = exists(id, receipt(&tx, id)?)?;
        if current.undone {
            return Ok(current);
        }
        Self::commit_inside(
            &tx,
            Some(version),
            None,
            Change::Edit(Command::UndoRevision {
                version: current.applied_version,
            }),
            Origin::Agent,
        )?;
        let result = exists(id, receipt(&tx, id)?)?;
        tx.commit().map_err(Error::other)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::Path,
        process::Command as Process,
        thread,
        time::{Duration, Instant},
    };

    const CASE: &str = "HUIGE_TEST_COMIC_APPROVAL_KILL_PHASE";
    const ROOT: &str = "HUIGE_TEST_COMIC_APPROVAL_DIR";

    fn setup(path: &Path) -> Result<Store> {
        let mut store = Store::open(path)?;
        store.apply(0, Command::AddScene, Origin::Gui)?;
        store.apply(1, Command::AddScene, Origin::Gui)?;
        Ok(store)
    }

    #[test]
    fn claim_survives_conflict_discard_and_competing_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("s.sqlite");
        let mut store = setup(&db)?;
        let first = store.stage_comic_note(2, 2, 1, "改备注".into())?;
        assert!(store.stage_comic_note(2, 1, 1, "不替换".into()).is_err());
        store.apply(
            2,
            Command::Note {
                scene: 2,
                panel: 1,
                text: "手动先改".into(),
            },
            Origin::Gui,
        )?;
        assert!(store.approve_comic_note(2, first.id).is_err());
        assert!(store.approve_comic_note(3, first.id).is_err());
        assert_eq!(store.pending_comic_note()?, Some(first));
        let first = store.pending_comic_note()?.unwrap().id;
        store.discard_comic_note(first)?;
        assert!(store.approve_comic_note(3, first).is_err());
        let next = store.stage_comic_note(3, 2, 1, "新的提案".into())?;
        assert_ne!(first, next.id);
        let applied = store.approve_comic_note(3, next.id)?;
        assert_eq!(applied.applied_version, 4);
        store.apply(
            4,
            Command::Note {
                scene: 1,
                panel: 1,
                text: "后来人工保存".into(),
            },
            Origin::Gui,
        )?;
        assert!(Store::open(&db)?.undo_comic_note(5, next.id).is_err());
        assert_eq!(store.snapshot()?.board.scenes()[0].panels, ["后来人工保存"]);
        assert_eq!(store.approve_comic_note(3, next.id)?, applied);
        assert!(store.events(5)?.is_empty());
        Ok(())
    }

    #[test]
    fn child_approval_writer() -> Result<()> {
        let Ok(phase) = std::env::var(CASE) else {
            return Ok(());
        };
        let dir = std::path::PathBuf::from(std::env::var_os(ROOT).expect("child test directory"));
        let mut store = Store::open(&dir.join("s.sqlite"))?;
        let id = store.pending_comic_note()?.unwrap().id;
        let barrier = || {
            fs::write(dir.join("barrier"), b"waiting").unwrap();
            loop {
                thread::sleep(Duration::from_millis(20));
            }
        };
        store.approve_comic_note_inside(2, id, || {
            if phase == "before" {
                barrier();
            }
        })?;
        barrier();
        #[allow(unreachable_code)]
        Ok(())
    }

    #[test]
    fn process_kill_on_both_sides_of_commit_and_restart_undo() -> Result<()> {
        for phase in ["before", "after"] {
            let dir = tempfile::tempdir()?;
            let db = dir.path().join("s.sqlite");
            let mut store = setup(&db)?;
            let preview = store.stage_comic_note(2, 2, 1, "仅修改第二幕".into())?;
            drop(store);
            let mut child = Process::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "sync::comic_approval::tests::child_approval_writer",
                ])
                .env(CASE, phase)
                .env(ROOT, dir.path())
                .stdout(std::process::Stdio::null())
                .spawn()?;
            let stop = Instant::now() + Duration::from_secs(15);
            loop {
                if dir.path().join("barrier").exists() {
                    break;
                }
                if let Some(status) = child.try_wait()? {
                    panic!("child exit at {phase}: {status}");
                }
                if Instant::now() >= stop {
                    child.kill()?;
                    child.wait()?;
                    panic!("approval did not reach {phase} boundary");
                }
                thread::sleep(Duration::from_millis(15));
            }
            child.kill()?;
            child.wait()?;

            let mut reopened = Store::open(&db)?;
            let before_retry = reopened.snapshot()?;
            if phase == "before" {
                assert_eq!(before_retry.version, 2);
                assert_eq!(before_retry.board.scenes()[1].panels, [""]);
                assert_eq!(reopened.pending_comic_note()?.as_ref(), Some(&preview));
                assert!(reopened.comic_note_receipt(preview.id)?.is_none());
            } else {
                assert_eq!(before_retry.version, 3);
                assert_eq!(before_retry.board.scenes()[1].panels, ["仅修改第二幕"]);
                assert!(reopened.pending_comic_note()?.is_none());
                assert_eq!(
                    reopened
                        .comic_note_receipt(preview.id)?
                        .unwrap()
                        .applied_version,
                    3
                );
            }
            let receipt = reopened.approve_comic_note(2, preview.id)?;
            assert_eq!(reopened.approve_comic_note(2, preview.id)?, receipt);
            assert_eq!(reopened.events(2)?.len(), 1);
            reopened.apply(
                3,
                Command::Select {
                    selected: Some(super::super::Selection {
                        scene: Some(2),
                        panel: 1,
                    }),
                },
                Origin::Gui,
            )?;
            drop(reopened);
            let mut reopened = Store::open(&db)?;
            assert!(reopened.undo_comic_note(4, preview.id)?.undone);
            assert!(reopened.undo_comic_note(4, preview.id)?.undone);
            assert!(reopened.approve_comic_note(2, preview.id)?.undone);
            assert_eq!(reopened.snapshot()?.board.scenes()[1].panels, [""]);
            assert_eq!(reopened.events(4)?[0].undo_of, Some(3));
            assert_eq!(reopened.events(4)?.len(), 1);
        }
        Ok(())
    }
}
