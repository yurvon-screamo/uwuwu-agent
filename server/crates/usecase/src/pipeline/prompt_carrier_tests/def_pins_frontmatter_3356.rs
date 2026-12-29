//! uwuwu#3356: форма фронтматтера дефов агентов. Инцидент 29.12.2026 —
//! пакет правок #3259 заменил закрывающий `---` в `agents/developer.md`
//! пустой строкой: всё тело файла стало YAML-значением заголовка, opencode
//! отбросил определение, и каждая новая сессия разработчика падала с
//! «Agent not found: "developer"». Фразовые пины дефов тела читают, форму
//! заголовка не судят — CI был зелёным на сломанном файле. Этот пин держит
//! форму: закрывающий разделитель стоит до первого заголовка тела, строки
//! заголовка — плоские `key: value`, ключи известны.

use super::agent_doc;

const AGENTS: [&str; 7] = [
    "analyst",
    "code-quality-reviewer",
    "developer",
    "dreamer",
    "plan-reviewer",
    "tester",
    "test-reviewer",
];

#[test]
fn every_agent_def_frontmatter_is_closed_and_flat_3356() {
    for agent in AGENTS {
        let doc = agent_doc(agent);
        let mut lines = doc.lines();
        assert_eq!(
            lines.next(),
            Some("---"),
            "{agent}: файл начинается с `---`"
        );
        let mut fm: Vec<&str> = Vec::new();
        let mut closed = false;
        for line in lines.by_ref() {
            if line == "---" {
                closed = true;
                break;
            }
            fm.push(line);
        }
        assert!(
            closed,
            "{agent}: закрывающий `---` фронтматтера потерян (#3356) — тело ушло в YAML-заголовок, \
             opencode отбрасывает агента с «Agent not found»"
        );
        assert!(!fm.is_empty(), "{agent}: пустой фронтматтер");
        // Строки заголовка: плоские `key: value` либо свёрнутый блок YAML
        // (`>-` / `|`) с продолжениями по отступу — легитимная многострочная
        // description. Ключ без значения вне блока и не-`key: value` строка
        // — тело файла в заголовке (потеря `---`, #3356).
        let mut in_block = false;
        for line in &fm {
            if line.starts_with([' ', '\t']) {
                assert!(
                    in_block,
                    "{agent}: строка с отступом вне блока YAML в фронтматтере: {line:?} (#3356)"
                );
                continue;
            }
            in_block = false;
            let Some((key, value)) = line.split_once(':') else {
                panic!("{agent}: строка фронтматтера не `key: value`: {line:?}")
            };
            assert!(
                matches!(
                    key,
                    "description" | "mode" | "color" | "temperature" | "top_p" | "model"
                ),
                "{agent}: неизвестный ключ фронтматтера {key:?} — тело файла в заголовке? (#3356)"
            );
            let value = value.trim();
            if matches!(value, ">-" | ">" | "|" | "|-") {
                in_block = true;
            } else {
                assert!(
                    !value.is_empty(),
                    "{agent}: пустое значение у ключа {key:?}"
                );
            }
        }
        assert!(
            fm.iter().any(|l| l.starts_with("description:")),
            "{agent}: нет description"
        );
        assert!(
            fm.iter().any(|l| l.starts_with("mode:")),
            "{agent}: нет mode"
        );
    }
}
