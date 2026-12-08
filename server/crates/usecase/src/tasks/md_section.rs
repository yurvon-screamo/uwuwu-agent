//! Секционная хирургия markdown: replace_md_section + body_hash —
//! серверный write-path больших тел задач (#1152). Порт легаси cli
//! (body_sections + md_heading, git ba82ec9^) с осознанной модификацией:
//! ATX-префикс запроса пинит уровень секции («### X» — h3, bare/«## X» —
//! дефолт h2) вместо легаси-среза префикса. Легаси-срез давал неявный
//! матч уровня — отвергнутая в ADR-048 альтернатива; пин сохраняет
//! намерение ADR-048 (матч никогда не неявный) и открывает h3-секции
//! (первый потребитель — H3-нутро «Отчёта инженера», кейс #1046).

/// Уровень ATX-заголовка в начале строки: от одного до шести `#`, за ними
/// пробел, таб, перевод строки или конец строки; `#bug` заголовком не считается.
/// Общий предикат для секционной хирургии и append-разделителя вики — один
/// источник истины о том, что такое заголовок.
pub fn atx_heading_level(line: &str) -> Option<usize> {
    let level = line.chars().take_while(|&c| c == '#').count();
    ((1..=6).contains(&level)
        && matches!(
            line.as_bytes().get(level),
            Some(b' ' | b'\t' | b'\r' | b'\n') | None
        ))
    .then_some(level)
}

/// (уровень, нормализованный текст) заголовка markdown в строке; None —
/// не заголовок. Матч секций строже общего предиката: нужен пробел и непустой
/// текст. Нормализация (схлопывание пробелов, срез хвостового `^block-id`)
/// делает матч устойчивым к двойным пробелам и идентификаторам блоков;
/// записанная строка при этом хранится байт-в-байт на стороне вызывающего.
pub(crate) fn heading_of(line: &str) -> Option<(usize, String)> {
    let level = atx_heading_level(line)?;
    if !line[level..].starts_with(' ') {
        return None;
    }
    let text = normalize_heading_text(&line[level..]);
    if text.is_empty() {
        return None;
    }
    Some((level, text))
}

/// Нормализация текста заголовка/аргумента для матча: пробелы схлопнуты,
/// хвостовой `^block-id` срезан.
pub(crate) fn normalize_heading_text(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    match collapsed.rsplit_once(" ^") {
        Some((text, suffix)) if is_block_id(suffix) => text.to_string(),
        _ => collapsed,
    }
}

/// Суффикс block-id SiYuan: непустой ASCII (буквы, цифры, дефисы).
fn is_block_id(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Запрос секции → (пин уровня, текст): «### X» → (3, «X»), bare/«## X» →
/// (2, «X»), «# X» → (1, «X»). Валидный ATX-префикс пинит уровень,
/// прочий ввод матчится как h2 (легаси срезал префикс — см. шапку модуля).
pub(crate) fn normalize_heading_query(raw: &str) -> (usize, String) {
    let trimmed = raw.trim();
    let level = trimmed.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
        let text = normalize_heading_text(&trimmed[level..]);
        if !text.is_empty() {
            return (level, text);
        }
    }
    (2, normalize_heading_text(trimmed))
}

/// Строка переключает состояние кодового фенса (открывает/закрывает ```).
pub(crate) fn toggles_fence(line: &str) -> bool {
    line.trim_start().starts_with("```")
}

/// (1-based номер строки, байт-точная строка) переключателя, открывшего
/// незакрытый кодовый фенс в контенте; None — фенсы парны. Счёт тем же
/// предикатом `toggles_fence`, что и скан секций: нечётное число
/// переключателей оставляет последний фенс открытым, и все заголовки ниже
/// становятся недоступными для секционной записи (#2156). Скопированный
/// хвост комментов в тело не попадает (write.rs: strip_comments_tail) — его
/// фенсы не должны давать отказ по чужой причине (ревью #2156 Low); маркер
/// внутри фенса — часть контента, не хвост.
pub(crate) fn unclosed_fence_line(content: &str) -> Option<(usize, &str)> {
    let lines: Vec<&str> = content.lines().collect();
    let mut open = None;
    for (index, &line) in lines.iter().enumerate() {
        // тот же предикат, что и у среза ленты (ревью #2156 Low): маркер
        // без записей в тело не срежется — фенс ниже подлежит гарду
        if super::write::comments_tail_starts_at(&lines, index, open.is_some()) {
            break;
        }
        if toggles_fence(line) {
            open = if open.is_some() {
                None
            } else {
                Some((index + 1, line))
            };
        }
    }
    open
}

