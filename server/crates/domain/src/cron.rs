//! Кроны: расписание (value object) и инварианты файра. Чистый домен:
//! ноль зависимостей, время — epoch ms; грамматика строк носителя и
//! рендер штампов учёта — юзкейс/инфра (crons.rs, naming).

use std::fmt;

use crate::agent::AgentSlot;
/// Мастер крона: вики-док `cron/<имя>/README.md` с валидным расписанием.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronMaster {
    pub slug: String,
    pub title: String,
    pub schedule: Schedule,
    /// Агент рана: дефолтная сессия или роль конвейера.
    pub agent: AgentSlot,
    /// fm `project` — ссылка на [[project]] конфига сервера: роутинг
    /// executor и checkout крон-рана (#1214, плоская раскладка /cron).
    pub project: String,
    /// Тело мастера (промпт рана).
    pub body: String,
}

/// Расписание крона: распарсенный вид за инкапсуляцией; строится
/// парсером юзкейс-слоя (Schedule::new — валидированные value-типы).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    kind: ScheduleKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleKind {
    Interval(IntervalMinutes),
    Daily(JstTime),
    Once {
        at: JstTime,
        on: JstDate,
    },
    /// cron-expr (время JST).
    Cron(CronSchedule),
}

impl Schedule {
    pub fn new(kind: ScheduleKind) -> Self {
        Self { kind }
    }

    /// Вид расписания (рендер — naming юзкейс-слоя).
    pub fn kind(&self) -> &ScheduleKind {
        &self.kind
    }

    /// Настал ли момент файра: `now_ms` против последнего факта `last_run`
    /// (= max(last_fire, anchor) — юзкейс передаёт факт с якорем первой
    /// встречи). `last_run` — epoch ms; None — факта нет: файра нет
    /// (#1517: догон на None — класс масс-файра на потере state, якорит
    /// юзкейс). Исключение — Once: его None должен дожить до момента.
    pub fn is_due(&self, now_ms: u64, last_run: Option<u64>, late_fire_window_ms: u64) -> bool {
        let now = now_ms;
        let last = last_run;
        match &self.kind {
            ScheduleKind::Interval(minutes) => match last {
                None => false,
                Some(ts) => now >= ts.saturating_add(minutes.get() * 60_000),
            },
            ScheduleKind::Daily(at) => {
                // M-модель (параллель Cron-ветке): файр = последняя
                // таргет-минута ≤ now, строго новее факта по jst-минуте
                // (#1517). «Следующие сутки» получаются сами: после файра
                // M растёт до завтрашнего таргета. День — epoch-день в
                // JST-сдвиге (граница года не рвётся).
                let Some(ts) = last else {
                    return false;
                };
                let (mi, hr, _, _, _) = jst_fields(now);
                let now_minute_of_day = hr * 60 + mi;
                let target = at.minute_of_day() as u64;
                let now_day = jst_day_index(now);
                let last_target_minute = if now_minute_of_day as u64 >= target {
                    now_day * 1440 + target
                } else {
                    (now_day - 1) * 1440 + target
                };
                last_target_minute > jst_minute_index(ts)
            }
            ScheduleKind::Once { at, on } => {
                if last.is_some() {
                    return false;
                }
                let (mi, hr, d_now, mo_now, _) = jst_fields(now);
                let now_minute_of_day = hr * 60 + mi;
                d_now == on.day && mo_now == on.month && now_minute_of_day >= at.minute_of_day()
            }
            ScheduleKind::Cron(_) => {
                // Дрейф-иммунный матч: последняя матчащая минута в окне
                // [now − late_fire_window, now] (тик ~3 мин — минута матча
                // между тиками не теряется). Файр = эта минута новее факта —
                // сравнение по jst-минутам, не по raw-эпохе: суб-минутные
                // остатки разных тиков не файрят повтор (Д1, Sentry
                // 05:00→05:06), поздний файр гасит свою минуту (09:00 гасит
                // 08:30).
                let Some(ts) = last else {
                    return false;
                };
                match self.latest_match_minute(now, late_fire_window_ms) {
                    Some(minute) => minute > jst_minute_index(ts),
                    None => false,
                }
            }
        }
    }

