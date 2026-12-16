use huige_core::{
    model::{Backend, Cost, CostUnit},
    prompt_writer::PromptModel,
    sync::{Command, Origin::*, Store, generation::*},
};
use rusqlite::Connection;
use std::{
    io::ErrorKind,
    sync::{Arc, Barrier},
    thread,
};

fn usd(amount: u64) -> Cost {
    Cost {
        amount,
        unit: CostUnit::UsdMicros,
    }
}
fn credit(amount: u64) -> Cost {
    Cost {
        amount,
        unit: CostUnit::ProviderCredits,
    }
}
fn request(db: &Store, id: &str) -> GenerationIntent {
    let prompt = db.snapshot().unwrap();
    GenerationIntent {
        key: GenerationKey {
            project_id: "art".into(),
            session_id: "page".into(),
            operation_id: id.into(),
        },
        focus_revision: 17,
        prompt_version: prompt.version,
        positive: prompt.text.positive,
        negative: prompt.text.negative,
        prompt_model: PromptModel::Anima,
        model_id: "synthetic".into(),
        backend: Backend::RustNative,
        quote: usd(7),
        credit_pool: None,
    }
}

fn delivered(amount: u64) -> Delivery {
    Delivery::Succeeded {
        output_id: "asset-1".into(),
        charged: usd(amount),
    }
}

#[test]
fn restart_cancel_replay_scope_and_no_document_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let order = request(&db, "first");
    let key = &order.key;
    let mut other = request(&db, "second");
    other.key.project_id = "other".into();
    let before = db.queue_generation(&order, usd(7), Agent).unwrap();
    assert_eq!(before.phase, GenerationPhase::Queued);
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(db.queue_generation(&order, usd(7), Agent).unwrap(), before);
    let mut changed = order.clone();
    changed.focus_revision += 1;
    assert!(db.queue_generation(&changed, usd(100), Agent).is_err());
    changed.key.project_id = "other".into();
    assert!(db.generation(&changed.key).is_err());
    assert!(db.cancel_generation(&changed.key, Gui).is_err());
    assert!(db.queue_generation(&changed, usd(100), Agent).is_err());
    assert_eq!(
        db.queue_generation(&other, usd(13), Agent)
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    let cancelled = db.cancel_generation(key, Gui).unwrap();
    assert_eq!(cancelled.phase, GenerationPhase::Cancelled);
    assert_eq!(db.cancel_generation(key, Cli).unwrap(), cancelled);
    assert_eq!(
        db.queue_generation(&order, usd(7), Agent).unwrap(),
        cancelled
    );
    assert_eq!(
        db.dispatch_generation(
            key,
            Agent,
            |_| panic!("approval replay"),
            |_| panic!("redelivery")
        )
        .unwrap(),
        cancelled
    );
    db.queue_generation(&other, usd(7), Cli).unwrap();
    let changes = db.generation_changes("art", "page", 0).unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].operation_id, "first");
    assert!(matches!(changes[0].origin, Agent));
    assert!(matches!(changes[1].origin, Gui));
    assert_eq!(changes[1].phase, GenerationPhase::Cancelled);
    assert_eq!(
        db.generation_changes("art", "page", changes[0].sequence)
            .unwrap()
            .len(),
        1
    );
    assert!(
        db.generation_changes("art", "another", 0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(db.snapshot().unwrap().version, 0);
    assert!(db.events(0).unwrap().is_empty());
}

#[test]
fn authorization_budget_and_prompt_rechecked_after_waiting() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let mut editor = Store::open(&path).unwrap();
    let order = request(&db, "one");
    let mut stale = order.clone();
    stale.negative = "not on screen".into();
    assert!(db.queue_generation(&stale, usd(7), Agent).is_err());
    db.queue_generation(&order, usd(7), Agent).unwrap();
    for cap in [None, Some(usd(6)), Some(credit(10))] {
        assert!(
            db.dispatch_generation(&order.key, Agent, |_| cap, |_| panic!("not authorized"))
                .is_err()
        );
    }
    let fail = db
        .dispatch_generation(
            &order.key,
            Agent,
            |_| {
                editor
                    .apply(
                        0,
                        Command::Prompt {
                            positive: "manual edit".into(),
                            negative: "rain".into(),
                        },
                        Gui,
                    )
                    .unwrap();
                Some(usd(7))
            },
            |_| panic!("stale dispatch"),
        )
        .unwrap_err();
    assert_eq!(fail.kind(), ErrorKind::WouldBlock);
    assert_eq!(db.generation_changes("art", "page", 0).unwrap().len(), 1);
    db.cancel_generation(&order.key, Gui).unwrap();
    let new = request(&db, "two");
    db.queue_generation(&new, usd(7), Agent).unwrap();
    let result = db
        .dispatch_generation(
            &new.key,
            Agent,
            |_| {
                editor.cancel_generation(&new.key, Gui).unwrap();
                Some(usd(7))
            },
            |_| panic!("cancelled"),
        )
        .unwrap();
    assert_eq!(result.phase, GenerationPhase::Cancelled);
}

