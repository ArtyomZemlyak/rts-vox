# Полное 3D и каталог Foundry

[Модели в игре](fleet.md) · [Формат своего GLB](glb.md) · [Граф связанных деталей](assembly.md)

## Направление и статус

Новые оригинальные модели игры собираются с нуля как параметрические объёмы в коде на Python в `scripts/foundry` (авторские скрипты Kimi). Единый набор замкнутых твёрдых тел одновременно формирует 3D-меш поверхности и физическую воксельную сетку столкновений. Инструменты ImageGen и Nano Banana остаются доступными для концептов и референсов (в этом проходе новые изображения не требовались и не генерировались).

Сборка клиента `render` (`blast`) включает `--features foundry` по умолчанию (`default = ["foundry"]` в `crates/render/Cargo.toml`), делая этот конвейер основным для всего флота из 31 модели и вариантов `SkobaDrone` (`compact` и `cargo`). Классическая воксельная сборка (`--no-default-features` или `scripts/play-range.ps1 -Classic`), переключение `F3` в воксельный вид на лету, конвейер `image-unit` и прежние сценарии GLB сохраняются как равноправные рабочие режимы универсального движка.

Все модели Foundry используют целочисленный шаг сетки от `200` мм (по умолчанию `200` мм). Классические модели и террейн сохраняют собственные сетки движка отдельно от шага Foundry. Движение в Foundry строится на жёстких и шарнирных сегментах без NeRF, скиннинга и произвольной деформации меша.

## Охват флота и регистрация геометрии

Канонический реестр `REGISTRY` в `scripts/foundry_fleet.py` объединяет 22 модуля в `scripts/foundry` и собирает 31 новую 3D-модель Kimi (`CANONICAL_KINDS`, `KIND_TO_MODULE`) плюс две дополнительные формы `SkobaDrone`.

- Техника `Tank`, `LightningTank`, `EidolonTank`, `Artillery`, `ArtilleryT2`, `Strider`, `Spider`, `Walker04`, `Commander`, `RazlomT3`, `PryahaT4`, `KupelT4`, `Crawler`, `Meridian`, `Fumarole`, `Iris`
- Дрон `SkobaDrone` с тремя формами в `KIND_FORMS` (базовая `0`, `compact` `1`, `cargo` `2`, итого 33 собираемых тела, в каждой из трёх форм ровно `670` занятых ячеек с шагом `200` мм)
- Турели и постройки `TurretT1`, `TurretT2`, `ArtilleryTurretT2`, `ArtilleryTurretT3`, `KilFactoryT1`, `KilFactoryT2`, `KilFactoryT3`, `KilFactoryT4`, `PowerPlantT1`, `PowerPlantT2`, `PowerPlantT3`, `Base`, `GrebenStorage`, `NuclearSilo`

Игровые роли, включая машины поддержки, добытчик `Crawler`, заводы и узнаваемый облик восьминогого лазерного паука `Spider`, сохраняются. В классическом профиле граф связанных деталей для 31 классического зарегистрированного типа описан в `scripts/assembly_catalog.py` и поставляется в `data/asset-studio/assemblies/fleet.ron` (подробнее в [assembly.md](assembly.md)).

При компиляции `scripts/foundry_fleet.py` записывает для каждой модели четыре файла (`model.glb`, `body.json`, `model.vxm`, `stats.json`) и индекс `catalog.in`. Экспериментальный каталог хранится в `data/asset-studio/foundry`. В сборке `--features foundry` модуль `crates/sim-core/src/foundry.rs` встраивает `catalog.in` и каждый `<Kind>/body.json` на этапе компиляции через `include!` и `include_str!`. Зарегистрированные виды загружаются независимо из каталога Foundry без смешивания со старой геометрией. Функция `catalog_fingerprint()` считает детерминированный хеш FNV-1a по именам видов, байтам `body.json` и формам `SkobaDrone` (`SkobaDrone:compact`, `SkobaDrone:cargo`), защищая загрузку снимков состояния от несовместимой геометрии.

## Физическая сетка, владение ячейками и полости

Общие замкнутые тела растеризуются на целочисленную сетку с шагом `mm >= 200` (по умолчанию `200` мм) и порогом заполнения `DEFAULT_THRESHOLD = 0.18` (настраивается флагом `--threshold`). Пустоты, проёмы, арки и внутренние полости получаются напрямую из геометрии этих тел и порога заполнения.

Корневой файл `body.json` содержит поля `kind`, `mm`, `core`, `split`, `fuel`, `wheel_radius`, `rear_trailer`, `frames` и `legs`. Каждый кадр в `frames` хранит `size`, `cells`, `owners`, `names`, `pins`, `retention`, `drive`, `release`, `barrels` и `attach`. Конструктор `Model` в `scripts/foundry/form.py` принимает обязательный `core` как `(x, y, z, side)`, проверяет границы объёма и отсутствие пересечения с плоскостью `split`, автоматически добавляет куб ядра в `base` с ролью `2` (`CORE`) и возвращает `role = 1` для дальнейших деталей.