/// Тёзка искомого заголовка внутри незакрытого фенса тела: байт-точная
/// строка, её уровень и строка открытия фенса (ревью #2156 Common — уровень
/// запроса не определяет, доступна ли секция).
struct FencedMatch<'a> {
    line: &'a str,
    level: usize,
    fence_line: usize,
    fence_text: &'a str,
}

/// Исход секционной замены.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionEdit {
    /// Секция заменена; одноимённые дубли на уровне пина сняты (хилинг);
    /// `old_content_len` — байт-объём всего снятого контента: первая
    /// найденная секция до границы + её дубли на уровне пина (объём,
    /// уходящий с носителя; пустые строки по нулям) — мера гарда
    /// радикального сжатия и честных длин квитанции (#1409, #1572):
    /// дубли входят в меру, иначе числа гарда противоречили дельте тела.
    Replaced {
        duplicates_removed: usize,
        old_content_len: usize,
    },
    /// Секции не было (пин h2) — добавлена в конец.
    Appended,
}

/// Снять ведущие копии заголовка секции с начала `content`: агент штатно
/// копирует блок из `task_get` вместе со строкой заголовка, а контракт
/// секционного пути — контент без заголовка. Копии того же уровня и
/// нормализованного текста снимаются до записи (счётчик — в квитанции).
/// Ведущий заголовок с тем же именем, но другим уровнем, — Err: это
/// переименование секции, которое делается только полной заменой тела.
/// Другие ведущие заголовки, включая подзаголовки глубже пина, не являются
/// переименованием — их решает гард #2166. Ввод, в котором после снятия
/// копий не осталось контента, — Err: пустой ввод — осознанная очистка,
/// неполный срез из `task_get` не должен стирать секцию. Возвращает
/// (эффективный контент, число снятых копий).
pub fn strip_leading_section_heading<'a>(
    content: &'a str,
    section: &str,
) -> Result<(&'a str, usize), String> {
    let (pin, want) = normalize_heading_query(section);
    strip_leading_headings(content, section, pin, &want)
}

fn strip_leading_headings<'a>(
    content: &'a str,
    section: &str,
    pin: usize,
    want: &str,
) -> Result<(&'a str, usize), String> {
    let mut rest = content.trim();
    let mut stripped = 0usize;
    while let Some(line) = rest.lines().next() {
        match heading_of(line) {
            Some((level, text)) if level == pin && text == want => {
                stripped += 1;
                rest = match rest.find('\n') {
                    Some(i) => rest[i + 1..].trim_start(),
                    None => "",
                };
            }
            Some((level, text)) if text == want => {
                return Err(format!(
                    "content starts with the section name «{text}» at h{level} while section \
                     «{section}» is pinned at h{pin} — renaming a section through the section \
                     write path is not supported; use a full task_body to rename"
                ));
            }
            // Чужое имя и подзаголовок глубже пина — не переименование:
            // гард #2166 решает, можно ли оставить такой заголовок.
            _ => break,
        }
    }
    if stripped > 0 && rest.is_empty() {
        return Err(format!(
            "content of section «{section}» is only the leading heading copy — stripping it would \
             clear the section; pass content: \"\" to clear deliberately, or send the full section content"
        ));
    }
    Ok((rest.trim(), stripped))
}

/// Секционная замена: ведущие копии заголовка снимаются из `content` до
/// записи (`strip_leading_section_heading`) — в том числе до гарда #2166,
/// который иначе отклонил бы их как чужой заголовок уровня пина;
/// остальные гарды и сборка блока — в `replace_md_section_prepared`.
pub fn replace_md_section(
    md: &str,
    section: &str,
    content: &str,
) -> Result<(String, SectionEdit), String> {
    let (content, _) = strip_leading_section_heading(content, section)?;
    replace_md_section_prepared(md, section, content)
}