#[test]
fn unknown_delivery_persists_until_verified_no_double_settlement_or_resend() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let order = request(&db, "first");
    let key = &order.key;
    db.queue_generation(&order, usd(7), Agent).unwrap();
    assert!(db.reconcile_generation(key, delivered(7), Gui).is_err());
    let result = db
        .dispatch_generation(
            key,
            Agent,
            |_| Some(usd(7)),
            |_| {
                let observer = Store::open(&path).unwrap();
                assert_eq!(
                    observer.generation(key).unwrap().1.phase,
                    GenerationPhase::AwaitingReceipt
                );
                Delivery::Uncertain
            },
        )
        .unwrap();
    assert_eq!(result.phase, GenerationPhase::AwaitingReceipt);
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(
        db.dispatch_generation(key, Cli, |_| panic!(), |_| panic!())
            .unwrap(),
        result
    );
    assert!(db.cancel_generation(key, Gui).is_err());
    let next = request(&db, "next");
    assert!(db.queue_generation(&next, usd(13), Agent).is_err());
    assert!(
        db.reconcile_generation(
            key,
            Delivery::Succeeded {
                output_id: "asset-1".into(),
                charged: credit(1)
            },
            Agent
        )
        .is_err()
    );
    let settled = db.reconcile_generation(key, delivered(5), Gui).unwrap();
    assert_eq!(settled.phase, GenerationPhase::Succeeded);
    assert_eq!(settled.charged, Some(usd(5)));
    assert_eq!(
        db.reconcile_generation(key, delivered(5), Cli).unwrap(),
        settled
    );
    assert!(db.reconcile_generation(key, delivered(6), Cli).is_err());
    assert!(
        db.reconcile_generation(key, Delivery::NotSent, Cli)
            .is_err()
    );
    assert_eq!(db.generation_changes("art", "page", 0).unwrap().len(), 3);
    db.queue_generation(&next, usd(12), Agent).unwrap();
    db.dispatch_generation(&next.key, Agent, |_| Some(usd(12)), |_| Delivery::NotSent)
        .unwrap();
    db.queue_generation(&request(&db, "retry-explicit"), usd(12), Agent)
        .unwrap();
}