## Граф переноса, контакты и отрыв

Кадры движения регистрируются через `Model.segment(...)` с параметрами `at`, `pivot`, `parent` (кинематический родитель), `carrier` (физический носитель), `rot`, `turret`, `drive`, `pads`, `faces` и `hold`. Метод `Model.carry(child, parent)` переназначает физический носитель кадра (включая ссылки на кадры с большим индексом) и отклоняет самоссылки и циклы. Флаг `release` управляет освобождением базового узла. Ходовые части `drive` ограничены `MAX_DRIVE_GEARS = 8`, общее число кадров ограничено `MAX_FRAMES = 256`.

Шарнирные ноги описываются через `Model.leg(hip, knee, ankle, thigh, shin, foot, support, knee_ball=None, ankle_ball=None, phase=0)`. Ниже приведён фрагмент реального кода из `scripts/foundry/spider.py` для восьминогого лазерного паука.

```python
def _make_leg(m, index, hip, knee, ankle, support, phase):
    thigh_origin = tuple(min(a, b) - 9 for a, b in zip(hip, knee))
    thigh_size = tuple(abs(a - b) + 18 for a, b in zip(hip, knee))
    thigh_pivot = tuple(a - b for a, b in zip(hip, thigh_origin))
    thigh = m.segment(
        f"thigh_{index}",
        size=thigh_size,
        at=hip,
        pivot=thigh_pivot,
        parent=0,
        rot=(0, 0, 0),
        hold=None,
    )
    _thigh(thigh, thigh_pivot, tuple(a - b for a, b in zip(knee, thigh_origin)))

    shin_origin = tuple(min(a, b) - 9 for a, b in zip(knee, ankle))
    shin_size = tuple(abs(a - b) + 18 for a, b in zip(knee, ankle))
    shin_pivot = tuple(a - b for a, b in zip(knee, shin_origin))
    shin = m.segment(
        f"shin_{index}",
        size=shin_size,
        at=knee,
        pivot=shin_pivot,
        parent=0,
        rot=(0, 0, 0),
        carrier=thigh.index,
        hold=None,
    )
    _shin(shin, shin_pivot, tuple(a - b for a, b in zip(ankle, shin_origin)))

    foot = m.segment(
        f"foot_{index}",
        size=(26, 10, 26),
        at=ankle,
        pivot=(12, ankle[1], 12),
        parent=0,
        rot=(0, 0, 0),
        carrier=shin.index,
        hold=None,
    )
    _foot(foot, (12, ankle[1], 12), (ankle[0] - hip[0], 0, ankle[2] - hip[2]))
    m.leg(
        hip,
        knee,
        ankle,
        thigh.index,
        shin.index,
        foot.index,
        support=support,
        phase=phase,
    )
```

Башня паука строится в `_build_turret(m)` через `module_at(m, "laser_crown", size=(58, 18, 40))`.

Сборщик шарниров `crates/sim-core/src/range_foundry_joints.rs` вычисляет межсегментные сокеты при загрузке без предзапечённых списков граней. Все кадры в позе покоя обязаны иметь нулевой поворот `rot == [0, 0, 0]`, что сохраняет точное совпадение целочисленных координат между кадром и носителем `carrier`. Поиск контактных пар проходит три уровня минимумов контакта

1. Прямые соседние грани `FACE_DIRS` (6 направлений)
2. Соседи по ребру и углу `EDGE_CORNER_DIRS` (20 направлений)
3. Допуск квантования `GAP_DIRS` (30 направлений с `linf == 2`, `l1 <= 3`, `d2 <= 5`, максимум один пустой воксель между встречными поверхностями)

Фильтр башни `TurretFilter` поддерживает режим `Split` (разделение по высоте `split_y`) и именованный режим `Named` по таблице владельцев `Joints`.

## Строгие проверки и добавление нового вида

Перед записью артефактов выполняются строгие проверки в `scripts/foundry/form.py` и `scripts/foundry_fleet.py`.

- Связность всех именованных узлов от `base` обходом в ширину
- Корректность ключей `(rigid, mat, role)`, замкнутость каждого твёрдого тела (от 4 граней) и проверка стволов `_validate_barrels()`
- Контроль `core` в пределах объёма и без пересечения `split`, контроль нулевых углов покоя `rot == (0, 0, 0)` и отсутствия циклов в `carry`
- Проверка комплекта форм `validate_form_set` для `SkobaDrone` (ровно `670` ячеек замкнутых тел в каждой из трёх форм, одинаковый шаг `200` мм и отсутствие дополнительных сегментов), контроль `mm >= 200`, валидация схемы `body.json` и формата `VXM1`
- Атомарная пофайловая запись без удаления каталогов, сверка `--verify` по точным байтам и `catalog.in`, а также аудит индекса `--registry-only`

Порядок добавления нового вида

