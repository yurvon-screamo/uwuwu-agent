//! Шкала макета «uwuwu Precision Dark»: отступы, радиусы, кегли,
//! контрольная высота и скролл. Числа — логические точки эталонных
//! макетов Stitch (`design/tailwind.config.js`, шкалы DESIGN.md
//! v2.4.0). Экраны берут ступени отсюда и не пишут сырых литералов в
//! `add_space`, `Margin`, `CornerRadius` и кеглях — пин
//! `tests/design_tokens.rs`.
//!
//! Лестница — закрытый набор значений, которые реально встречаются в
//! эталонах: новая ступень добавляется здесь осознанно, а не литералом
//! на экране. Значение вне лестницы (дробный кегль, оптическая подгонка)
//! — поименованная константа роли у места применения.

/// Отступы на единице 4px (`unit` конфига): четверти шага до 4, далее
/// половины. Именованные ступени space-xs/sm/md/lg/xl — это [`SPACE_4`],
/// [`SPACE_8`], [`SPACE_16`], [`SPACE_24`], [`SPACE_32`]; половинные
/// (6, 10, 12, 14, 18, 28) — зазоры эталонов (`gap-1.5`, `gap-2.5`,
/// `gap-3`, `gap-3.5`, `gap-4.5`, `gap-7`); 1, 3 и 5 — набивка тегов и
/// плотных строк (`py-px`, `py-[3px]`, `py-[5px]`).
pub const SPACE_1: f32 = 1.0;
pub const SPACE_2: f32 = 2.0;
pub const SPACE_3: f32 = 3.0;
pub const SPACE_4: f32 = 4.0;
pub const SPACE_5: f32 = 5.0;
pub const SPACE_6: f32 = 6.0;
pub const SPACE_8: f32 = 8.0;
pub const SPACE_10: f32 = 10.0;
pub const SPACE_12: f32 = 12.0;
pub const SPACE_14: f32 = 14.0;
pub const SPACE_16: f32 = 16.0;
pub const SPACE_18: f32 = 18.0;
pub const SPACE_24: f32 = 24.0;
pub const SPACE_28: f32 = 28.0;
pub const SPACE_32: f32 = 32.0;

/// Симметричные внутренние поля из ступеней шкалы ([`egui::Margin`]
/// считает целыми точками).
pub fn inset(x: f32, y: f32) -> egui::Margin {
    egui::Margin::symmetric(x as i8, y as i8)
}

/// Одинаковые поля со всех сторон из ступени шкалы.
pub fn inset_all(v: f32) -> egui::Margin {
    egui::Margin::same(v as i8)
}

/// Радиусы макета (DESIGN.md v2.4.0, #2551 S1): теги и поля — 3px
/// (`rounded-sm`), контейнеры, кнопки и окна модалок — 4px
/// (`rounded`; DESIGN.md: «модалки» в единой 3–4px геометрии, класс
/// окна эталона — `rounded`). `rounded-full` разрешён только орбам
/// фона и точкам-индикаторам; пилюли — прямоугольные теги.
pub const RADIUS_TAG: u8 = 3;
pub const RADIUS_CONTAINER: u8 = 4;
pub const RADIUS_MODAL: u8 = 4;
/// Волосок: скругление штрихов глифов и рельса активной строки 2px.
pub const RADIUS_HAIR: u8 = 1;
/// Метка: рельс активной строки 5px и контур календаря на сетке 24.
pub const RADIUS_MARK: u8 = 2;

/// Кегли макета — целые точки, встречающиеся в эталонах. Шкала конфига
/// (fontSize): label-md 11, body-sm 12, label-lg 13, body-md 14,
/// body-lg/headline-sm 15, base 16, headline-md 18, xl 20, headline-lg
/// 24; ступени 17, 19, 22 и 28 — точечные подгонки экранов.
pub const TEXT_11: f32 = 11.0;
pub const TEXT_12: f32 = 12.0;
pub const TEXT_13: f32 = 13.0;
pub const TEXT_14: f32 = 14.0;
pub const TEXT_15: f32 = 15.0;
pub const TEXT_16: f32 = 16.0;
pub const TEXT_17: f32 = 17.0;
pub const TEXT_18: f32 = 18.0;
pub const TEXT_19: f32 = 19.0;
pub const TEXT_20: f32 = 20.0;
pub const TEXT_22: f32 = 22.0;
pub const TEXT_24: f32 = 24.0;
pub const TEXT_28: f32 = 28.0;

/// Высота контролов макета (~34pt полей, комбо и кнопок, DESIGN.md).
pub const CONTROL_H: f32 = 34.0;
/// Высокий контрол эталона входа: py-2.5 (10×2) + text-body-md
/// 14×1.5 = 41pt (поле пароля и кнопка «Войти», #2654 S2).
pub const CONTROL_H_LG: f32 = 41.0;

/// Толщина полосы скролла — одна на все экраны.
pub const SCROLL_BAR_WIDTH: f32 = 6.0;
