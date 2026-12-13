//! Доказательство сериализации снимков (#2470, S1): захват
//! `snapshot_serial_lock` вторым потоком блокируется до освобождения
//! первым. Тест без GPU: драйверу не нужно падать, чтобы доказать,
//! что тела `run_snapshot_by_id` не пересекаются.
mod common;
use common::snapshot_serial_lock;
use std::sync::mpsc::channel;
use std::time::Duration;

#[test]
fn second_lock_acquire_blocks_until_first_releases() {
    let (entered_tx, entered_rx) = channel::<()>();
    let (release_tx, release_rx) = channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = snapshot_serial_lock();
        entered_tx.send(()).expect("канал захвата жив");
        release_rx.recv().expect("канал освобождения жив");
    });
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("поток A захватил snapshot_serial_lock");

    let (done_tx, done_rx) = channel::<()>();
    let waiter = std::thread::spawn(move || {
        let _guard = snapshot_serial_lock();
        done_tx.send(()).expect("канал ожидания жив");
    });

    assert!(
        done_rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "поток B вошёл в захват до освобождения потоком A"
    );

    release_tx.send(()).expect("канал освобождения жив");
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("поток B захватил snapshot_serial_lock после освобождения");
    holder.join().expect("поток A завершён");
    waiter.join().expect("поток B завершён");
}