/// Секционная замена подготовленным контентом: ведущие копии заголовка
/// уже сняты вызывающим, который знает их счётчик для квитанции. Матч на
/// уровне пина с фенс-трекингом; заголовок пишется байт-в-байт (двойные
/// пробелы, `^block-id` живы), матч по нормализованному тексту; одноимённые
/// дубли на уровне пина удаляются вместе с контентом (счётчик — в
/// SectionEdit); пустой content очищает секцию (заголовок жив); пустая
/// строка перед следующим заголовком восстанавливается; тёзка в фенсе —
/// не заголовок (гард молчит); при живом матче тёзка чужого уровня
/// игнорируется. Граница секции уровня L — следующий заголовок уровня ≤ L
/// вне кодового фенса (gherkin-фенсы bug-шаблонов несут строки «# …» —
/// фенс-трекинг обязателен). ATX-заголовок уровня ≤ пина вне фенса
/// отклоняется до сборки блока (#2166); подзаголовки глубже пина и строки
/// в фенсах проходят. Контент с непарным фенсом отклоняется до записи
/// (#2156): иначе последующие заголовки тела стали бы недоступны. Тёзка
/// искомого заголовка любого уровня внутри незакрытого фенса тела — отдельный
/// отказ с рецептом закрыть фенс, а не менять уровень/имя; тело, оканчивающееся
/// внутри незакрытого фенса, не принимает append — секция легла бы в фенс.
/// Секции на пине нет + тёзка на другом уровне → Err (твин-гард: уровень,
/// байт-точная строка, рецепт); для пина h2 без тёзки — append в конец
/// чистым `## {want}`, для прочих пинов — Err (append только h2); запрос
/// очистки отсутствующей секции (пустой content + секции нет) → Err —
/// append создал бы пустую секцию.
pub fn replace_md_section_prepared(
    md: &str,
    section: &str,
    content: &str,
) -> Result<(String, SectionEdit), String> {
    let (pin, want) = normalize_heading_query(section);
    reject_section_level_heading(content, section, pin)?;
    // Гард парности (#2156) идёт после снятия ведущей копии и гарда #2166:
    // контент уже эффективный, исчезнувшие копии не должны ломать фенсы.
    // Непарный контент делает заголовки ниже недоступными — отказ до записи
    // (append и замена идут одним путём); авто-закрытия нет (ADR-065).
    if let Some((fence_line, fence_text)) = unclosed_fence_line(content) {
        return Err(format!(
            "section «{section}» content has an unclosed code fence opened at content line \
             {fence_line} («{fence_text}») — headings below would become unaddressable by \
             task_body_section; close the fence (pair every ```), or edit with a full task_body; \
             nothing was written"
        ));
    }
    let mut scan = SectionScan {
        want: &want,
        pin,
        content,
        out: String::new(),
        fenced: false,
        fence_open: None,
        fenced_heading: None,
        dropping: false, // контент секции/дубля до границы не копируется
        replaced: false,
        duplicates_removed: 0usize,
        old_content_len: 0usize,
        measuring: false,
        twin: None,
    };
    for (index, line) in md.lines().enumerate() {
        scan.step(line, index + 1);
    }
    if scan.replaced {
        return Ok((
            scan.out,
            SectionEdit::Replaced {
                duplicates_removed: scan.duplicates_removed,
                old_content_len: scan.old_content_len,
            },
        ));
    }
    // Третья причина «not found» (#2156): искомый заголовок в теле есть, но
    // лежит внутри незакрытого фенса — скан не считает его заголовком, и
    // прежний отказ уводил лечить уровень/имя. Называем строку открытия и
    // рецепт закрыть фенс (ADR-065: отказ с рецептом вместо тихой правки).
    if let Some(FencedMatch {
        line: heading_line,
        level: heading_level,
        fence_line,
        fence_text,
    }) = scan.fenced_heading
    {
        return Err(format!(
            "section «{section}» at h{pin} not found — the heading «{heading_line}» at \
             h{heading_level} is inside an unclosed code fence opened at body line {fence_line} \
             («{fence_text}»); headings inside a fence are not addressable. Close the fence via a \
             section write carrying ## sections, or edit with a full task_body — don't change the \
             level/name; nothing was written"
        ));
    }
    if let Some((level, twin_line)) = scan.twin {
        return Err(twin_rejection(section, pin, level, twin_line, &want));
    }
    // Звено того же класса (#2156, ревью Common): тело оканчивается внутри
    // незакрытого фенса — append писал бы новую секцию внутрь фенса и
    // рапортовал бы «Appended» о недоступной секции. Отказ до записи.
    if let Some((fence_line, fence_text)) = scan.fence_open {
        return Err(format!(
            "section «{section}» not found — the body ends inside an unclosed code fence opened \
             at body line {fence_line} («{fence_text}»); an appended section would land inside it \
             and stay unaddressable. Close the fence via a section write carrying ## sections, or \
             edit with a full task_body; nothing was written"
        ));
    }
    if pin != 2 {
        return Err(format!(
            "section «{section}» at h{pin} not found — append is for h2 only; \
             check the level/name or edit with a full task_body"
        ));
    }
    if content.trim().is_empty() {
        // очистка отсутствующей секции создала бы пустую «## X» в хвосте —
        // исход неожидаем (находка дельта-ревью #1152): громкий отказ
        return Err(format!(
            "section «{section}» not found — nothing to clear; \
             check the section name or pass content"
        ));
    }
    // append: секции не было — заголовок пишется нормализованным (байт-запрос
    // исходной строки не нужен: строки секции в теле нет)
    let mut out = scan.out;
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&format!("## {want}\n"));
    if !content.trim().is_empty() {
        out.push_str(content.trim());
        out.push('\n');
    }
    Ok((out, SectionEdit::Appended))
}

