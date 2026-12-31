use super::*;
use crate::{Scratch, uid};

fn fixture() -> Result<(Scratch, Store)> {
    let scratch = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
    let store = Store::new(&scratch.0)?;
    Ok((scratch, store))
}

#[test]
fn oldest_eligible_ticket_wins_and_independent_work_bypasses_gpu() -> Result<()> {
    let (_scratch, store) = fixture()?;
    store.set_queue_limits(Some(2), Some(1))?;
    let dir = store.anchor.join(".queue");
    let first = Ticket::join(&dir, &uid(), true, None)?;
    let second = Ticket::join(&dir, &uid(), true, None)?;
    let cpu = Ticket::join(&dir, &uid(), false, None)?;
    let later = Ticket::join(&dir, &uid(), false, None)?;
    assert_eq!(second.poll(&store)?, Decision::Wait(2, "gpu"));
    assert_eq!(later.poll(&store)?, Decision::Wait(4, "capacity"));
    assert_eq!(cpu.poll(&store)?, Decision::Admit);
    assert_eq!(first.poll(&store)?, Decision::Admit);
    assert_eq!(second.poll(&store)?, Decision::Wait(1, "gpu"));
    let status = store.queue_status()?;
    assert_eq!(status["running"], 2);
    assert_eq!(status["runningGpu"], 1);
    assert_eq!(status["waitingGpu"], 1);
    drop(first);
    assert_eq!(later.poll(&store)?, Decision::Wait(2, "capacity"));
    assert_eq!(second.poll(&store)?, Decision::Admit);
    drop(cpu);
    assert_eq!(later.poll(&store)?, Decision::Admit);
    drop((second, later));
    assert_eq!(store.queue_status()?["running"], 0);
    Ok(())
}

#[test]
fn changing_limits_never_evicts_and_cancelled_waiters_leave_no_slot() -> Result<()> {
    let (_scratch, store) = fixture()?;
    let id = uid();
    let cancel = AtomicBool::new(false);
    let (held, wait) = store.admit(&id, true, None, &cancel, &mut |e| {
        assert_eq!(e["state"], "running");
        assert_eq!(e["waitMs"], 0);
    })?;
    assert_eq!(wait, 0);
    let (cancelled, wait) = store.admit(&uid(), true, None, &cancel, &mut |e| {
        assert_eq!(e["state"], "waiting");
        assert_eq!(e["reason"], "gpu");
        assert_eq!(e["waitMs"], 0);
        cancel.store(true, Ordering::Release);
    })?;
    assert!(cancelled.is_none());
    assert!(wait > 0);
    assert_eq!(store.queue_status()?["waiting"], 0);
    store.set_queue_limits(Some(2), Some(2))?;
    let next = Ticket::join(&store.anchor.join(".queue"), &uid(), true, None)?;
    assert_eq!(next.poll(&store)?, Decision::Admit);
    store.set_queue_limits(Some(1), Some(1))?;
    assert_eq!(store.queue_status()?["running"], 2);
    let last = Ticket::join(&store.anchor.join(".queue"), &uid(), false, None)?;
    drop(held);
    assert_eq!(last.poll(&store)?, Decision::Wait(1, "capacity"));
    drop(next);
    assert_eq!(last.poll(&store)?, Decision::Admit);
    Ok(())
}

#[test]
fn total_limit_caps_gpu_capacity_across_separate_updates() -> Result<()> {
    let (_scratch, store) = fixture()?;
    store.set_queue_limits(Some(2), Some(4))?;
    assert_eq!(store.queue_status()?["maxGpuRuns"], 2);
    store.set_queue_limits(Some(1), None)?;
    store.set_queue_limits(Some(3), None)?;
    assert_eq!(store.queue_status()?["maxGpuRuns"], 1);
    Ok(())
}

#[test]
fn external_waiters_keep_global_positions_without_history_or_display_hints() -> Result<()> {
    let (_scratch, store) = fixture()?;
    store.set_preference("history", json!(false))?;
    let dir = store.anchor.join(".queue");
    let local = Ticket::join(&dir, &uid(), false, None)?;
    // Simulate an older CLI with only a locked ticket.
    let id = uid();
    let ticket = File::create_new(dir.join(format!("{:020}.{id}.gpu", 2)))?;
    ticket.try_lock()?;
    let runs = store.external_runs()?;
    assert_eq!(
        runs,
        vec![ExternalRun {
            run_id: id.clone(),
            app_id: None,
            gpu: true,
            position: Some(2),
        }]
    );
    drop(local);
    assert_eq!(store.external_runs()?[0].position, Some(1));
    ticket.set_len(1)?;
    assert_eq!(store.external_runs()?[0].position, None);
    drop(ticket);
    assert!(store.external_runs()?.is_empty());
    Ok(())
}

#[test]
fn recovers_a_dead_owner_and_ignores_unrelated_files() -> Result<()> {
    let (_scratch, store) = fixture()?;
    let dir = store.anchor.join(".queue");
    fs::create_dir_all(&dir)?;
    let stale = dir.join(format!("{:020}.{}.gpu", 1, uid()));
    fs::write(&stale, [0])?;
    fs::write(dir.join("note.cpu"), "test")?;
    assert_eq!(store.queue_status()?["running"], 0);
    assert!(!stale.exists());
    assert!(dir.join("note.cpu").is_file());
    Ok(())
}