    /// Последняя плановая минута ≤ now как jst-индекс минуты: Cron — матч
    /// в окне [now − window, now]; Daily — таргет сегодняшнего/вчерашнего
    /// дня; Once и Interval — None (у Once одна плановая минута — вытеснять
    /// нечего, истечение окна юзкейс видит по метке отложения; у Interval
    /// календарной минуты нет: due считается от факта, удержание ловит
    /// пороговый детект юзкейса). Юзкейс ведёт по индексу
    /// отложенную плановую минуту: её вытеснение следующей минутой при
    /// долгом отложении — потерянный файр, который виден только так
    /// (#2828: окно позднего запуска всегда отдаёт свежайшую минуту,
    /// промежуточные минуты гаснут молча).
    pub fn latest_match_minute(&self, now_ms: u64, window_ms: u64) -> Option<u64> {
        match &self.kind {
            ScheduleKind::Cron(cron) => {
                let horizon = now_ms.saturating_sub(window_ms);
                let mut probe = now_ms;
                while probe >= horizon {
                    if cron.matches_ms(probe) {
                        return Some(jst_minute_index(probe));
                    }
                    probe -= 60_000;
                }
                None
            }
            ScheduleKind::Daily(at) => {
                let (mi, hr, _, _, _) = jst_fields(now_ms);
                let day = jst_day_index(now_ms) * 1440 + at.minute_of_day() as u64;
                if (hr * 60 + mi) >= at.minute_of_day() {
                    Some(day)
                } else {
                    Some(day - 1440)
                }
            }
            ScheduleKind::Once { .. } | ScheduleKind::Interval(_) => None,
        }
    }

    /// Число потерянных плановых минут в [from_idx, to_idx) — минут,
    /// которые ≥ отложенной и < свежайшей (сама свежайшая ещё жива).
    /// Cron — перебор матчей; Daily — дни между таргетами; Once — одна
    /// минута на день; Interval — 0 (календарных минут нет).
    pub fn missed_minutes_between(&self, from_idx: u64, to_idx: u64) -> u64 {
        if to_idx <= from_idx {
            return 0;
        }
        match &self.kind {
            ScheduleKind::Cron(cron) => {
                let mut count = 0;
                let mut idx = from_idx;
                while idx < to_idx {
                    let ms = idx.saturating_mul(60_000).saturating_sub(9 * 3_600_000);
                    if cron.matches_ms(ms) {
                        count += 1;
                    }
                    idx += 1;
                }
                count
            }
            ScheduleKind::Daily(_) => (to_idx - from_idx) / 1440,
            ScheduleKind::Once { .. } | ScheduleKind::Interval(_) => 0,
        }
    }

    /// Следующий момент файра строго после `after_ms` при факте `last_run`.
    /// Once считается напрямую из варианта расписания; остальные виды —
    /// минутный скан через тот же is_due на горизонте 9 суток.
    pub fn next_fire_ms(&self, after_ms: u64, last_run: Option<u64>) -> Option<u64> {
        if let ScheduleKind::Once { at, on } = &self.kind {
            // Прямой расчёт момента вместо минутного скана на 370 суток.
            if last_run.is_some() {
                return None;
            }
            let day_index = ((after_ms / 1000 + 9 * 3600) / 86_400) as i64;
            let (y0, _, _) = civil_from_days(day_index);
            let (day, month) = on.parts();
            for year in y0..=y0 + 4 {
                let days = days_from_civil(year, month as i64, day as i64);
                // Невалидная дата года (29.02 невисокосного) civil не сходится.
                if civil_from_days(days) != (year, month, day) {
                    continue;
                }
                let ms = (days * 86_400 + at.minute_of_day() as i64 * 60 - 9 * 3600) * 1000;
                if ms > after_ms as i64 {
                    return Some(ms as u64);
                }
            }
            return None;
        }
        let cap_days: u64 = 9;
        let start = after_ms / 60_000 * 60_000 + 60_000;
        let end = start.saturating_add(cap_days * 86_400_000);
        let mut t = start;
        while t <= end {
            if self.is_due(t, last_run, 86_400_000) {
                return Some(t);
            }
            t += 60_000;
        }
        None
    }
}

/// Положительный интервал в минутах (>0 — инвариант).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntervalMinutes(u64);

impl IntervalMinutes {
    pub fn new(minutes: u64) -> Option<Self> {
        (minutes > 0).then_some(Self(minutes))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// Время суток JST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JstTime {
    hour: u32,
    minute: u32,
}

impl JstTime {
    pub fn new(hour: u32, minute: u32) -> Option<Self> {
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }

