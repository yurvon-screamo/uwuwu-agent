# design/ — синк эталонов из Stitch

Здесь лежат эталонные экраны из Stitch-проектов (DESIGN_V2): HTML по структуре
VFS канваса и PNG-рендеры, сделанные из этого HTML. Это третье состояние для
ручного сравнения «эталон ↔ было ↔ стало» рядом со скриншот-тестами реализации
(см. задачу uwuwu#2391). У DESIGN_V2 нет хранимого файла скриншота — канва
рендерит HTML вживую, поэтому PNG здесь — наш рендер скачанного HTML.

## Запуск

Ключ API нужен в окружении (Stitch → профиль → Stitch settings → API Keys →
Create key; значение в репозиторий не пишется):

```sh
export STITCH_API_KEY=...   # или строка export в ~/.bashrc (скрипт подхватит как запасной вариант)
python3 design/sync.py                 # проект uwuwu.agent по умолчанию
python3 design/sync.py --project <id>  # другой проект
python3 design/sync.py --dry-run       # только план, без записей
python3 design/sync.py --only login    # перерендерить только экраны с подстрокой в пути
python3 design/sync.py --force         # игнорировать кэш неизменности
python3 design/sync.py --no-render     # только HTML, без PNG
```

Нужен Chromium в PATH (`chromium` / `google-chrome`, либо `--chromium <path>`
или переменная `CHROMIUM_BIN`) и сеть при рендере (экраны тянут Tailwind CDN
и Google Fonts). Скрипт последовательно рендерит каждый экран
в размере его ноды канваса; повторный запуск пропускает экраны с неизменным
HTML (хэш в `manifest.json`).

Синкается весь VFS проекта, не только HTML: экраны ссылаются на
`../../tailwind.config.js` с дизайн-токенами, без него рендер получается
без стилей (белые поля, пустые пилюли).

## Что где лежит

- `INDEX.md` — автогенерируемая галерея: все экраны с PNG в одном файле
  (пересобирается каждым запуском `sync.py`, вручную не править).
- `screens/<slug>/index.html` — исходник экрана из Stitch (путь = `sourceUri`).
- `screens/<slug>/index.png` — наш рендер этого HTML (эталон-картинка).
- `components/`, `tailwind.config.js`, `DESIGN.md` — прочее из VFS проекта, как отдаёт Stitch.
- `manifest.json` — проект, время синка и по каждому экрану: `sourceUri`,
  `etag` ноды, размер, `htmlSha256`. По `etag`/хэшу видно, что эталон протух
  и пора пересинкаться.
