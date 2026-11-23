# 705 — Интеграция R&D-пакетов Chlorophyll Engine, GlassEngine/HŌRU и Blender 5.3 3DGS (2026-11-21)

Сводный аналитический и приёмочный отчёт по интеграции, микробенчмаркингу, проверке детерминизма и нативной визуальной верификации пяти параллельных R&D-пакетов (7 целевых улучшений рендера, тактического UX и офлайн арт-конвейера), реализованных поверх рабочего дерева раундов `669–704` без нарушения границы слоёв `sim-core` ↔ `render` (`CLAUDE.md`).

Связанные нормативные документы: [../02-architecture.md](../02-architecture.md), [../03-determinism.md](../03-determinism.md), [../04-world.md](../04-world.md), [../05-units.md](../05-units.md), [../13-gpu.md](../13-gpu.md), [../16-ui.md](../16-ui.md), [../17-testing.md](../17-testing.md), а также предыдущие отчёты [669-walking-review-and-improvements-20261120.md](669-walking-review-and-improvements-20261120.md) и [704-opus-ui-ux-review-and-fixes-20261121.md](704-opus-ui-ux-review-and-fixes-20261121.md).

## 1. Сводка поставки и ключевые инварианты

- **Финальный релизный бинарник:** `target/release/blast.exe`
- **SHA-256 (`target/release/blast.exe`):** `1b2f26d7bf5848b719c7d02301f65e63d76ae63aa93ff2a1e7d50922b815ab98`
- **Детерминизм симуляции (`sim-cli --release -- --ticks 600 --dump-hash`):**
  - Побитовое совпадение между всеми числами потоков `threads = 1, 2, 4, 8`: **`0xeebc784edaf5b267`** (на сохранённом рабочем дереве с незакоммиченными правками шагающих раундов `669–672` в `crates/sim-core/src/gait.rs` и `range_motion.rs`, при `0` изменений в `sim-core`/`modding`/`fx`/`nav`/`voxel`/`data/*.ron` со стороны всех 5 R&D-пакетов; баланс материи сходится, `выстрелов: синие 486, красные 661; погибло 12 из 62; обрушено клеток 44138; обломков 30684`).
- **Чистота компиляции `crates/render`:** `0` предупреждений компилятора (`cargo check -p render --lib --bins --tests`, `cargo build --profile sim-test -p render --bin blast` и `cargo build --release -p render --bin blast`).
- **Границы слоёв и шейдерная автономность (`CLAUDE.md`):**
  - Рендер читает состояние и не пишет в симуляцию (`architecture` `12/12`, `docs` `7/7`).
  - WGSL-шейдеры (`crates/render/src/gas_draw.wgsl`, `crates/render/src/splat.wgsl`) полностью самодостаточны: `0` директив `#import` / `#ifdef`, `0` `i64`, `0` знакового `%`, `#![forbid(unsafe_code)]`, `0` ошибок валидации Naga/Vulkan на RTX 5090.

---

## 2. Архитектура 7 реализованных R&D-направлений (5 пакетов)

### Пакет 1 (`rd-terrain`): Super-Cluster батчинг рельефа и параллельный далёкий горизонт (*Chlorophyll Engine* #1)
1. **`4×Y×4` Super-Cluster батчинг и обновление `Assets<Mesh>` на месте ([terrain_scene.rs](../../crates/render/src/terrain_scene.rs)):**
   - Соседние чанки сетки мешинга объединены по горизонтали в супер-кластеры `CLUSTER_XZ = 4` (`4 × ny × 4` чанков, до 3 сущностей по классам `look::CLASSES` на кластер вместо до `48–96` мелких сущностей).
   - Почанковые суб-буферы `[MeshBuf; look::CLASSES]` (с пулом возврата `free_bufs` при выгрузке) хранят вершины уже со смещением внутри кластера `((cx % 4) * cs, cy * cs, (cz % 4) * cs)`. При локальной копке перестраивается и перекрашивается ровно один грязный чанк (`live_chunks() == 1`), а неизменившиеся соседи кластера дописываются через `extend_from_slice`.
   - Меши кластеров создаются с `RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD` и мутируются на месте через `meshes.get_mut(&handle)` (`try_attribute_mut_option` / `try_indices_mut_option` с переиспользованием ёмкости `Vec` для `POSITION`, `NORMAL`, `COLOR`, `UV_0`, `TANGENT`, `Indices::U32`) без пересоздания `Entity` и `Handle<Mesh>`. При полном обнулении класса материала сущность деспавнится, а `Handle<Mesh>` удаляется из `Assets<Mesh>` (правило пустого slab в Bevy `0.19.1`).
