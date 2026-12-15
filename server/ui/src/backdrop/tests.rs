//! Тесты атмосферы (#2441): бюджет NFT-1, профили орб и хвостов
//! без GPU. Вынесено из backdrop.rs под размерный канон 200 строк.

use super::*;

/// NFT-1 + профили: вершины/овердроу/монотонность без GPU (#2441).
#[test]
fn orb_budget_and_disc_profile() {
    let viewports = [
        (1440.0, 900.0),
        (461.0, 998.0),
        (300.0, 700.0),
        (380.0, 800.0),
        (700.0, 900.0),
        (1200.0, 900.0),
        (2560.0, 1440.0),
    ];
    for (w, h) in viewports {
        let (mut vertices, mut area) = (0usize, 0.0f32);
        for (_, _, radius, stops, glass) in orb_specs(w, h) {
            let (step, segs) = if glass {
                (GLASS_RING_STEP, GLASS_SEGMENTS)
            } else {
                (RING_STEP, SEGMENTS)
            };
            vertices += orb_mesh(Pos2::ZERO, radius, &stops, step, segs)
                .vertices
                .len();
            area += std::f32::consts::PI * radius * radius;
        }
        assert!(vertices <= 6000, "{w}x{h}: {vertices} вершин");
        assert!(area <= 4.0 * w * h, "{w}x{h}: овердроу");
    }
    let stops = data::disc_stops(theme::MINT);
    let alphas: Vec<u8> = (0..=20)
        .map(|i| stop_color(&stops, i as f32 / 20.0).a())
        .collect();
    assert!(alphas.windows(2).all(|p| p[0] >= p[1]), "{alphas:?}");
    assert_eq!(*alphas.last().unwrap(), 0);
    // Пик диска у центра — стоп эталона 26 байт (10%): приглушение
    // диска ловится здесь, а не только снимковым контуром (#2441).
    // #2654 S1: сигма шире (0.15) сняла плато до 0.55 — профиль
    // теперь гладкий спад, на половине радиуса ~17–24 байта.
    assert!(
        (17..=24).contains(&alphas[10]),
        "спад диска на 0.5 радиуса вне диапазона: {alphas:?}"
    );
    // Стеклянные: альфа после пика не растёт — класс колец ревью (#2441).
    for (i, (_, _, _, stops, glass)) in orb_specs(1440.0, 900.0).iter().enumerate() {
        if !glass {
            continue;
        }
        let prof: Vec<u8> = (0..=100)
            .map(|k| stop_color(stops, k as f32 / 100.0).a())
            .collect();
        let peak = prof
            .iter()
            .position(|&a| a == *prof.iter().max().unwrap())
            .unwrap();
        // После пика альфа не растёт — кроме поименованного окна
        // обода (#2654 S1): inset-тень эталона даёт подъём у кромки
        // сферы (доли 0.55–0.72 меша), пик обода ниже пика градиента.
        let rim_ok = prof[peak..]
            .windows(2)
            .enumerate()
            .all(|(k, w)| w[0] >= w[1] || (0.55..=0.72).contains(&((peak + k) as f32 / 100.0)));
        assert!(
            rim_ok,
            "орб {i}: альфа после пика растёт вне окна обода: {:?}",
            &prof[peak..peak + 8]
        );
        assert_eq!(*prof.last().unwrap(), 0, "орб {i}: хвост не гаснет");
    }
}

