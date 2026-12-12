//! Встраивание wasm-UI в бинарь сервера (#2362): путь к dist задаёт
//! env UWUWU_UI_DIST (Docker-образ собирает UI раньше сервера и ставит
//! переменную). Без переменной — placeholder в OUT_DIR: сервер
//! собирается и работает, корень честно говорит, что UI не собран.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=UWUWU_UI_DIST");
    if std::env::var_os("UWUWU_UI_DIST").is_some() {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let dist = out.join("ui-dist");
    std::fs::create_dir_all(&dist).expect("ui-dist dir");
    std::fs::write(
        dist.join("index.html"),
        "<!doctype html><title>uwuwu</title><p>UI не собран в этом бинаре \
         (env UWUWU_UI_DIST не задан при сборке).</p>",
    )
    .expect("placeholder index");
    std::fs::write(
        dist.join("uwuwu_ui.js"),
        "/* placeholder: UI не собран */\n",
    )
    .expect("placeholder js");
    std::fs::write(dist.join("uwuwu_ui_bg.wasm"), b"placeholder\n").expect("placeholder wasm");
    // PWA-ассеты (#2376): placeholder-биты, чтобы include_bytes собирался.
    std::fs::write(dist.join("manifest.webmanifest"), "{}\n").expect("placeholder manifest");
    std::fs::write(dist.join("sw.js"), "/* placeholder: UI не собран */\n")
        .expect("placeholder sw");
    const PNG_1PX: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 96, 96, 96, 96, 0, 0,
        0, 5, 0, 1, 165, 246, 69, 64, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    for name in ["icon-192.png", "icon-512.png", "icon-maskable-512.png"] {
        std::fs::write(dist.join(name), PNG_1PX).expect("placeholder icon");
    }
    println!("cargo:rustc-env=UWUWU_UI_DIST={}", dist.display());
}