2. **Ограниченный многопоточный построитель дальних колонок горизонта ([overview.rs](../../crates/render/src/bin/blast/overview.rs)):**
   - Выделены `build_parallel(source: &Columns, size: [u32; 3], workers: usize, cancel: &AtomicBool) -> Vec<u32>` и `bounded_workers()` (`available_parallelism().clamp(1, 4)`).
   - Строки по оси `Z` делятся без пересечений через `std::thread::scope` внутри потока `"distant-terrain"` (последняя партиция исполняется на самом координирующем потоке, поэтому число активных потоков строго `<= 4` без утечки фоновых потоков). Проверка `cancel` выполняется на каждой Z-строке и каждые 64 X-колонки; выход побитово идентичен между `workers = 1, 2, 4` (на карте `range-km.ron` `6,250,000` колонок собираются за `~1.44 с`).

### Пакет 2 (`rd-gi-splats`): Гибридный воксельный GI крон/кратеров и анизотропные 3DGS-сплэты частиц (*Chlorophyll* #2 + *Blender 5.3 3DGS* #3)
3. **Конусная окклюзия неба, хлорофилловое рассеяние листвы и радиосити горячего шлака ([look.rs](../../crates/render/src/look.rs), [gas_draw.wgsl](../../crates/render/src/gas_draw.wgsl)):**
   - В `look::Scene` добавлены параметры `canopy_transmittance`, `voxel_sky_ao` и `bounce_strength` для всех 5 художественных пресетов (максимальный натуралистичный отклик в дефолтном `Look::Diorama`).
   - В `terrain_fragment` (`metric_mode == 0u && !section_face`) добавлен проход `voxel_sky_and_bounce` со строго ограниченным бюджетом `<= 20` быстрых чтений (`brick_space` + `raw_material` + отсечение по потолку окна):
     - **Макро-AO кратеров, траншей и карнизов:** 4 стратифицированных конуса в верхней полусфере (`4..28` вокселей = `0.4..2.8` м); на открытом поле `sky_filter == vec3(1.0)` сохраняет эталонную яркость.
     - **Хлорофилловый фильтр кроны и подповерхностное просвечивание листвы:** воксели листвы (`hm == 4u`) окрашивают проходящий небесный свет в изумрудный тон и дают тёплый зелёный отскок (`vec3(0.32, 0.62, 0.22)`), а тонкие края кроны (`<= 6` вокселей до воздуха вдоль `sun`) получают контровое просвечивание солнцем.
     - **Однократный солнечный отскок от грунта и эмиссия расплава:** вертикальные стенки и своды кратеров принимают тёплый рефлекс от освещённой почвы/песка/травы (`hm == 1, 6, 7, 8`) и самосветящееся оранжево-алое свечение от раскалённого шлака (`hm == 13, 14`).
4. **Анизотропные растянутые по скорости Gaussian Splat частицы `unsynced`-слоя ([splat.rs](../../crates/render/src/splat.rs), [splat.wgsl](../../crates/render/src/splat.wgsl), [dust.rs](../../crates/render/src/dust.rs), [fire.rs](../../crates/render/src/bin/blast/fire.rs)):**
   - Создан самодостаточный материал `SplatMaterial` (`@group(3) @binding(0)`, `cull_mode = None`, `depth_write_enabled = Some(false)`, `enable_prepass = false`, `enable_shadows = false`, режимы `AlphaMode::Add` и `AlphaMode::Blend`) с аналитическим гладким гауссовым ядром `exp(-0.5 * r^2 * sharpness) * (1 - r^2)^2`, строго обнуляющимся на границе `r >= 1` без жёстких квадратных кромок.
   - `DustPlugin` переведён с 20-треугольных `Sphere::ico(1)` и дискретных лестниц `StandardMaterial` на два батч-меша по 4 вершины / 2 треугольника на частицу (`blend_mesh` с сортировкой по дальности и `add_mesh` для искр), вытянутых вдоль вектора скорости `vel`.
   - В `fire::Effects` добавлен третий батч-слой `LayerKind::Splat` (аддитивный `SplatMaterial` без процессорной сортировки) для баллистических искр (`ContactKind::Spark`), вспышек (`ContactKind::Flash`), головок кинетических снарядов/трассеров и лазерных/строительных микро-бликов.