/// Хвост стеклянного орба стартует с альфы предпоследнего стопа
/// градиента и гаснет монотонно (#2441, ревью результата).
#[test]
fn glass_tail_starts_at_prev_stop_alpha_and_fades() {
    for (i, (_, _, _, stops, glass)) in orb_specs(1440.0, 900.0).iter().enumerate() {
        if !glass {
            continue;
        }
        // Arrange: стык градиента и хвоста — предпоследний стоп меша.
        let (join_frac, join_alpha) = stops[stops.len() - 2];
        // Точная величина стыка: альфа предпоследнего стопа
        // CSS-градиента (8/9/7) плюс EDGE_BOOST кромки (#2654 S1,
        // inset-тень эталона) — стык 14/15/13 байт.
        let expected_join = [14, 15, 13][i - 3];
        assert_eq!(
            join_alpha.a(),
            expected_join,
            "орб {i}: стык хвоста не равен предпоследнему стопу эталона"
        );
        let at = |f: f32| stop_color(stops, f).a() as i16;
        // Act + Assert: на стыке альфа профиля равна альфе стопа
        // (сглаживание гаусса — допуск), далее только спад к нулю.
        let start = at(join_frac);
        assert!(
            (start - join_alpha.a() as i16).abs() <= 3,
            "орб {i}: старт хвоста {start}, стоп {}",
            join_alpha.a()
        );
        let (mut prev, mut f) = (start, join_frac);
        while f < 1.0 {
            f = (f + 0.02).min(1.0);
            let a = at(f);
            assert!(a <= prev, "орб {i}: хвост растёт на {f}: {prev}->{a}");
            prev = a;
        }
        assert_eq!(prev, 0, "орб {i}: хвост не гаснет к краю меша");
    }
}

/// Радиус масштабируется по большей стороне, стеклянный пол 64pt
/// держит крошечный вьюпорт от схлопывания орб (#2441).
#[test]
fn orb_radius_scales_and_glass_floor_holds() {
    // Arrange + Act + Assert: на 120x120 масштаб 120/1280, пол
    // срабатывает для всех стеклянных (радиус 64 * хвост 1.4).
    for (_, _, radius, _, glass) in orb_specs(120.0, 120.0) {
        if glass {
            assert!((radius - 64.0 * 1.4).abs() < 0.01, "пол радиуса: {radius}");
        }
    }
    let small = orb_specs(120.0, 120.0)[0].2;
    assert!((small - 260.0 * 120.0 / 1280.0).abs() < 0.01, "{small}");
    // Удвоение большей стороны удваивает радиус диска.
    let base = orb_specs(1280.0, 720.0)[0].2;
    let wide = orb_specs(2560.0, 720.0)[0].2;
    assert!((wide - 2.0 * base).abs() < 0.01, "{base}->{wide}");
}

/// Меш валиден и профиль без жёсткого шага: соседние кольца не
/// роняют альфу скачком — кромки диска глазом не видно (#2441).
#[test]
fn orb_mesh_is_valid_without_hard_alpha_step() {
    for (i, (_, _, radius, stops, glass)) in orb_specs(1440.0, 900.0).iter().enumerate() {
        // Arrange + Act: параметры меша — те же пары, что paint
        // выбирает по флагу семейства (стеклянные мельче).
        let (step, segs) = if *glass {
            (GLASS_RING_STEP, GLASS_SEGMENTS)
        } else {
            (RING_STEP, SEGMENTS)
        };
        let mesh = orb_mesh(Pos2::ZERO, *radius, stops, step, segs);
        // Assert: индексы внутри вершин, треугольники не пустые.
        assert!(!mesh.vertices.is_empty(), "орб {i}: пустой меш");
        assert!(!mesh.indices.is_empty(), "орб {i}: нет треугольников");
        assert!(
            mesh.indices
                .iter()
                .all(|&v| (v as usize) < mesh.vertices.len()),
            "орб {i}: индекс за вершинами"
        );
        // Шаг альфы между соседними кольцами фактического меша
        // (центр и первая вершина каждого кольца) не больше
        // 6 байт нигде, включая кромку у прозрачного последнего
        // стопа: регрессия в генерации долей колец этим ловится.
        let rings = (mesh.vertices.len() - 1) / segs;
        let ring_alphas: Vec<i16> = std::iter::once(mesh.vertices[0].color.a() as i16)
            .chain((0..rings).map(|r| mesh.vertices[1 + r * segs].color.a() as i16))
            .collect();
        assert!(
            ring_alphas.len() > 2,
            "орб {i}: колец слишком мало: {}",
            ring_alphas.len()
        );
        for w in ring_alphas.windows(2) {
            assert!(
                (w[0] - w[1]).abs() <= 6,
                "орб {i}: жёсткий шаг между кольцами {}->{}",
                w[0],
                w[1]
            );
        }
    }
}