/// Объём контента секции в байтах (масштаб для честных длин отказа
/// «content не передан», #1572): None — матчабельной секции на пине нет
/// (отсутствующая, твин, не-h2 пин — для текста отказа этого достаточно).
pub(crate) fn section_content_len(md: &str, section: &str) -> Option<usize> {
    match replace_md_section(md, section, "") {
        Ok((
            _,
            SectionEdit::Replaced {
                old_content_len, ..
            },
        )) => Some(old_content_len),
        _ => None,
    }
}

/// Единая мера объёма контента — байты строк без переводов строк, пустые
/// строки по нулям: «было» (мера SectionScan) и «стало» (квитанция и пол
/// гарда) одной меры, числа сопоставимы (ревью #1572 Low).
pub(crate) fn section_content_metric(s: &str) -> usize {
    s.trim().lines().map(|l| l.len()).sum()
}

/// Твин-гард: громкий отказ с уровнем тёзки, байт-точной строкой (первой
/// по порядку — детерминизм) и рецептом обхода; записи нет.
fn twin_rejection(
    section: &str,
    pin: usize,
    twin_level: usize,
    twin_line: &str,
    want: &str,
) -> String {
    let pin_hint = format!("{} {}", "#".repeat(twin_level), want);
    format!(
        "section «{section}» at h{pin} not found, but a namesake exists at h{twin_level}: \
         «{twin_line}»; request it pinned `{pin_hint}` / edit through the containing ## section / \
         full task_body"
    )
}