### Пакет 3 (`rd-cow-instancing`): Инстансинг целых COW-юнитов и пропуск статики в `animate` (*GlassEngine / HŌRU* #5)
5. **Разделяемые шаблонные `Handle<Mesh>` для неповреждённых COW-юнитов и кэш поз/IK ([witness.rs](../../crates/render/src/bin/blast/witness.rs), [moving.rs](../../crates/render/src/bin/blast/moving.rs)):**
   - В `witness::update` введён `PristineTemplateCache` (`[[Option<Vec<CachedPart>>; 4]; RangeUnitKind::COUNT]` по 4 корзинам командного оттенка `tint_bucket`), строящий шаблон меша с `RenderAssetUsages::MAIN_WORLD` не более одного раза на `(kind, tint_bucket)`. Все неповреждённые юниты (`is_pristine_unit`) синхронно за 1 проход получают клонированные `Handle<Mesh>` (`AssetId<Mesh>`) без очереди `AsyncComputeTaskPool`. При первом же попадании или гибели выполняется честный COW-split на индивидуальные меши в фоновом пуле, тогда как остальные юниты типа сохраняют общие шаблонные хендлы.
   - В `moving::Visual` добавлены `PoseStamp` и `UnitPoseCache`. Неподвижные юниты (`interpolating == false`, канонический `unit_t = 1.0`) с неизменным штампом позы помечаются `frame.unchanged = true`, пропуская `hull_rotation`, `slerp`, двухколенный IK `rig.solve_contact`, расчёт лафета осадной арты и 20-суставных рук `Walker04`/`Commander`, а проход `Query<(Ref<Witness>, &mut Transform)>` не трогает `Mut<Transform>`, исключая ложные срабатывания `Changed<Transform>` / `Changed<GlobalTransform>` в Bevy.

### Пакет 4 (`rd-tactical-ux`): Быстрый экранный проектор OBB, умный выбор и жесты фронта/полосы выработки (*GlassEngine / HŌRU* #6 & #7)
6. **Матричный проектор 3D ориентированных корпусов (`ScreenProjector`), Smart RTS Priority и Double-Click выбора типа ([workbench.rs](../../crates/render/src/bin/blast/workbench.rs)):**
   - `ScreenProjector` один раз на кадр предвычисляет `clip_from_world` и экранное смещение/масштаб, проецируя ориентированный 3D OBB шасси (`frame_obb` + живые сегменты `seg_frames` шагоходов) за 4 векторные операции без делений в ортографической камере (и точную 8-угловую проекцию в перспективной).
   - **Smart RTS Priority:** рамка, захватившая одновременно мобильные боевые единицы и постройки/турели (`emplacement()`), автоматически выбирает только мобильные войска (с зажатым `Alt` — включая постройки; рамка только по постройкам выбирает их штатно).
   - **Double-Click (`<= 0.35` с):** двойной клик ЛКМ по союзному юниту выбирает все живые союзные единицы того же `RangeUnitKind` в пределах текущего экрана (`"Выбрано на экране: N"`, с поддержкой `Shift`).
7. **Протяжка ПКМ (`RMB-drag`): линейное построение фронта и полоса копки/реклейма ([workbench.rs](../../crates/render/src/bin/blast/workbench.rs)):**
   - При протяжке ПКМ от `>= 18 px` и `>= 20` мировых единиц XZ для `>= 2` выбранных исполнителей строится детерминированный рубеж `compute_line_front_slots` вдоль `A -> B` с автоматическим эшелонированием в несколько шеренг на узком участке, привязкой к проходимому грунту в обход построек и 2-opt развязкой пар «юнит → слот» без перехлёста траекторий.
   - В `workbench::overlay` рисуется тактическое превью рубежа (`panel::theme::CYAN` для движения, `panel::theme::AMBER` для копки/реклейма, кольца слотов, засечки курса и стрелка направления фронта), а при отпускании ПКМ отправляются штатные типизированные команды `sim.battle_group_move` (`FormationMove`) либо индивидуальные `Order::Dig` / `Order::Reclaim`.