    pub fn minute_of_day(self) -> u32 {
        self.hour * 60 + self.minute
    }
}

/// Дата JST (день.месяц, без года — грамматика `HH:MM DD.MM`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JstDate {
    day: u32,
    month: u32,
}

impl JstDate {
    /// (day, month) для рендера.
    pub fn parts(&self) -> (u32, u32) {
        (self.day, self.month)
    }

    pub fn new(day: u32, month: u32) -> Option<Self> {
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => 29,
            _ => return None,
        };
        ((1..=max_day).contains(&day) && (1..=12).contains(&month)).then_some(Self { day, month })
    }
}

/// cron-expr: пять полей (min hour dom month dow; время JST).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    minute: CronField,
    hour: CronField,
    day_of_month: CronField,
    month: CronField,
    day_of_week: CronField,
}

impl CronSchedule {
    pub fn new(
        minute: CronField,
        hour: CronField,
        day_of_month: CronField,
        month: CronField,
        day_of_week: CronField,
    ) -> Self {
        Self {
            minute,
            hour,
            day_of_month,
            month,
            day_of_week,
        }
    }

    fn matches_ms(&self, ms: u64) -> bool {
        let (mi, hh, da, mo, dw) = jst_fields(ms);
        self.minute.matches(mi)
            && self.hour.matches(hh)
            && self.day_of_month.matches(da)
            && self.month.matches(mo)
            && self.day_of_week.matches(dw)
    }
}

/// Каноническая форма выражения (#2289, #2342): парсер разворачивает
/// диапазоны, списки и шаги `*/n`, `A-B/n` в явные значения (форма `N/n`
/// не принимается), поэтому `0-5` печатается как `0,1,2,3,4,5` — смысл
/// тот же, текст отличается от сырого текста мастера. Пять полей через пробел.
impl fmt::Display for CronSchedule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} {} {} {}",
            self.minute, self.hour, self.day_of_month, self.month, self.day_of_week
        )
    }
}

/// Поле cron-expr: `*` или явный список значений.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CronField {
    Any,
    List(CronValues),
}

impl CronField {
    pub fn list(values: Vec<u32>) -> Self {
        Self::List(CronValues(values))
    }

    fn matches(&self, v: u32) -> bool {
        match self {
            Self::Any => true,
            Self::List(values) => values.contains(v),
        }
    }
}

impl fmt::Display for CronField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Any => write!(f, "*"),
            Self::List(values) => {
                for (i, v) in values.0.iter().enumerate() {
                    if i > 0 {
                        write!(f, ",")?;
                    }
                    write!(f, "{v}")?;
                }
                Ok(())
            }
        }
    }
}

/// Список значений поля cron.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronValues(Vec<u32>);

impl CronValues {
    pub fn new(values: Vec<u32>) -> Self {
        Self(values)
    }

    fn contains(&self, v: u32) -> bool {
        self.0.contains(&v)
    }
}

/// Поля времени JST из epoch ms: (minute, hour, day, month, dow; 0=вс).
pub fn jst_fields(ms: u64) -> (u32, u32, u32, u32, u32) {
    let secs = ms / 1000 + 9 * 3600;
    let dow = ((secs / 86400 + 4) % 7) as u32; // 1970-01-01 = четверг
    let (_y, mo, da) = civil_from_days((secs / 86400) as i64);
    let rem = secs % 86400;
    ((rem / 60 % 60) as u32, (rem / 3600) as u32, da, mo, dow)
}

/// Индекс jst-минуты момента (минуты с эпохи в JST-сдвиге): монотонен
/// по времени, равенство = одна и та же минута JST. Дедуп файров
/// сравнивает эти индексы, не raw-эпоху (#1517 — Д1).
fn jst_minute_index(ms: u64) -> u64 {
    ms.saturating_add(9 * 3_600_000) / 60_000
}

/// Индекс jst-дня момента (дни с эпохи в JST-сдвиге): сравнение
/// «следующих суток» для Daily — календарные поля без года рвут
/// границу года (#1517).
fn jst_day_index(ms: u64) -> u64 {
    ms.saturating_add(9 * 3_600_000) / 86_400_000
}