1. Напишите модуль геометрии в `scripts/foundry/` на базе `Model`, `Frame`, `segment`, `carry` и при необходимости `leg`.
2. Зарегистрируйте вид в `REGISTRY` (и при наличии вариантов в `KIND_FORMS`) в `scripts/foundry_fleet.py`.
3. Скомпилируйте вид в отдельный буферный каталог через `--out` без записи в общий `data/asset-studio/foundry` до ревью и коммита.
4. Проверьте артефакты флагом `--verify`, прогоните тесты `sim-core` и симуляцию `studio-joint-trials` без тяжёлых полных мировых тестов, затем обновите `skills/voxel-studio/SKILL.md` и перенесите проверенные файлы в каталог после одобрения.

## Режим по умолчанию и команды запуска

В клиенте `--features foundry` по умолчанию отображается 3D-меш, а граф связанных частей включён для всех 31 моделей. Клавиша `F3` переключает 3D-меш и физические ячейки, `F4` показывает сетку ячеек, `F10` открывает меню. Для сравнения классического поведения в сцене задаётся `linked_parts: false` (готовый пример `scenes/Battle-Legacy.ron` и запуск `09-Battle-Legacy`).

Компиляция в буферный каталог `--out` (ограничение потоков `--jobs` от `1` до `3`), проверка артефактов и реестра, импорт стороннего GLB в режиме чтения (флаг `--from-glb` несовместим с `--registry-only`)

```powershell
python scripts/foundry_fleet.py Spider --out out/foundry-stage --jobs 2
python scripts/foundry_fleet.py --out out/foundry-stage --jobs 3
python scripts/foundry_fleet.py --out out/foundry-stage --verify
python scripts/foundry_fleet.py --out out/foundry-stage --registry-only --verify
python scripts/foundry_fleet.py Spider --from-glb out/custom/Spider.glb --out out/foundry-stage
```

Проверка типов, реестра и модульных тестов `sim-core`, а также симуляционные выстрелы по контактам через `studio-joint-trials`

```powershell
cargo test --locked --profile sim-test -j 2 --features foundry -p sim-core --lib
cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- Spider list
cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- ALL rep --powers 2450,4900,9800 --steps 40
```

Перед сборкой Foundry и упаковкой портативного архива подготовьте классическую базу для сравнения `Refit.html` без флага `--features foundry` (выгрузка объёмов и связей в `out/volumes-classic` обоими флагами `--fleet --joints`, сборка релиза `blast.exe` и копирование бинарника в `D:/Classic`)

```powershell
cargo run --locked --profile sim-test -j 2 -p render --example studio-volume -- out/volumes-classic --fleet --joints
cargo build --release --locked -j 2 -p render --bin blast
New-Item -ItemType Directory -Force D:/Classic
Copy-Item target/release/blast.exe D:/Classic/blast.exe
```

Затем соберите бинарники с `--features foundry`, выгрузите сетки и `attachments.json` одновременно с флагами `--fleet --joints`, снимите 11 сцен активации `--foundry`, соберите `Explosions.mp4`, страницу `Parts.html` с `--bindings out/volumes-foundry/attachments.json` (старый `out/assembly-stats.json` здесь не используется) и обязательную перед упаковкой страницу `Refit.html` через `scripts/assembly_compare.py`. Каталог `--root` должен быть абсолютным путём без пробелов, для видео и `Refit.html` требуется `ffmpeg` в `PATH`. По желанию соберите отдельную галерею `Gallery.html` скриптом `scripts/fleet_gallery.py`, после чего упакуйте архив через `scripts/fleet_release.py` (флаг `--grid` подключает выгруженные сетки для `Gallery.html`, флаг `--foundry` включает папку `Gallery` с отдельным запуском каждой из 31 модели и файлы `data/asset-studio/foundry`, флаг `--assemblies` добавляет `Parts.html`, `Refit.html` и парные запуски `Parts`)

```powershell
cargo build --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-assemblies
cargo build --release --locked -j 2 --features foundry -p render --bin blast
cargo run --locked --profile sim-test -j 2 --features foundry -p render --example studio-volume -- out/volumes-foundry --fleet --joints
python scripts/assembly_capture.py --foundry --root D:/ShowFoundry --sim target/sim-test/examples/studio-assemblies.exe --game target/release/blast.exe --resume
python scripts/assembly_films.py --manifest D:/ShowFoundry/manifest.json --frames D:/ShowFoundry/frames --out D:/ShowFoundry/video --reel
python scripts/assembly_replay.py --manifest D:/ShowFoundry/manifest.json --bindings out/volumes-foundry/attachments.json --out D:/ShowFoundry/Parts.html --embed
python scripts/assembly_compare.py --root D:/ShowFoundry --old D:/Classic/blast.exe --new target/release/blast.exe --grid out/volumes-classic --resume
python scripts/fleet_gallery.py --grid out/volumes-foundry --out D:/ShowFoundry/Gallery.html --foundry data/asset-studio/foundry
python scripts/fleet_release.py --binary target/release/blast.exe --foundry data/asset-studio/foundry --grid out/volumes-foundry --assemblies D:/ShowFoundry --out D:/ReleaseFoundry --zip
```
