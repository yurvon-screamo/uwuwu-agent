//! Запись мастеров кронов (#3254): create/edit/delete одним путём для
//! REST интерфейса (`ui_crons`) и MCP-тулов управления кронами. Раньше
//! валидация + roundtrip жили только в REST-хендлере, а через MCP мастер
//! нельзя было ни создать, ни поправить. Семантика та же: расписание и
//! fm-поля валидируются до записи, записанное перечитывается тем же
//! парсером (`parse_master`), битый roundtrip откатывает запись.

use crate::crons::{parse_master, parse_schedule_text, CronUseCase};
use std::fmt;
use uwuwu_domain::{AgentSlot, CronMaster};

/// Полная форма мастера для создания (REST шлёт все поля; MCP — как есть).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronMasterWrite {
    pub title: Option<String>,
    pub schedule: String,
    pub project: String,
    pub agent: Option<String>,
    pub body: Option<String>,
}

/// Патч мастера (`cron_edit`): `None` — поле сохраняет значение текущего
/// мастера (включая отсутствие fm-строки агента/тайтла).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CronMasterPatch {
    pub title: Option<String>,
    pub schedule: Option<String>,
    pub project: Option<String>,
    pub agent: Option<String>,
    pub body: Option<String>,
}

#[derive(Debug)]
pub enum CronWriteError {
    InvalidSchedule,
    InvalidName,
    InvalidField,
    AlreadyExists(String),
    NotFound(String),
    RoundtripFailed(String),
    Wiki(String),
}

