//! Пин контракта прямого заказа (uwuwu#1896): намерение «это директ»
//! терялось между заказом владельца и заведением строки — дефолт
//! direct:false молча гнал прямой заказ в полный пайп. Подтверждённые
//! потери: tool-project#1802 (30.11, «проведи аудит» → Analys без флага) и
//! saas-project#1894 (03.12, SAAS-заказ → обычная строка; флаг после
//! слов владельца «задачу ток директом создавай под себя» — повторным
//! вызовом). В потере #1894 до модели дошло только описание тулзы
//! (сигнатуру агент отбросил при печати search, path+desc) — поэтому
//! сигнал, цена ошибки и правило переспроса пинятся на описании тулзы,
//! а не только на описании параметра. Носитель один —
//! tool_descriptors(), его рендерят MCP tools/list (api/mcp.rs) и
//! каталог Code Mode. Снос формулировки — тест красный до мержа.
#[test]
fn task_create_direct_contract_pin() {
    let tools = super::tools::tool_descriptors();
    let tc = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "task_create")
        .expect("task_create в списке инструментов");
    // Описание тулзы — единственный текст, дошедший до модели в
    // подтверждённой потере #1894: держим все три части правила.
    let desc = tc["description"].as_str().expect("описание тулзы");
    assert!(
        desc.contains("here and now"),
        "описание тулзы потеряло сигнал распознавания заказа: {desc}"
    );
    assert!(
        desc.contains("full pipeline"),
        "описание тулзы потеряло цену ошибки (молчаливый полный пайп): {desc}"
    );
    assert!(
        desc.contains("ask before create"),
        "описание тулзы потеряло правило переспроса: {desc}"
    );
    // Описание параметра — второй носитель того же правила.
    let direct = tc["inputSchema"]["properties"]["direct"]["description"]
        .as_str()
        .expect("описание параметра direct");
    assert!(
        direct.contains("here and now"),
        "описание direct потеряло сигнал распознавания заказа: {direct}"
    );
    assert!(
        direct.contains("BEFORE create"),
        "описание direct потеряло правило «не уверен — переспроси до create»: {direct}"
    );
    assert!(
        direct.contains("full pipeline"),
        "описание direct потеряло цену ошибки (молчаливый полный пайп): {direct}"
    );
}
