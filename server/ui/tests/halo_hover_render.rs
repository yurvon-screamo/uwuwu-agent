//! Рендер-пин ореола на месте вызова (#2937 ревью Low): курсор
//! над карточкой/кнопкой, анимация насыщается шагами харнеса,
//! профиль зелёного канала через край монотонно убывает наружу без
//! второго пика. Возврат прежних двух перекрывающихся обводок в
//! `cyber_hover` этот тест переворачивает (ступенька наружу растёт
//! к внешнему краю старой широкой полосы).

mod common;

use common::{seed_for_screen, UiTest, DESKTOP};
use egui_kittest::kittest::Queryable;

fn first_rect(ui: &UiTest, needle: &str) -> egui::Rect {
    ui.harness
        .query_all_by_label_contains(needle)
        .next()
        .unwrap_or_else(|| panic!("узел «{needle}» не найден"))
        .rect()
}

fn hover_render(ui: &mut UiTest, at: egui::Pos2) -> image::RgbaImage {
    ui.harness.hover_at(at);
    ui.harness.run_steps(40);
    ui.harness.remove_cursor();
    ui.harness
        .render()
        .unwrap_or_else(|e| panic!("рендер ореола: {e}"))
}

/// Зелёный канал строки y в точках x..=x+n-1.
fn row_greens(img: &image::RgbaImage, y: u32, x: u32, n: u32) -> Vec<u8> {
    (0..n).map(|i| img.get_pixel(x + i, y)[1]).collect()
}

#[test]
fn board_card_halo_profile_decays_outward() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| seed_for_screen(app, "board"));
    ui.harness.run_steps(10);
    ui.settle();
    let title = first_rect(&ui, "Тестовая");
    let img = hover_render(&mut ui, title.center());
    let y = title.center().y as u32;
    // Левый край рамки: пик зелёного в окне перед заголовком.
    let lo = (title.left() - 48.0) as u32;
    let hi = (title.left() - 4.0) as u32;
    let window = row_greens(&img, y, lo, hi - lo + 1);
    let peak_off = window
        .iter()
        .enumerate()
        .max_by_key(|(_, v)| *v)
        .map(|(i, _)| i as u32)
        .expect("окно непусто");
    let frame_x = lo + peak_off;
    // Наружу от рамки: первые шесть шагов строго вниз, все десять —
    // не вверх; максимума в наружном окне, кроме самой рамки, нет.
    let outward: Vec<u8> = (1..=10).map(|d| img.get_pixel(frame_x - d, y)[1]).collect();
    assert!(
        outward.windows(2).take(5).all(|w| w[0] > w[1]),
        "ореол строго убывает наружу: {outward:?}"
    );
    assert!(
        outward.windows(2).all(|w| w[0] >= w[1]),
        "ореол не растёт наружу вторым кольцом: {outward:?}"
    );
    assert!(
        outward.iter().all(|v| *v <= window[peak_off as usize]),
        "рамка — единственный пик: outward {outward:?}, пик {}",
        window[peak_off as usize]
    );
}

#[test]
fn primary_button_glow_profile_decays_outward() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| seed_for_screen(app, "login"));
    ui.settle();
    let btn = ui.rect_contains("Войти");
    let img = hover_render(&mut ui, btn.center());
    let y = btn.center().y as u32;
    let edge = btn.left() as u32;
    // Снаружи слева от кнопки: монотонное убывание к фону.
    let outward: Vec<u8> = (1..=10).map(|d| img.get_pixel(edge - d, y)[1]).collect();
    assert!(
        outward.windows(2).take(5).all(|w| w[0] > w[1]),
        "glow primary строго убывает наружу: {outward:?}"
    );
    assert!(
        outward.windows(2).all(|w| w[0] >= w[1]),
        "glow primary не растёт наружу: {outward:?}"
    );
}
