    use super::{TickWait, TickWakeup};
    use std::time::Duration;

    #[tokio::test]
    async fn fresh_wait_zero_is_timeout() {
        let wake = TickWakeup::new();
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn signal_then_wait_zero_is_woken_once() {
        let wake = TickWakeup::new();
        wake.signal();
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn burst_of_signals_coalesces_to_one_woken() {
        let wake = TickWakeup::new();
        wake.signal();
        wake.signal();
        wake.signal();
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    /// Пин последствия семантики TickWakeup для хвоста tick_loop
    /// (run → wait → сайдкары только на Timeout): запись сайдкара после
    /// wait оставляет pending ровно на один внеочередной проход без
    /// сайдкаров, далее Timeout. Проводка в main.rs этим пином не
    /// исполняется и не защищена — сверяется чтением tick_loop.
    #[tokio::test]
    async fn sidecar_write_yields_one_woken_pass_then_timeout() {
        let wake = TickWakeup::new();
        // Проход с таймерным исходом: tick_loop выполнил бы sidecar_ticks.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
        wake.signal();
        // Ровно один внеочередной проход без круга сайдкаров.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        // Далее тишина до таймера: горячего цикла нет.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn analys_signal_sets_both_flags_and_take_clears_analys_only() {
        let wake = TickWakeup::new();
        assert!(!wake.take_analys_pending(), "fresh: no analys trace");
        wake.signal_analys();
        assert!(wake.take_analys_pending(), "analys trace is taken once");
        assert!(!wake.take_analys_pending(), "second take is empty");
        // Общий pending при этом жив: wait всё равно Woken ровно один раз.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn plain_signal_does_not_set_analys_trace() {
        let wake = TickWakeup::new();
        wake.signal();
        assert!(
            !wake.take_analys_pending(),
            "общая мутация не метит след аналитики (#2609)"
        );
    }

    #[test]
    fn status_is_analys_covers_the_wave_stages_only() {
        use super::status_is_analys;
        assert!(status_is_analys("Analys"));
        assert!(status_is_analys("Review Analys"));
        assert!(!status_is_analys("In Progress"));
        assert!(!status_is_analys("Review"));
        assert!(!status_is_analys("Done"));
    }

    #[tokio::test]
    async fn long_wait_returns_woken_after_delayed_signal() {
        let wake = TickWakeup::new();
        let delayed = wake.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            delayed.signal();
        });
        assert_eq!(wake.wait(Duration::from_secs(60)).await, TickWait::Woken);
    }