#[test]
fn budget_units_require_distinct_credit_pools_and_no_integer_truncation() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Store::open(&root.path().join("studio.sqlite")).unwrap();
    let mut order = request(&db, "one");
    order.quote = credit(7);
    assert!(db.queue_generation(&order, credit(7), Gui).is_err());
    order.credit_pool = Some("A".into());
    assert!(db.queue_generation(&order, usd(10), Gui).is_err());
    db.queue_generation(&order, credit(7), Gui).unwrap();
    order.key.operation_id = "two".into();
    assert!(db.queue_generation(&order, credit(7), Gui).is_err());
    order.credit_pool = Some("B".into());
    db.queue_generation(&order, credit(7), Gui).unwrap();
    let mut dollar = request(&db, "usd");
    dollar.quote = usd(u64::MAX);
    assert!(db.queue_generation(&dollar, usd(u64::MAX), Gui).is_err());
    dollar.quote = usd(i64::MAX as u64);
    db.queue_generation(&dollar, dollar.quote, Gui).unwrap();
    assert!(
        db.queue_generation(&request(&db, "one more"), dollar.quote, Gui)
            .is_err()
    );
}

#[test]
fn event_insert_failure_rolls_back_budget_and_never_calls_delivery() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let fault = Connection::open(&path).unwrap();
    let order = request(&db, "first");
    let fail = "CREATE TRIGGER fail_event BEFORE INSERT ON generation_events BEGIN SELECT RAISE(ABORT,'synthetic'); END;";
    fault.execute_batch(fail).unwrap();
    assert!(db.queue_generation(&order, usd(7), Agent).is_err());
    assert!(db.generation(&order.key).is_err());
    fault.execute_batch("DROP TRIGGER fail_event").unwrap();
    db.queue_generation(&order, usd(7), Gui).unwrap();
    fault.execute_batch(fail).unwrap();
    assert!(
        db.dispatch_generation(
            &order.key,
            Agent,
            |_| Some(usd(7)),
            |_| panic!("no committed claim")
        )
        .is_err()
    );
    assert_eq!(
        db.generation(&order.key).unwrap().1.phase,
        GenerationPhase::Queued
    );
    assert_eq!(db.generation_changes("art", "page", 0).unwrap().len(), 1);
}

#[test]
fn concurrent_reservations_and_dispatch_are_serialized_across_connections() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let reader = Store::open(&path).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let handles = ["one", "two"].map(|id| {
        let path = path.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            let mut db = Store::open(&path).unwrap();
            let order = request(&db, id);
            barrier.wait();
            db.queue_generation(&order, usd(7), Agent)
                .map(|_| order.key)
        })
    });
    let mut winners = handles.into_iter().filter_map(|h| match h.join().unwrap() {
        Ok(key) => Some(key),
        Err(e) => {
            assert_eq!(e.kind(), ErrorKind::PermissionDenied);
            None
        }
    });
    let key = winners.next().unwrap();
    assert!(winners.next().is_none());
    let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let handles = [Cli, Agent].map(|origin| {
        let (path, key, barrier, sent) = (path.clone(), key.clone(), barrier.clone(), sent.clone());
        thread::spawn(move || {
            let mut db = Store::open(&path).unwrap();
            db.dispatch_generation(
                &key,
                origin,
                |_| {
                    barrier.wait();
                    Some(usd(7))
                },
                |_| {
                    sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    delivered(7)
                },
            )
            .unwrap();
        })
    });
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        reader.generation_changes("art", "page", 0).unwrap().len(),
        3
    );
}