### Пакет 5 (`rd-blender53`): Офлайн-конвертер `.ply` 3DGS → Greedy Cuboid `.vox` и каркас Blender 5.3 `Projects` (*Blender 5.3* #4)
8. **100% stdlib конвейер 3D Gaussian Splatting → воксельные кубоиды ([art_pipeline.py](../../scripts/art_pipeline.py), [blender_rts_export.py](../../scripts/blender_rts_export.py), [test_art_pipeline.py](../../scripts/test_art_pipeline.py)):**
   - Добавлен разбор `read_ply_splats` для ASCII и `binary_little_endian` `.ply` (включая полные 62-свойственные таблицы Postshot / Nerfstudio / Blender 5.3 с `f_dc_0..2`, логит-непрозрачностью `opacity`, лог-масштабами `scale_0..2` и кватернионами `rot_0..3`), `voxelize_splats` с точным ортогональным переводом Z-up → Y-up, растеризацией повёрнутых анизотропных эллипсоидов, фильтрацией шумовых флоатеров, запайкой 6-связных внутренних пор и посадкой ядра `core_size³` строго внутри крупнейшей компоненты.
   - Добавлена детерминированная жадная 3D-упаковка `cells_to_boxes` (`rasterize_boxes(cells_to_boxes(cells)) == cells`), экспорт `POINTCLOUD` атрибутов Blender (`--from-splats`) и генератор структуры проекта Blender 5.3 (`init_blender53_project`: `.blender_project/blender_project.toml`, каталог ассетов и палитра ролей). Сгенерирован проверочный пакет в `out/rd-integration-20261121/splat-pack/`.

---

## 3. Сводка количественных микробенчмарков (`sim-test` + Python stdlib)

Все замеры выполнены воспроизводимыми headless-бенчмарками (`--ignored --nocapture` в `crates/render` и `scripts/art_pipeline.py`) на рабочей станции интеграции (AMD Ryzen 9 9950X3D, RTX 5090):

| Подсистема / Бенчмарк | Вход и нагрузка | Ключевая метрика до / ориентир | Фактический замер R&D | Выигрыш / Инвариант |
|---|---|---|---|---|
| `TerrainScene` Super-Cluster (`8×2×8`) | `128` резидентных чанков (3 класса `look::CLASSES`) | до `384` меш-сущностей | **`4` кластера, `12` сущностей** | **`32.00×` меньше сущностей** |
| `TerrainScene` Super-Cluster (`16×2×16`) | `512` резидентных чанков (3 класса `look::CLASSES`) | до `1,536` меш-сущностей | **`16` кластеров, `48` сущностей** | **`32.00×` меньше сущностей** |
| `TerrainScene::update` копка на месте (`16×2×16`) | `64` одиночные правки вокселей подряд | Пересоздание `Entity` + `Handle<Mesh>` | **`147.90 мкс` медиана** (`154.64 мкс` средн., `140.50 мкс` на `8×2×8`) | **`0` churn `Entity`, `0` churn `AssetId<Mesh>`, `live_chunks() == 1`** |
| `overview::build_parallel` (`1024×192×1024`) | `262,144` слов `u32` дальнего горизонта | `1` поток: **`43.608 мс`** медиана (`42.862 мс` мин.) | `2` потока: **`23.710 мс`** (`1.84×`); `4` потока: **`12.325 мс`** медиана (`12.020 мс` мин.) | **`3.54×` ускорение**, побитовое совпадение `Vec<u32>` |
| `witness` COW шаблонный инстансинг | `512` юнитов (`256` `Tank` + `256` `Strider`, 2 команды, `24,576` `Witness`-деталей) | `24,576` уникальных мешей (~256 кадров фоновой очереди `active < 2`) | **1 проход (`56.433 мс`), `192` шаблонных `AssetId<Mesh>`** | **`128.00×` дедупликация мешей**, `0` очереди `pending` |
| `moving::animate` кэш статики и IK | `512` юнитов (`256` `Tank` + `256` `Strider`, `10,496` `Witness`-деталей) | Все `512` в движении/шаге: **`208.30 мкс`** медиана | Все `512` в статике (`unchanged`): **`93.40 мкс`** медиана | **`2.23×` быстрее `animate`** + `0` грязных `Transform`/`GlobalTransform` |
| `workbench::ScreenProjector` выбор рамкой 3D OBB | `1,000` и `5,000` ориентированных юнитов (включая 13-сегментные `Strider`) | Поточечный / лучевой обход | `1,000`: **`262.00 мкс`** медиана (`279.72 мкс` средн.); `5,000`: **`1,151.80 мкс`** (`1.15 мс`) медиана | Укладывается в `~0.26–1.15 мс` на 5000+ корпусах с `0` делений в орто-проекции |
| `scripts/art_pipeline.py` 3DGS `.ply` → Greedy Cuboids | `splat_strider` (`371` анизотропный 3DGS-сплэт → том `28×13×14`) | `2,426` воксельных ячеек (`1` куб = `1` бокс) | **`135` жадных кубоидов** (`read` `1.242 мс`, `voxelize` `26.369 мс`, `merge` `1.967 мс`, полный пакет `32.271 мс`) | **`17.97×` сжатие без потерь** (`113.21×` на `art_lab_scout`: `4,302` → `38` боксов за `2.784 мс`) |

