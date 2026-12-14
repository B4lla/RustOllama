use ai_performance::{traffic::*, transport::Error};
fn queue() -> Result<TrafficQueue, Error> {
    TrafficQueue::new(
        TrafficLimits {
            control_bytes: 10,
            control_items: 2,
            control_item_bytes: 10,
            data_bytes: 20,
            data_items: 5,
            data_item_bytes: 10,
        },
        [1; 32],
    )
}
#[test]
fn control_reserve_is_independent_of_bulk_and_active_data() -> Result<(), Error> {
    let mut q = queue()?;
    let a = q.enqueue(Priority::Workspace, 10)?;
    let b = q.enqueue(Priority::Preload, 10)?;
    assert_eq!(
        q.enqueue(Priority::Interactive, 1),
        Err(Error::Backpressure)
    );
    assert_eq!(q.next_data().map(|d| d.ticket), Some(a));
    let c = q.enqueue(Priority::Control, 10)?;
    assert_eq!(q.next_control().map(|d| d.ticket), Some(c));
    assert!(q.next_data().is_none());
    assert_eq!(q.status().active, 2);
    assert_eq!(q.release(a, false), Err(Error::CleanupUnconfirmed));
    q.release(a, true)?;
    assert_eq!(q.next_data().map(|d| d.ticket), Some(b));
    q.release(c, true)?;
    q.release(b, true)?;
    assert!(q.drained());
    Ok(())
}
#[test]
fn priority_fifo_and_control_dispatch_first() -> Result<(), Error> {
    let mut q = queue()?;
    let slow = q.enqueue(Priority::Preload, 1)?;
    let work = q.enqueue(Priority::Workspace, 1)?;
    let result = q.enqueue(Priority::Results, 1)?;
    let i1 = q.enqueue(Priority::Interactive, 1)?;
    let i2 = q.enqueue(Priority::Interactive, 1)?;
    let c = q.enqueue(Priority::Control, 1)?;
    assert!(q.next_data().is_none());
    assert_eq!(q.next_control().map(|d| d.ticket), Some(c));
    for t in [i1, i2, result, work, slow] {
        assert_eq!(q.next_data().map(|d| d.ticket), Some(t));
        q.release(t, true)?;
    }
    q.release(c, true)?;
    assert!(q.drained());
    Ok(())
}
#[test]
fn stop_retains_queued_and_active_credit_until_cleanup() -> Result<(), Error> {
    let mut q = queue()?;
    let a = q.enqueue(Priority::Workspace, 6)?;
    let b = q.enqueue(Priority::Control, 4)?;
    assert_eq!(q.next_control().map(|d| d.ticket), Some(b));
    q.stop();
    assert!(q.next_data().is_none());
    assert!(q.next_control().is_none());
    assert_eq!(q.enqueue(Priority::Control, 1), Err(Error::Busy));
    assert_eq!(
        q.status(),
        TrafficStatus {
            control_bytes: 4,
            data_bytes: 6,
            queued: 1,
            active: 1,
            stopped: true
        }
    );
    assert_eq!(q.release(b, false), Err(Error::CleanupUnconfirmed));
    q.release(a, true)?;
    q.release(b, true)?;
    assert!(q.drained());
    assert_eq!(q.release(a, true), Err(Error::UnknownTicket));
    Ok(())
}

#[test]
fn cross_queue_ticket_cannot_release_another_session() -> Result<(), Error> {
    let mut a = queue()?;
    let mut b = TrafficQueue::new(
        TrafficLimits {
            control_bytes: 10,
            control_items: 2,
            control_item_bytes: 10,
            data_bytes: 20,
            data_items: 5,
            data_item_bytes: 10,
        },
        [2; 32],
    )?;
    let ta = a.enqueue(Priority::Workspace, 3)?;
    let tb = b.enqueue(Priority::Workspace, 3)?;
    assert_ne!(ta, tb);
    assert_eq!(b.release(ta, true), Err(Error::UnknownTicket));
    assert_eq!(b.status().data_bytes, 3);
    a.release(ta, true)?;
    b.release(tb, true)?;
    Ok(())
}
