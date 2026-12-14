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

/// Толерантность к отравлению (#2470, S1): поток, упавший под
/// захватом, отравляет статичный мьютекс; следующий захват обязан
/// восстановиться через `into_inner`, а не паниковать каскадом по
/// всем остальным снимковым тестам бинаря. Пин ветки `Err(poisoned)`
/// в `snapshot_serial_lock` (тестер #2470).
#[test]
fn poisoned_serial_lock_still_acquires() {
    let poisoner = std::thread::spawn(|| {
        let _guard = snapshot_serial_lock();
        panic!("поток упал под захватом snapshot_serial_lock");
    });
    assert!(
        poisoner.join().is_err(),
        "поток-отравитель обязан был упасть под захватом"
    );
    // Тот же захват после отравления: паника здесь = потеряна толерантность.
    let _guard = snapshot_serial_lock();
}

/// Место вызова (#2470, Low-ревью результата): предыдущий тест пинит
/// только примитив; удаление захвата из `run_snapshot_by_id` оставило
/// бы его зелёным. Пин читает живой harness.rs и требует захват внутри
/// тела `run_snapshot_by_id`.
#[test]
fn run_snapshot_by_id_takes_serial_lock() {
    let harness_path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/common/harness.rs");
    let source =
        std::fs::read_to_string(&harness_path).expect("harness.rs читается из tests/common");
    let body_at = source
        .find("pub fn run_snapshot_by_id")
        .expect("run_snapshot_by_id найден в harness.rs");
    let after_fn = &source[body_at..];
    let before_build = after_fn
        .split("build(size)")
        .next()
        .expect("build(size) найден после run_snapshot_by_id");
    assert!(
        before_build.contains("snapshot_serial_lock()"),
        "run_snapshot_by_id не берёт snapshot_serial_lock до build: сериализация потеряна"
    );
}
