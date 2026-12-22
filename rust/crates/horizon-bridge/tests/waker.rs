//! `MemoryLink::set_waker`: a host that sleeps until there is work is woken when something is
//! sent to its end or the link closes, with no lock held, and loses nothing that arrived before
//! the waker was set.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use horizon_bridge::{BridgeMessage, LinkWaker, MemoryLink};

fn counter() -> (Arc<AtomicUsize>, LinkWaker) {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let waker: LinkWaker = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    (count, waker)
}

fn ping(id: i64) -> BridgeMessage {
    BridgeMessage::Ping { id: Some(id) }
}

#[test]
fn a_message_sent_to_an_end_wakes_that_end_only() {
    let (mut a, mut b) = MemoryLink::pair();
    let (for_a, waker_a) = counter();
    let (for_b, waker_b) = counter();
    a.set_waker(Some(waker_a));
    b.set_waker(Some(waker_b));

    a.send(&ping(1)).unwrap();
    assert_eq!(for_b.load(Ordering::SeqCst), 1);
    assert_eq!(
        for_a.load(Ordering::SeqCst),
        0,
        "the sender is not woken by its own send"
    );

    b.send(&ping(2)).unwrap();
    assert_eq!(for_a.load(Ordering::SeqCst), 1);
    assert_eq!(for_b.load(Ordering::SeqCst), 1);
}

#[test]
fn raw_bytes_written_to_an_end_wake_it_too() {
    let (mut a, b) = MemoryLink::pair();
    let (for_b, waker) = counter();
    b.set_waker(Some(waker));
    a.write_all(&[1, 0]).unwrap();
    assert_eq!(
        for_b.load(Ordering::SeqCst),
        1,
        "a partial frame is still something arriving"
    );
}

#[test]
fn work_that_arrived_before_the_waker_is_not_lost() {
    let (mut a, b) = MemoryLink::pair();
    a.send(&ping(1)).unwrap();
    a.send(&ping(2)).unwrap();
    let (count, waker) = counter();
    b.set_waker(Some(waker));
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "told at once that there is something to read"
    );
}

#[test]
fn an_empty_open_link_does_not_call_a_new_waker() {
    let (_a, b) = MemoryLink::pair();
    let (count, waker) = counter();
    b.set_waker(Some(waker));
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn a_link_closed_before_the_waker_calls_it_at_once() {
    let (a, b) = MemoryLink::pair();
    a.close();
    let (count, waker) = counter();
    b.set_waker(Some(waker));
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "shutdown is not missed either"
    );
}

#[test]
fn close_wakes_both_ends_once() {
    let (a, b) = MemoryLink::pair();
    let (for_a, waker_a) = counter();
    let (for_b, waker_b) = counter();
    a.set_waker(Some(waker_a));
    b.set_waker(Some(waker_b));
    b.close();
    assert_eq!(for_a.load(Ordering::SeqCst), 1);
    assert_eq!(for_b.load(Ordering::SeqCst), 1);
    // closing again, from either end, says nothing new
    a.close();
    b.close();
    assert_eq!(for_a.load(Ordering::SeqCst), 1);
    assert_eq!(for_b.load(Ordering::SeqCst), 1);
}

#[test]
fn a_replaced_waker_is_not_called_again_and_the_new_one_is() {
    let (mut a, b) = MemoryLink::pair();
    let (old, old_waker) = counter();
    let (new, new_waker) = counter();
    b.set_waker(Some(old_waker));
    a.send(&ping(1)).unwrap();
    b.set_waker(Some(new_waker));
    let after_replacing = new.load(Ordering::SeqCst);
    assert_eq!(
        after_replacing, 1,
        "the message already waiting wakes the new one at once"
    );
    a.send(&ping(2)).unwrap();
    assert_eq!(
        old.load(Ordering::SeqCst),
        1,
        "nothing reaches the old one after the swap"
    );
    assert_eq!(new.load(Ordering::SeqCst), 2);
}

#[test]
fn a_removed_waker_is_silent_and_removing_needs_no_work_to_be_waiting() {
    let (mut a, b) = MemoryLink::pair();
    let (count, waker) = counter();
    b.set_waker(Some(waker));
    b.set_waker(None);
    a.send(&ping(1)).unwrap();
    a.close();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    // with work waiting, removing does not call anything
    b.set_waker(None);
}