---

## 4. Сводный реестр автоматических тестов и проверок детерминизма

| Набор / Команда проверки | Результат | Детализация покрытия |
|---|---|---|
| `cargo check --workspace --all-targets` / `cargo check -p render --lib --bins --tests` | **`0` предупреждений** в `render` | Полная сходимость типов Bevy `0.19.1` и `glam 0.32.1` по всем 5 пакетам |
| `cargo test --profile sim-test -p render --lib` | **`160` passed, `0` failed** (`3` ignored bench) | Включая `terrain_scene::tests` (`3`), `look::tests`, `splat::tests` (`5`), `dust::tests` (`1`) |
| `cargo test --profile sim-test -p render --bin blast overview::tests` | **`5` passed, `0` failed** (`1` ignored bench) | Побитовая идентичность `workers = 1, 2, 4, 8` и чистая отмена `AtomicBool` |
| `cargo test --profile sim-test -p render --bin blast witness::tests` | **`9` passed, `0` failed** (`1` ignored bench) | Синхронный 1-pass спавн шаблонов COW по 4 корзинам командного тона + COW-split при уроне/гибели |
| `cargo test --profile sim-test -p render --bin blast moving::tests` | **`17` passed, `0` failed** (`2` ignored bench) | `0`-ULP совпадение `Transform`, `0` `pose_rebuilds` и `0` грязных `Transform` в покое, пробуждение по осям |
| `cargo test --profile sim-test -p render --bin blast fire::tests` + `fire::geometry::tests` | **`30 + 10` passed, `0` failed** | Слой `LayerKind::Splat`, анизотропные UV-квады искр/вспышек/трассеров/лазеров, `restore_replay` |
| `cargo test --profile sim-test -p render --bin blast workbench::tests` | **`36` passed, `0` failed** (`1` ignored bench) | Проектор 3D OBB, Smart RTS Priority (`Alt`), Double-Click на экране, `compute_line_front_slots`, `RMB-drag` фронт и полоса копки |
| `cargo test --profile sim-test -p render --bin blast interaction_tests` | **`7` passed, `0` failed** (`1` ignored bench) | Публикация кратеров в видимый рельеф, сброс эпох и изоляция пула задач |
| `python -m unittest discover -s scripts -p "test_*.py"` | **`203/203` passed (`OK`)** | Включая `6/6` новых тестов `test_art_pipeline.py` (`.ply` ASCII/binary/62-prop, эллипсоиды, ядро, `cells_to_boxes`, Blender 5.3) |
| `python scripts/test-fast.py --suite smoke --suite movement-quick --suite ui-animation --suite architecture --suite docs` | **`118/118` passed, `0` failed, `0` skipped** | `55` `sim-core-lib`, `12` `architecture`, `7` `docs`, `7` `nav-lib`, `37` `render-bin-blast` |
| `cargo run --release -p sim-cli -- --ticks 600 --dump-hash --threads 1/2/4/8` | **`0xeebc784edaf5b267`** | Побитовое совпадение между потоками `1, 2, 4, 8` на рабочем дереве раундов `669–672` (`0` правок R&D в `sim-core`) |