impl fmt::Display for CronWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSchedule => write!(f, "невалидное расписание"),
            Self::InvalidName => write!(f, "имя крона невалидно"),
            Self::InvalidField => {
                write!(f, "поля не должны содержать переводов строк")
            }
            Self::AlreadyExists(name) => write!(f, "крон «{name}» уже существует"),
            Self::NotFound(name) => write!(f, "крон «{name}» не найден"),
            Self::RoundtripFailed(msg) | Self::Wiki(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CronWriteError {}

type CronWriteResult<T> = Result<T, CronWriteError>;

fn wiki_err(e: crate::error::UsecaseError) -> CronWriteError {
    CronWriteError::Wiki(e.to_string())
}

/// Имя крона: один сегмент слага, без переводов строк (как REST #3254).
fn valid_name(raw: &str) -> CronWriteResult<String> {
    let name = raw.trim_matches('/');
    if name.is_empty() || name.contains('/') || name.contains('\n') || name.contains('\r') {
        return Err(CronWriteError::InvalidName);
    }
    Ok(name.to_string())
}

fn fm_field_ok(v: &str) -> bool {
    !v.contains('\n') && !v.contains('\r')
}

fn non_empty(v: &Option<String>) -> Option<String> {
    v.as_ref().filter(|s| !s.trim().is_empty()).cloned()
}

fn master_slug(name: &str) -> String {
    format!("{}/{name}/README", crate::runtime_values::cron_dir())
}

/// Рендер мастера: fm-строки только у заданных полей (title/agent
/// отсутствуют — прежняя семантика `parse_master`: title = слаг,
/// agent = слот Default).
fn render_master(
    title: &Option<String>,
    schedule: &str,
    project: &str,
    agent: &Option<String>,
    body: &str,
) -> String {
    let mut out = String::from("---\n");
    if let Some(t) = title {
        out += &format!("title: {t}\n");
    }
    out += &format!("schedule: {schedule}\nproject: {project}\n");
    if let Some(a) = agent {
        out += &format!("agent: {a}\n");
    }
    out += &format!("---\n\n{body}");
    out
}

/// Ожидаемые после записи поля — сверка roundtrip с распарсенным мастером.
struct Expected {
    title: Option<String>,
    schedule: String,
    project: String,
    agent: Option<String>,
    body: String,
}

impl CronUseCase {
    fn expected_agent(expected: &Expected) -> String {
        match &expected.agent {
            Some(a) => a.clone(),
            None => "default".to_string(),
        }
    }

    async fn verify_roundtrip(&self, slug: &str, expected: &Expected) -> CronWriteResult<()> {
        let md = match self.wiki.read_doc(slug).await.map_err(wiki_err)? {
            Some(md) => md,
            None => {
                return Err(CronWriteError::RoundtripFailed(
                    "cron roundtrip: мастер не читается после записи".to_string(),
                ))
            }
        };
        let parsed = parse_master(slug, &md);
        let got_agent = parsed.as_ref().map(|m| match &m.agent {
            AgentSlot::Default => "default".to_string(),
            AgentSlot::Role(a) => crate::naming::agent_name(*a).to_string(),
        });
        let ok = matches!(&parsed, Some(m)
            if Some(m.schedule.clone()) == parse_schedule_text(&expected.schedule)
                && m.project == expected.project
                && (expected.title.is_none()
                    || m.title == expected.title.as_deref().unwrap_or_default())
                && got_agent.as_deref() == Some(Self::expected_agent(expected).as_str())
                && m.body.trim() == expected.body.trim());
        if ok {
            Ok(())
        } else {
            Err(CronWriteError::RoundtripFailed(
                "cron roundtrip: записанный мастер не парсится обратно с теми же полями"
                    .to_string(),
            ))
        }
    }

    async fn rollback_create(&self, slug: &str, original: CronWriteError) -> CronWriteError {
        match self.wiki.read_doc_with_sha(slug).await {
            Ok(Some(snap)) => match self
                .wiki
                .delete_doc(slug, &snap.blob_sha, "cron create rollback")
                .await
            {
                Ok(_) => original,
                Err(e) => {
                    CronWriteError::RoundtripFailed(format!("{original}; откат не выполнен: {e}"))
                }
            },
            Ok(None) => original,
            Err(e) => {
                CronWriteError::RoundtripFailed(format!("{original}; откат не выполнен: {e}"))
            }
        }
    }

    /// Создать мастера. Возвращает слаг (`cron/<name>/README`).
    pub async fn create_master(&self, name: &str, w: &CronMasterWrite) -> CronWriteResult<String> {
        let name = valid_name(name)?;
        if parse_schedule_text(&w.schedule).is_none() {
            return Err(CronWriteError::InvalidSchedule);
        }
        if !fm_field_ok(&w.schedule)
            || !fm_field_ok(&w.project)
            || w.title.as_deref().is_some_and(|t| !fm_field_ok(t))
            || w.agent.as_deref().is_some_and(|a| !fm_field_ok(a))
        {
            return Err(CronWriteError::InvalidField);
        }
        let slug = master_slug(&name);
        if self.wiki.read_doc(&slug).await.map_err(wiki_err)?.is_some() {
            return Err(CronWriteError::AlreadyExists(name));
        }
        let title = Some(non_empty(&w.title).unwrap_or_else(|| name.clone()));
        let agent = Some(non_empty(&w.agent).unwrap_or_else(|| "developer".to_string()));
        let body = w.body.clone().unwrap_or_default();
        let doc = render_master(&title, &w.schedule, &w.project, &agent, &body);
        self.wiki
            .write_doc(&slug, &doc, "cron create")
            .await
            .map_err(wiki_err)?;
        let expected = Expected {
            title: title.clone(),
            schedule: w.schedule.clone(),
            project: w.project.clone(),
            agent,
            body,
        };
        if let Err(e) = self.verify_roundtrip(&slug, &expected).await {
            return Err(self.rollback_create(&slug, e).await);
        }
        Ok(slug)
    }

    /// Применить патч к мастеру: отсутствующие поля берутся из текущего
    /// мастера как есть (по fm, не по дефолтам парсера).
    pub async fn edit_master(
        &self,
        name: &str,
        patch: &CronMasterPatch,
    ) -> CronWriteResult<String> {
        let name = valid_name(name)?;
        if let Some(s) = &patch.schedule {
            if parse_schedule_text(s).is_none() {
                return Err(CronWriteError::InvalidSchedule);
            }
        }
        for v in [&patch.title, &patch.schedule, &patch.project, &patch.agent] {
            if v.as_deref().is_some_and(|s| !fm_field_ok(s)) {
                return Err(CronWriteError::InvalidField);
            }
        }
        let slug = master_slug(&name);
        let old_md = match self.wiki.read_doc(&slug).await.map_err(wiki_err)? {
            Some(md) => md,
            None => return Err(CronWriteError::NotFound(name)),
        };
        if parse_master(&slug, &old_md).is_none() {
            return Err(CronWriteError::Wiki(format!(
                "существующий мастер «{name}» не парсится (fm schedule/project) — правка отказана, носитель не тронут"
            )));
        }
        let fm = crate::fm_lite::parse(&old_md);
        let title = non_empty(&patch.title).or_else(|| fm.get("title").cloned());
        let schedule = patch
            .schedule
            .clone()
            .or_else(|| fm.get("schedule").cloned())
            .ok_or(CronWriteError::InvalidSchedule)?;
        let project = patch
            .project
            .clone()
            .or_else(|| fm.get("project").cloned())
            .unwrap_or_default();
        let agent = non_empty(&patch.agent).or_else(|| fm.get("agent").cloned());
        let body = match &patch.body {
            Some(b) => b.clone(),
            None => crate::fm_lite::strip(&old_md).to_string(),
        };
        let doc = render_master(&title, &schedule, &project, &agent, &body);
        self.wiki
            .write_doc(&slug, &doc, "cron edit")
            .await
            .map_err(wiki_err)?;
        let expected = Expected {
            title,
            schedule,
            project,
            agent,
            body,
        };
        if let Err(e) = self.verify_roundtrip(&slug, &expected).await {
            if let Err(rb) = self
                .wiki
                .write_doc(&slug, &old_md, "cron edit rollback")
                .await
            {
                return Err(CronWriteError::RoundtripFailed(format!(
                    "{e}; откат правки не выполнен: {rb}"
                )));
            }
            return Err(e);
        }
        Ok(slug)
    }

    /// Удалить мастера по имени. Возвращает слаг.
    pub async fn delete_master(&self, name: &str) -> CronWriteResult<String> {
        let name = valid_name(name)?;
        let slug = master_slug(&name);
        let snap = match self.wiki.read_doc_with_sha(&slug).await.map_err(wiki_err)? {
            Some(s) => s,
            None => return Err(CronWriteError::NotFound(name)),
        };
        self.wiki
            .delete_doc(&slug, &snap.blob_sha, "cron delete")
            .await
            .map_err(wiki_err)?;
        Ok(slug)
    }

    /// Прочитать мастера по имени (для `cron_get`): `Ok(None)` — нет такого.
    pub async fn master_by_name(&self, name: &str) -> CronWriteResult<Option<CronMaster>> {
        let name = valid_name(name)?;
        let slug = master_slug(&name);
        let md = self.wiki.read_doc(&slug).await.map_err(wiki_err)?;
        Ok(md.as_deref().and_then(|md| parse_master(&slug, md)))
    }
}
