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
    println!("cargo:rustc-env=UWUWU_UI_DIST={}", dist.display());
}