### Интеграционные правки на стыке пакетов и нативного запуска (Stage 2)
1. **[dust.rs](../../crates/render/src/dust.rs):** добавлен `mut` у `Some(mut asset) = meshes.get_mut(...)` для `AssetMut<Mesh>` в Bevy `0.19.1`.
2. **[witness.rs](../../crates/render/src/bin/blast/witness.rs):** вынесены размерности `(nx, ty, nz)` до вложенного `flat_map(move ...)` и добавлена детерминированная сортировка `(*seg, *turret, *id)` в тестовом хелпере `unit_mesh_ids` (после переиспользования слотов `Entity` при `scene.generation += 1`).
3. **[workbench.rs](../../crates/render/src/bin/blast/workbench.rs):** выровнена ортографическая область камеры и дистанция между габаритными корпусами `Crawler` в двух новых модульных тестах `workbench::tests`.
4. **[construction.rs](../../crates/render/src/bin/blast/construction.rs):** параметр `templates: Res<Templates>` в `construction::refresh` переведён в `Option<Res<Templates>>` (аналогично `plans.rs` и `laboratory/ui.rs`), устранив панику первого кадра при автономном запуске `blast` без `--range` (`edit.layout.is_none()`).

---

## 5. Нативная визуальная приёмка (`sim-test` → `release`)

Все нативные захваты выполнены в фоновом окне (`--profile-background --compute-workers 4 --physics-workers 4 --nav-workers 4 --fps-limit 200 --window 1600,900`), сконвертированы через `python scripts/image-preview.py` и проверены визуально по `*.preview.jpg`:

### Проверочные наборы `sim-test` (`out/rd-integration-20261121/dev/`)
- `out/rd-integration-20261121/dev/forest-blast/` (`00-ready.preview.jpg` … `07-wall-and-damage.preview.jpg`): изумрудное просвечивание крон елей и тёплый подкроновый хлорофилловый рефлекс, глубокая окклюзия неба в пробитой бетонно-стальной нише и плавные безрамочные треки искр при детонации снаряда.
- `out/rd-integration-20261121/dev/forest-kinetic/` (`00-ready.preview.jpg` … `07-wall-and-damage.preview.jpg`): бронебойный выстрел и подъём шагохода в секторе «Лес и крутой склон», далёкий горизонт `6.25M` колонок за `1.45 с`, сохранённая геометрия оптического HUD.
- `out/rd-integration-20261121/dev/energy-impact/` (`00-ready.preview.jpg` … `07-wall-and-damage.preview.jpg`): пролёт и разряд энергетического сгустка с мягкими аддитивными плазменными сплэтами и подсветкой рельефа.
- `out/rd-integration-20261121/dev/laser-splats/` (`00-ready.preview.jpg` … `07-damage.preview.jpg`): непрерывный лазерный луч с мягким гауссовым ореолом дульного среза и микро-бликами без квадратных границ.
- `out/rd-integration-20261121/dev/battle-cow-army/` (`00-ready.preview.jpg` … `05-damage.preview.jpg`): бой `4×4` (`Tank` + `Strider`, синие против красных): мгновенный спавн шаблонных COW-корпусов на первом кадре, вытянутые по скорости трассеры `LayerKind::Splat` и корректный COW-split подбитых машин на обугленные меши при сохранении шаблонной геометрии у выживших.

### Финальные релизные витринные кадры (`out/rd-integration-20261121/release/`)
1. `out/rd-integration-20261121/release/forest-blast/04-impact.preview.jpg` и `07-wall-and-damage.preview.jpg`
2. `out/rd-integration-20261121/release/energy-impact/03-flight.preview.jpg` и `05-discharge.preview.jpg`
3. `out/rd-integration-20261121/release/laser-splats/05-stream.preview.jpg` и `07-damage.preview.jpg`
4. `out/rd-integration-20261121/release/battle-cow-army/00-ready.preview.jpg`, `03-contact.preview.jpg` и `05-damage.preview.jpg`