#[test]
fn interrupted_worker_cannot_resend_even_after_process_restart() {
    // Child exits *inside* the synthetic delivery, skipping all Rust destructors.
    const CHILD: &str = "HUIGE_A04_CHILD_CLAIM_TEST";
    if std::env::var_os(CHILD).is_some() {
        let mut child = Store::open(std::path::Path::new("isolated-a04.sqlite")).unwrap();
        let key = request(&child, "crash").key;
        child
            .dispatch_generation(&key, Agent, |_| Some(usd(7)), |_| std::process::exit(33))
            .unwrap();
        panic!("no claim");
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("isolated-a04.sqlite");
    let mut db = Store::open(&path).unwrap();
    let order = request(&db, "crash");
    db.queue_generation(&order, usd(7), Agent).unwrap();
    drop(db);
    let worker = std::process::Command::new(std::env::current_exe().unwrap())
        .current_dir(root.path())
        .env(CHILD, "1")
        .args([
            "--exact",
            "interrupted_worker_cannot_resend_even_after_process_restart",
        ])
        .output()
        .unwrap();
    assert_eq!(
        worker.status.code(),
        Some(33),
        "{}",
        String::from_utf8_lossy(&worker.stderr)
    );
    let mut db = Store::open(&path).unwrap();
    assert_eq!(
        db.dispatch_generation(&order.key, Cli, |_| panic!(), |_| panic!())
            .unwrap()
            .phase,
        GenerationPhase::AwaitingReceipt
    );
    assert_eq!(db.generation_changes("art", "page", 0).unwrap().len(), 2);
    db.reconcile_generation(&order.key, delivered(10), Gui)
        .unwrap();
    assert!(
        db.queue_generation(&request(&db, "next"), usd(16), Gui)
            .is_err()
    );
}

#[test]
fn scoped_event_pages_resume_past_128_without_dropping_results() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Store::open(&root.path().join("studio.sqlite")).unwrap();
    for i in 0..65 {
        let order = request(&db, &format!("item-{i}"));
        db.queue_generation(&order, usd(7), Agent).unwrap();
        db.cancel_generation(&order.key, Gui).unwrap();
    }
    let page1 = db.generation_changes("art", "page", 0).unwrap();
    assert_eq!(page1.len(), 128);
    let page2 = db
        .generation_changes("art", "page", page1[127].sequence)
        .unwrap();
    assert_eq!(page2.len(), 2);
    assert_eq!(page2[0].operation_id, "item-64");
    assert_eq!(page2[1].phase, GenerationPhase::Cancelled);
    assert!(
        db.generation_changes("art", "page", page2[1].sequence)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn contradicted_claim_after_reopen_never_approves_resends_or_releases_budget() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let order = request(&db, "unresolved");
    db.queue_generation(&order, usd(7), Agent).unwrap();
    db.dispatch_generation(&order.key, Agent, |_| Some(usd(7)), |_| Delivery::Uncertain)
        .unwrap();
    drop(db);
    // A locally damaged projection, with intact committed claim evidence.
    let fault = Connection::open(&path).unwrap();
    for state in [0, 3, 4] {
        fault
            .execute(
                "UPDATE generation_intents SET state=? WHERE operation_id='unresolved'",
                [state],
            )
            .unwrap();
        let mut db = Store::open(&path).unwrap();
        let error = db
            .dispatch_generation(
                &order.key,
                Agent,
                |_| panic!("malformed evidence must not invoke authorization"),
                |_| panic!("malformed evidence must not redeliver"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(
            db.cancel_generation(&order.key, Gui).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            db.reconcile_generation(&order.key, Delivery::NotSent, Gui)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            db.queue_generation(&order, usd(100), Agent)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            db.queue_generation(&request(&db, "new"), usd(7), Agent)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        let journal = db.generation_changes("art", "page", 0).unwrap();
        assert_eq!(journal.len(), 2);
        assert_eq!(journal[1].phase, GenerationPhase::AwaitingReceipt);
    }
}

#[test]
fn terminal_receipt_and_claim_are_required_for_idempotence_and_budget() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let order = request(&db, "billed");
    db.queue_generation(&order, usd(7), Agent).unwrap();
    db.dispatch_generation(&order.key, Agent, |_| Some(usd(7)), |_| delivered(5))
        .unwrap();
    let fault = Connection::open(&path).unwrap();
    for sql in [
        "UPDATE generation_intents SET charged=1,output_id='different' WHERE operation_id='billed'",
        "UPDATE generation_intents SET charged=5,output_id='asset-1' WHERE operation_id='billed';
         DELETE FROM generation_events WHERE operation_id='billed' AND state=1",
    ] {
        fault.execute_batch(sql).unwrap();
        assert_eq!(
            db.reconcile_generation(&order.key, delivered(5), Gui)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            db.queue_generation(&request(&db, "new"), usd(100), Agent)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
    assert_eq!(db.generation_changes("art", "page", 0).unwrap().len(), 2);
}

#[test]
fn input_and_first_reservation_evidence_stay_bound_to_their_original_pool() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let mut original = request(&db, "operation");
    original.quote = credit(7);
    original.credit_pool = Some("A".into());
    db.queue_generation(&original, credit(7), Agent).unwrap();
    let fault = Connection::open(&path).unwrap();
    let mut rewritten = original.clone();
    rewritten.credit_pool = Some("B".into());
    rewritten.model_id = "different-route".into();
    let rewrite = serde_json::to_string(&rewritten).unwrap();
    fault.execute(
        "UPDATE generation_intents SET payload=?,unit='credits:B' WHERE operation_id='operation'",
        [rewrite]
    ).unwrap();
    let mut candidate = original.clone();
    candidate.key.operation_id = "fresh".into();
    // The original pool still knows it reserved this operation. The projected
    // destination pool must also fail closed, but unrelated pools still work.
    for name in ["A", "B"] {
        candidate.credit_pool = Some(name.into());
        assert_eq!(
            db.queue_generation(&candidate, credit(7), Agent)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
    candidate.credit_pool = Some("C".into());
    candidate.key.session_id = "healthy".into();
    db.queue_generation(&candidate, credit(7), Agent).unwrap();
    assert_eq!(db.generation_changes("art", "healthy", 0).unwrap().len(), 1);
    assert_eq!(
        db.generation_changes("art", "page", 0)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn queued_event_scope_binds_read_models_and_historical_pages() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let original = request(&db, "original");
    let mut other = request(&db, "other");
    other.key.project_id = "another-project".into();
    other.key.session_id = "second-session".into();
    db.queue_generation(&original, usd(14), Agent).unwrap();
    db.queue_generation(&other, usd(14), Gui).unwrap();
    db.cancel_generation(&original.key, Gui).unwrap();
    assert_eq!(
        db.generation_changes(&other.key.project_id, &other.key.session_id, 0)
            .unwrap()
            .into_iter()
            .map(|event| event.operation_id)
            .collect::<Vec<_>>(),
        ["other"]
    );
    assert!(
        db.generation_changes(&original.key.project_id, &other.key.session_id, 0)
            .unwrap()
            .is_empty()
    );
    let original_page = db
        .generation_changes(&original.key.project_id, &original.key.session_id, 0)
        .unwrap();
    assert_eq!(original_page.len(), 2);
    assert_eq!(original_page[1].phase, GenerationPhase::Cancelled);
    let mut candidate = original.clone();
    candidate.key.project_id = other.key.project_id.clone();
    candidate.key.session_id = other.key.session_id.clone();

    // Projected coordinates alone, or with a matching mutable payload, are
    // not enough to move a saved task into a different scope.
    drop(db);
    let fixture = Connection::open(&path).unwrap();
    for stored_body in [&original, &candidate] {
        fixture.execute(
            "UPDATE generation_intents SET project_id=?, session_id=?, payload=? WHERE operation_id=?",
            rusqlite::params![
                candidate.key.project_id,
                candidate.key.session_id,
                serde_json::to_string(stored_body).unwrap(),
                original.key.operation_id
            ],
        ).unwrap();
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened.generation(&candidate.key).err().unwrap().kind(),
            ErrorKind::InvalidData
        );
        for cursor in [0, original_page[0].sequence] {
            assert_eq!(
                reopened
                    .generation_changes(
                        &candidate.key.project_id,
                        &candidate.key.session_id,
                        cursor
                    )
                    .err()
                    .unwrap()
                    .kind(),
                ErrorKind::InvalidData
            );
        }
    }
    let db = Store::open(&path).unwrap();
    assert!(
        db.generation_changes(&original.key.project_id, &original.key.session_id, 0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        db.generation(&other.key).unwrap().1.phase,
        GenerationPhase::Queued
    );
}