/// Гражданская дата из дней эпохи (Гаусс; без зависимостей).
/// Обратная к civil_from_days константа: дни от 1970-01-01 для даты (y, m, d).
pub fn days_from_civil(y_in: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y_in - 1 } else { y_in };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {

    const LATE_MS: u64 = 24 * 3_600_000;
    use super::*;

    /// Мс эпохи из UTC-полей.
    fn ms(days_from_epoch: i64, hour: i64, minute: i64) -> u64 {
        ((days_from_epoch * 86400 + hour * 3600 + minute * 60) * 1000) as u64
    }

    /// 2026-11-14 16:30 UTC = 2026-11-15 01:30 JST.
    fn nov14_1630_utc() -> u64 {
        ms(20771, 16, 30)
    }

    #[test]
    fn interval_due_by_elapsed() {
        let s = Schedule::new(ScheduleKind::Interval(IntervalMinutes::new(5).unwrap()));
        let last = ms(20771, 17, 29);
        assert!(
            s.is_due(ms(20771, 18, 0), Some(last), LATE_MS),
            "5 минут истекли"
        );
        assert!(
            !s.is_due(ms(20771, 17, 31), Some(last), LATE_MS),
            "ещё рано"
        );
        // None — нет факта: файра нет (якорь первой встречи пишет юзкейс,
        // #1517: догон на None — класс масс-файра на потере state)
        assert!(
            !s.is_due(nov14_1630_utc(), None, LATE_MS),
            "нет факта — не файрит"
        );
    }

    #[test]
    fn days_from_civil_roundtrips() {
        for (y, m, d) in [(2026, 12, 11), (2024, 2, 29), (1970, 1, 1), (2000, 3, 1)] {
            let days = super::days_from_civil(y, m, d);
            assert_eq!(super::civil_from_days(days), (y, m as u32, d as u32));
        }
        let once = super::Schedule::new(super::ScheduleKind::Once {
            at: super::JstTime::new(9, 0).unwrap(),
            on: super::JstDate::new(29, 2).unwrap(),
        });
        // после 2026-03-01 JST следующий 29.02 — 2028
        let after = (super::days_from_civil(2026, 3, 1) * 86_400_000) as u64;
        let next = once.next_fire_ms(after, None).expect("once next");
        let (y, m, d) = super::civil_from_days(((next / 1000 + 9 * 3600) / 86_400) as i64);
        assert_eq!((y, m, d), (2028, 2, 29));
    }

    #[test]
    fn daily_due_next_day() {
        let s = Schedule::new(ScheduleKind::Daily(JstTime::new(6, 0).unwrap()));
        let last = ms(20771, 21, 0);
        assert!(
            s.is_due(ms(20772, 21, 0), Some(last), LATE_MS),
            "сутки прошли"
        );
        assert!(
            !s.is_due(ms(20772, 18, 0), Some(last), LATE_MS),
            "03:00 JST < 06:00"
        );
    }

    #[test]
    fn once_fires_only_without_run() {
        let s = Schedule::new(ScheduleKind::Once {
            at: JstTime::new(6, 0).unwrap(),
            on: JstDate::new(15, 11).unwrap(),
        });
        assert!(s.is_due(ms(20771, 21, 0), None, LATE_MS), "день настал");
        assert!(
            !s.is_due(ms(20771, 21, 0), Some(1), LATE_MS),
            "уже запускался"
        );
    }

    #[test]
    fn cron_schedule_display_canonical() {
        // #2289: каноническая форма — поля как есть, диапазоны уже
        // развёрнуты парсером в явные значения списка
        let plain = CronSchedule::new(
            CronField::list(vec![30]),
            CronField::list(vec![8]),
            CronField::Any,
            CronField::Any,
            CronField::Any,
        );
        assert_eq!(plain.to_string(), "30 8 * * *");
        let range = CronSchedule::new(
            CronField::list(vec![0, 1, 2, 3, 4, 5]),
            CronField::list(vec![8]),
            CronField::Any,
            CronField::Any,
            CronField::Any,
        );
        assert_eq!(range.to_string(), "0,1,2,3,4,5 8 * * *");
        let list = CronSchedule::new(
            CronField::list(vec![1, 3, 15]),
            CronField::list(vec![8]),
            CronField::Any,
            CronField::Any,
            CronField::Any,
        );
        assert_eq!(list.to_string(), "1,3,15 8 * * *");
        let any = CronSchedule::new(
            CronField::Any,
            CronField::Any,
            CronField::Any,
            CronField::Any,
            CronField::Any,
        );
        assert_eq!(any.to_string(), "* * * * *");
        assert_eq!(CronField::Any.to_string(), "*");
        assert_eq!(CronField::list(vec![1, 3, 15]).to_string(), "1,3,15");
    }

    #[test]
    fn cron_schedule_display_prints_all_fields_in_cron_order() {
        // #2289 (tester): у каждого поля своё различимое значение —
        // перестановка dom/month/dow в рендере не пройдёт незаметно
        // (в каноническом тесте разработчика они все Any).
        let schedule = CronSchedule::new(
            CronField::list(vec![5]),
            CronField::list(vec![4]),
            CronField::list(vec![3]),
            CronField::list(vec![2]),
            CronField::list(vec![1]),
        );
        assert_eq!(schedule.to_string(), "5 4 3 2 1");
    }

    #[test]
    fn cron_expr_window_dedup() {
        let s = Schedule::new(ScheduleKind::Cron(CronSchedule::new(
            CronField::list(vec![30]),
            CronField::list(vec![1]),
            CronField::Any,
            CronField::Any,
            CronField::Any,
        )));
        // тик проскочил матч-минуту: сейчас 01:33 JST, матч был в 01:30 —
        // окно догона файрит (старая семантика «ровно в минуту» теряла его)
        let now = ms(20771, 16, 33);
        let yesterday = now - 24 * 3_600_000;
        // None — нет факта: файра нет (якорь первой встречи — юзкейс, #1517)
        assert!(!s.is_due(now, None, LATE_MS), "нет факта — не файрит");
        assert!(
            s.is_due(now, Some(yesterday), LATE_MS),
            "вчерашний запуск — файрим сегодня"
        );
        assert!(
            !s.is_due(now, Some(ms(20771, 16, 31)), LATE_MS),
            "01:31 JST — после матча"
        );
        assert!(
            !s.is_due(now, Some(ms(20771, 16, 30)), LATE_MS),
            "01:30 JST — сам матч"
        );
        assert!(!s.is_due(ms(20771, 16, 29), Some(yesterday), LATE_MS));
    }

    #[test]
    fn cron_dedup_ignores_subminute_tick_remainders() {
        // R1 (#1517, Д1): дедуп плановой минуты не сравнивает суб-минутные
        // остатки разных тиков. Файр-тик 01:30:10.5 записал last_fire,
        // следующий тик 01:33:27.2 спускается probe'ом до 01:30:27.2 —
        // та же плановая минута, повторного файра нет (факты Sentry
        // 05:00→05:06 и Дример 18.11 06:00→06:04).
        let s = Schedule::new(ScheduleKind::Cron(CronSchedule::new(
            CronField::list(vec![30]),
            CronField::list(vec![1]),
            CronField::Any,
            CronField::Any,
            CronField::Any,
        )));
        let fire = ms(20771, 16, 30) + 10_500; // 01:30:10.500 JST
        let next_tick = ms(20771, 16, 33) + 27_200; // 01:33:27.200 JST
        assert!(
            !s.is_due(next_tick, Some(fire), LATE_MS),
            "та же плановая минута — остатки тиков не файрят"
        );
    }

    #[test]
    fn cron_catchup_last_missed_minute_within_window() {
        // Легальный догон (#1479/UC-05): факт старше пропущенной матч-
        // минуты в окне 24ч — файр ровно её; минута вне окна не файрит.
        let s = Schedule::new(ScheduleKind::Cron(CronSchedule::new(
            CronField::list(vec![30]),
            CronField::list(vec![8]),
            CronField::Any,
            CronField::Any,
            CronField::Any,
        )));
        // now 23.11 05:37 JST, матч 22.11 08:30 JST — 21ч назад, в окне;
        // факт 22.11 22:21 JST (пере-якорение #1479) старше... нет — новее
        // матча: файра нет (Loop-факт постановки)
        let now = ms(20779, 20, 37) + 12_000;
        let reanchored = ms(20779, 13, 21);
        assert!(
            !s.is_due(now, Some(reanchored), LATE_MS),
            "матч старше факта"
        );
        // факт вчера — файрим последнюю пропущенную минуту
        let old_fact = ms(20776, 11, 0); // 19.11 20:00 JST — старше матч-минуты 22.11 08:30
        assert!(
            s.is_due(now, Some(old_fact), LATE_MS),
            "догон последней пропущенной"
        );
        // матч старше факта в пределах окна — нет: файр 23.11 09:00 JST
        // уже покрыл минуту 08:30 этого дня
        let late_fact = ms(20779, 0, 0); // 23.11 09:00 JST
        let far_now = ms(20779, 0, 30); // 23.11 09:30 JST
        assert!(
            !s.is_due(far_now, Some(late_fact), LATE_MS),
            "матч старше факта — нет"
        );
    }

    #[test]
    fn daily_fires_first_minute_of_next_jst_day() {
        // Новая формула Daily (#1517): файр — первая плановая минута
        // СЛЕДУЮЩЕГО jst-дня после факта/якоря. День — epoch-день в JST,
        // не календарные поля: граница года не разрывает «следующие
        // сутки» (наивное (месяц, день) считало бы 1.01 не новее 31.12).
        let s = Schedule::new(ScheduleKind::Daily(JstTime::new(1, 30).unwrap()));
        // факт 31.12 01:30 JST = 30.12 16:30 UTC; now 1.01 01:30 JST =
        // 31.12 16:30 UTC
        let fact = ms(20817, 16, 30);
        let new_year_minute = ms(20818, 16, 30);
        assert!(
            s.is_due(new_year_minute, Some(fact), LATE_MS),
            "1.01 — следующий день после 31.12"
        );
        // якорь того же дня до таргета: файр в таргет этого же дня
        let anchor_morning = ms(20817, 16, 0); // 31.12 01:00 JST
        let target_minute = ms(20817, 16, 30); // 31.12 01:30 JST
        assert!(
            s.is_due(target_minute, Some(anchor_morning), LATE_MS),
            "якорь до таргета — файр в плановую минуту этого дня"
        );
        // в тот же день после факта — тихо (один файр в сутки)
        assert!(
            !s.is_due(ms(20817, 19, 0), Some(fact), LATE_MS),
            "тот же jst-день — повтора нет"
        );
    }

    /// #2828 (ревью): Daily ведёт отложенную минуту так же, как Cron —
    /// таргет ≤ now; пропуски за трое суток считаются по дням.
    #[test]
    fn daily_pending_minute_and_missed_count() {
        let s = Schedule::new(ScheduleKind::Daily(JstTime::new(7, 30).unwrap()));
        // 06:00 JST 15.11: последняя плановая — вчерашняя 07:30.
        let before = s
            .latest_match_minute(ms(20771, 21, 0), LATE_MS)
            .expect("daily pending");
        // 08:00 JST 16.11: сегодняшняя 07:30 — двое суток от before.
        let after = s
            .latest_match_minute(ms(20772, 23, 0), LATE_MS)
            .expect("daily pending");
        assert_eq!(after - before, 2880, "двое суток между таргетами");
        assert_eq!(s.missed_minutes_between(before, after), 2);
        let third = s
            .latest_match_minute(ms(20773, 23, 0), LATE_MS)
            .expect("daily pending");
        assert_eq!(s.missed_minutes_between(before, third), 3);
    }

    /// Once не ведёт отложенную минуту (#2828, ревью раунд 2): одна
    /// плановая минута не вытесняется; истечение её окна юзкейс видит
    /// по метке отложения, а не по индексу минуты.
    #[test]
    fn once_has_no_pending_minute() {
        let s = Schedule::new(ScheduleKind::Once {
            at: JstTime::new(6, 0).unwrap(),
            on: JstDate::new(15, 11).unwrap(),
        });
        assert_eq!(s.latest_match_minute(ms(20771, 21, 5), LATE_MS), None);
        assert_eq!(s.missed_minutes_between(100, 200), 0);
    }

    #[test]
    fn value_types_hold_invariants() {
        assert!(IntervalMinutes::new(0).is_none());
        assert!(JstTime::new(24, 0).is_none());
        assert!(JstTime::new(6, 60).is_none());
        assert!(JstDate::new(31, 4).is_none(), "апрель — 30 дней");
        assert!(JstDate::new(29, 2).is_some(), "февраль — до 29");
        assert!(JstDate::new(1, 13).is_none());
    }
}