#[test]
fn clones_of_an_end_share_its_waker() {
    let (mut a, b) = MemoryLink::pair();
    let b2 = b.clone();
    let (count, waker) = counter();
    b.set_waker(Some(waker));
    a.send(&ping(1)).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    b2.set_waker(None);
    a.send(&ping(2)).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn a_waker_may_read_the_link_it_was_woken_by() {
    let (mut a, b) = MemoryLink::pair();
    let inbox = Arc::new(Mutex::new(Vec::new()));
    let (reader, sink) = (b.clone(), Arc::clone(&inbox));
    b.set_waker(Some(Arc::new(move || {
        // runs with no lock of the link held, or this would never come back
        let mut reader = reader.clone();
        while let Some(message) = reader.try_read_message().unwrap() {
            sink.lock().unwrap().push(message);
        }
    })));
    a.send(&ping(1)).unwrap();
    a.send(&ping(2)).unwrap();
    assert_eq!(*inbox.lock().unwrap(), vec![ping(1), ping(2)]);
}

#[test]
fn a_waker_may_answer_on_the_link() {
    let (mut a, mut b) = MemoryLink::pair();
    let answering = b.clone();
    b.set_waker(Some(Arc::new(move || {
        let mut answering = answering.clone();
        while let Some(BridgeMessage::Ping { id }) = answering.try_read_message().unwrap() {
            answering.send(&BridgeMessage::Pong { id }).unwrap();
        }
    })));
    a.send(&ping(7)).unwrap();
    assert_eq!(
        a.try_read_message().unwrap(),
        Some(BridgeMessage::Pong { id: Some(7) })
    );
    assert!(
        b.try_read_message().unwrap().is_none(),
        "the waker took the ping"
    );
}

#[test]
fn a_waker_may_replace_or_remove_itself() {
    let (mut a, b) = MemoryLink::pair();
    let calls = Arc::new(AtomicUsize::new(0));
    let (own, seen) = (b.clone(), Arc::clone(&calls));
    b.set_waker(Some(Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        own.set_waker(None);
    })));
    a.send(&ping(1)).unwrap();
    a.send(&ping(2)).unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "it took itself out on the first call"
    );

    let (next, next_waker) = counter();
    let (own, installer_calls) = (b.clone(), Arc::new(AtomicUsize::new(0)));
    let seen = Arc::clone(&installer_calls);
    b.set_waker(Some(Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        own.set_waker(Some(Arc::clone(&next_waker)));
    })));
    // messages are waiting: the first call swapped in `next`, which was then told as well
    assert_eq!(installer_calls.load(Ordering::SeqCst), 1);
    assert_eq!(next.load(Ordering::SeqCst), 1);
    a.send(&ping(3)).unwrap();
    assert_eq!(installer_calls.load(Ordering::SeqCst), 1);
    assert_eq!(next.load(Ordering::SeqCst), 2);
}

#[test]
fn a_waker_may_close_the_link() {
    let (mut a, b) = MemoryLink::pair();
    let closing = b.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    b.set_waker(Some(Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        closing.close();
    })));
    a.send(&ping(1)).unwrap();
    assert!(a.is_closed());
    // the close inside the waker woke it once more, and then nothing is left to say
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(a.send(&ping(2)).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn every_send_from_other_threads_wakes_and_nothing_is_missed() {
    let (a, b) = MemoryLink::pair();
    let (count, waker) = counter();
    b.set_waker(Some(waker));
    let senders: Vec<_> = (0..4)
        .map(|n| {
            let mut link = a.clone();
            thread::spawn(move || {
                for i in 0..50 {
                    link.send(&ping(n * 100 + i)).unwrap();
                }
            })
        })
        .collect();
    for sender in senders {
        sender.join().unwrap();
    }
    assert_eq!(count.load(Ordering::SeqCst), 200);
    let mut reader = b.clone();
    let mut read = 0;
    while reader.try_read_message().unwrap().is_some() {
        read += 1;
    }
    assert_eq!(read, 200);
}

#[test]
fn a_waker_set_while_another_thread_sends_never_misses_the_work() {
    for _ in 0..200 {
        let (a, b) = MemoryLink::pair();
        let mut sender = a.clone();
        let handle = thread::spawn(move || sender.send(&ping(1)).unwrap());
        let (count, waker) = counter();
        b.set_waker(Some(waker));
        handle.join().unwrap();
        // either the send saw the waker or the waker saw the message, never neither
        assert!(count.load(Ordering::SeqCst) >= 1);
    }
}