/// Один шаг прохода по строке: строки секции/дубля до границы не
/// копируются; объём снятых строк (первая секция + её дубли) копится в
/// old_content_len (мера гарда сжатия, #1572); тёзка чужого уровня
/// собирается в тот же проход (гард стреляет только если матча не было;
/// первая по порядку — детерминизм). Строка открытия фенса и заголовок
/// пина внутри него запоминаются для третьей причины «not found» (#2156):
/// закрытый фенс сбрасывает запись — его содержимое по-прежнему контент.
struct SectionScan<'a> {
    want: &'a str,
    pin: usize,
    content: &'a str,
    out: String,
    fenced: bool,
    /// (1-based номер, байт-точная строка) открытия текущего фенса — None,
    /// когда его нет или он закрыт; служит и гарду append на EOF.
    fence_open: Option<(usize, &'a str)>,
    /// Тёзка внутри ещё незакрытого фенса (любой уровень, не только пин);
    /// сбрасывается при закрытии фенса.
    fenced_heading: Option<FencedMatch<'a>>,
    dropping: bool,
    replaced: bool,
    duplicates_removed: usize,
    /// байт-объём снятых строк: первая секция до границы + её дубли;
    /// пустые строки по нулям, '\n' не считается — мера контента.
    old_content_len: usize,
    /// копление меры открыто: от первой найденной секции до её границы.
    measuring: bool,
    twin: Option<(usize, &'a str)>,
}

impl<'a> SectionScan<'a> {
    fn copy(&mut self, line: &str) {
        self.out.push_str(line);
        self.out.push('\n');
    }

    /// Строка внутри секции/дубля: не копируется; мера первой найденной
    /// секции копится до границы.
    fn drop_or_copy(&mut self, line: &str) {
        if !self.dropping {
            self.copy(line);
            return;
        }
        if self.measuring {
            self.old_content_len += line.len();
        }
    }

    /// Запомнить тёзку внутри незакрытого фенса (первую по порядку). Уровень
    /// запроса не определяет доступность: тёзка любого уровня — та же причина
    /// отказа (ревью #2156 Common).
    fn remember_fenced_heading(&mut self, line: &'a str) {
        if self.fenced_heading.is_some() {
            return;
        }
        let Some((level, text)) = heading_of(line) else {
            return;
        };
        if text != self.want {
            return;
        }
        let Some((fence_line, fence_text)) = self.fence_open else {
            return;
        };
        self.fenced_heading = Some(FencedMatch {
            line,
            level,
            fence_line,
            fence_text,
        });
    }

    fn step(&mut self, line: &'a str, line_no: usize) {
        if toggles_fence(line) {
            self.fenced = !self.fenced;
            if self.fenced {
                self.fence_open = Some((line_no, line));
            } else {
                // фенс закрыт: его содержимое — контент, не адресуемый
                // заголовок; запись о попавшем внутрь заголовке снимается
                self.fence_open = None;
                self.fenced_heading = None;
            }
            self.drop_or_copy(line);
            return;
        }
        if self.fenced {
            self.remember_fenced_heading(line);
            self.drop_or_copy(line);
            return;
        }
        let Some((level, text)) = heading_of(line) else {
            self.drop_or_copy(line);
            return;
        };
        if level == self.pin && text == self.want {
            if self.replaced {
                self.duplicates_removed += 1;
                // контент дубля тоже стирается — мера снятого копится
                // дальше (симметрия с дельтой тела: иначе телесное плечо
                // гарда сжатия стреляло бы с «ровными» числами секции,
                // ревью #1572 Low)
                self.measuring = true;
            } else {
                push_heading_block(&mut self.out, line, self.content);
                self.replaced = true;
                self.measuring = true;
                self.old_content_len = 0;
            }
            self.dropping = true;
            return;
        }
        if text == self.want && self.twin.is_none() {
            self.twin = Some((level, line));
        }
        if level <= self.pin {
            self.dropping = false;
            self.measuring = false;
            push_blank_line(&mut self.out);
            self.copy(line);
            return;
        }
        self.drop_or_copy(line);
    }
}

/// Блок секции: заголовок исходной строкой + новый контент (пустой — очистка).
fn push_heading_block(out: &mut String, heading_line: &str, content: &str) {
    push_blank_line(out);
    out.push_str(heading_line);
    out.push('\n');
    if !content.trim().is_empty() {
        out.push_str(content.trim());
        out.push('\n');
    }
}

/// Content секции не несёт заголовков её уровня или выше: такая строка
/// стала бы настоящим заголовком тела и задвоила соседнюю секцию под
/// Ok-квитанцией (#2166). Фенс-трекинг тот же, что у сканера тела:
/// `# …` внутри gherkin-фенса и подзаголовки глубже пина — легальная
/// внутренняя разметка секции. Отказ до сборки блока, тело не тронуто.
fn reject_section_level_heading(content: &str, section: &str, pin: usize) -> Result<(), String> {
    let mut fenced = false;
    for line in content.lines() {
        if toggles_fence(line) {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if let Some((level, _)) = heading_of(line) {
            if level <= pin {
                return Err(format!(
                    "content of section «{section}» contains a foreign heading «{line}» at h{level} \
                     (section pin h{pin}); cut the slice up to the nearest heading at level ≤ h{pin}; \
                     the neighbouring section is a separate call or a full task_body"
                ));
            }
        }
    }
    Ok(())
}

/// Пустая строка между блоками: не в начале вывода и не задвоенная.
fn push_blank_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
}

/// FNV-1a 64-bit hex тела issue как записано в GitHub: токен свежести
/// секционной правки (base_hash), не криптография — зависимость не
/// заводится. fm-обработка на границе (стрип) применяется к контенту при
/// записи и на хэш не влияет: после записи хэш считается ровно по тому,
/// что вернул и подтвердил PATCH (replace_body сверяет ответ с отправленным).
pub fn body_hash(body: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in body.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}
