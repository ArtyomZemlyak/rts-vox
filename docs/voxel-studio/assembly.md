# Граф связанных деталей

[Модели в игре](fleet.md) · [Формат своего GLB](glb.md) · [Разрушение по деталям](parts-physics.md) · [Полное 3D и Foundry](full-3d.md)

Для будущих моделей поверх воксельной физики, ригов, интерьеров, ролей, вооружения и 3D-поверхностей можно задавать именованный граф связанных узлов. Граф описывает дискретную топологию узлов, контактов и креплений по граням ячеек. Главное отличие от полноценного солвера разрушения состоит в том, что граф работает с разрывом конечных швов и креплений без расчёта напряжений, изгиба обшивки и произвольных трещин в сплошной плите. Локальные пробоины, фрагментация, контакты, боевые правила и старые карты остаются на существующей воксельной сетке.

## Границы и подключение

В классической сборке без флага `--features foundry` граф в штатных сценах включается полем `linked_parts` со значением `true` в `RangeLayout`. Карты без этого флага сохраняют прежнее поведение. Каталог `scripts/assembly_catalog.py` и поставляемый файл `data/asset-studio/assemblies/fleet.ron` описывают граф для 31 классического зарегистрированного типа `RangeUnitKind`. Пользовательские сцены Studio хранят проверенный граф в поле `RangeBody.assembly`.

В экспериментальной сборке с `--features foundry` граф связанных частей включён по умолчанию для 31 новой 3D-модели Foundry и двух дополнительных форм `SkobaDrone` (`compact` и `cargo`). Узлы, контакты и носители вычисляются напрямую из `body.json` без предзапечённых таблиц сокетов. Явное значение `linked_parts: false` в сцене (как в `scenes/Battle-Legacy.ron`) возвращает классический режим. Подробное описание конвейера приведено в [Полное 3D и Foundry](full-3d.md).

## Правила проектирования и рецептов

1. Придумайте осмысленные ASCII-имена деталей (`a-z`, `A-Z`, `0-9`, `.`, `_`, `-`, до 64 символов) до генерации концепта и листов проекций. Тогда силуэт, разрезы и границы меша сразу совпадут с реальными узлами.
2. Разбивайте модель на физически согласованные части по существующим занятым ячейкам позы покоя. Подходящие узлы — ступица и обод колеса (`hub`, `rim`), тележка, гусеница и экран (`bogie`, `tread`, `fairing`), поворотная башня `crown`, звенья ноги (`upper`, `lower`, `foot`) и свободный пролёт кровли завода между стенами (`L.wall`, `R.wall`, `roof`). Рецепт классифицирует ячейки полуоткрытыми боксами `[x0, y0, z0, x1, y1, z1]` без добавления новой геометрии. Оставшиеся ячейки кадра принадлежат `base`.
3. Каждый дочерний кадр (`frame > 0`) крепится к реальному родителю через конечный `socket` по соседним занятым граням с одинаковым шагом `mm`. Соприкосновение только углами не считается связью. Внутренние швы `links` также выбираются только по реальным общим граням.
4. Передавайте явный авторский JSON-рецепт. Режим `auto` строит минимальный каркас с одним базовым креплением на подвижный кадр и отклоняет статичный одиночный корпус. Режим `legacy` отключает граф и оставляет прежнюю схему без таблицы связанных деталей.
5. Ходовые узлы перечисляются в `drive` (до 8 имён на модель) и используют пороги подвижности `gear_section_pct` и `required_gears_pct` из `data/unit-integrity.ron`. Файл `data/asset-studio/assemblies/response.ron` отвечает только за энергию выброса деталей.
6. Новые публичные модели Studio с графом требуют целочисленный шаг сетки от `200` мм (по умолчанию `200` мм). Архивные штатные выгрузки из `studio-volume --fleet` сохраняют свои исходные шаги при сборке через `scripts/assembly_bake.py`.
7. Видимая поверхность `model.vxp` и физическая сетка остаются раздельными слоями без деформации обшивки. Перед сдачей проверьте модель под реальным уроном, отрывом деталей, ремонтом и перезагрузкой сохранения в клиенте. Клавиша F3 переключает отображение вокселей, клавиша F4 меняет наложение сетки.

## Формат API, GLB и привязка каталога

Скрипты `scripts/mesh_to_studio.py` и `scripts/fleet_import.py` принимают флаг `--assembly` со значением пути к JSON-рецепту, `auto` или `legacy`. Тот же JSON-массив можно встроить в GLB по пути `asset.extras.studio.assembly`. Явный флаг `--assembly` перекрывает метаданные GLB. Значение `legacy` отключает граф.

Если ни флаг `--assembly`, ни `asset.extras.studio.assembly` не заданы, для модели с шагом от `200` мм и подвижными кадрами или поворотной частью `mesh_to_studio.py` сравнивает SHA-256 файла `model.vxp` с полем `pack_sha256` в `data/asset-studio/fleet/{meridian,iris,fumarole}/binding.json`. При точном совпадении хеша подставляется подробный рецепт из `scripts/assembly_catalog.py`. Имя файла при подборе не учитывается. Для любого нового или изменённого рига включается `auto`. В `binding.json` записываются `assembly`, `assembly_source` и `assembly_hash`. При загрузке Rust повторно сверяет шаг `mm`, хеш занятости `shape`, родительские кадры, реальные контакты граней и связность.

Проверенный рабочий JSON-рецепт всех пяти кадров для модели `data/asset-studio/fleet/meridian/model.glb` (включая радиальные крепления ступицы `radial` и поле `member` внутри `socket`). Сохраните его в `out/recipes/Meridian.json` или сгенерируйте рецепты каталога автоматически флагом `--recipes out/recipes` при запуске `scripts/assembly_bake.py`.

```json
[
  {
    "frame": 0,
    "base": "chassis",
    "parts": {
      "crown": [[0, 18, 0, 38, 30, 28]]
    },
    "links": [
      ["chassis", "crown", 2, 4, {"axis": 1}]
    ],
    "release_base": true
  },
  {
    "frame": 1,
    "base": "aft.L.rim",
    "parts": {
      "aft.L.hub": [[4, 4, 0, 10, 10, 4]]
    },
    "links": [
      ["aft.L.rim", "aft.L.hub", 4, 2, {"radial": true}]
    ],
    "socket": {"pads": 1, "faces": 4, "member": "aft.L.hub"},
    "drive": ["aft.L.rim"]
  },
  {
    "frame": 2,
    "base": "fore.L.rim",
    "parts": {
      "fore.L.hub": [[4, 4, 0, 10, 10, 4]]
    },
    "links": [
      ["fore.L.rim", "fore.L.hub", 4, 2, {"radial": true}]
    ],
    "socket": {"pads": 1, "faces": 4, "member": "fore.L.hub"},
    "drive": ["fore.L.rim"]
  },
  {
    "frame": 3,
    "base": "aft.R.rim",
    "parts": {
      "aft.R.hub": [[4, 4, 0, 10, 10, 4]]
    },
    "links": [
      ["aft.R.rim", "aft.R.hub", 4, 2, {"radial": true}]
    ],
    "socket": {"pads": 1, "faces": 4, "member": "aft.R.hub"},
    "drive": ["aft.R.rim"]
  },
  {
    "frame": 4,
    "base": "fore.R.rim",
    "parts": {
      "fore.R.hub": [[4, 4, 0, 10, 10, 4]]
    },
    "links": [
      ["fore.R.rim", "fore.R.hub", 4, 2, {"radial": true}]
    ],
    "socket": {"pads": 1, "faces": 4, "member": "fore.R.hub"},
    "drive": ["fore.R.rim"]
  }
]
```

## Команды сборки, тестов и проверки

Сборка GLB с явным рецептом, в режиме `auto` или в режиме `legacy` и запуск просмотра в клиенте (клавиша F3 переключает отображение вокселей, клавиша F4 меняет наложение сетки)

```powershell
python scripts/mesh_to_studio.py data/asset-studio/fleet/meridian/model.glb --mm 200 --out out/my-meridian --fleet --assembly out/recipes/Meridian.json
python scripts/fleet_import.py data/asset-studio/fleet/meridian/model.glb --mm 200 --assembly out/recipes/Meridian.json --build-only
python scripts/mesh_to_studio.py data/asset-studio/fleet/iris/model.glb --mm 200 --out out/my-iris-auto --fleet --assembly auto
python scripts/mesh_to_studio.py data/asset-studio/fleet/iris/model.glb --mm 200 --out out/my-iris-legacy --fleet --assembly legacy
.\target\release\blast.exe --studio out/my-meridian --view exposed --zoom 1.5 --realtime
```

Выгрузка штатных объёмов (пакет `render`, каталог вывода идёт первым аргументом), пересборка каталога с экспортом JSON-рецептов в `out/recipes` и модульные тесты (для обновления поставляемого каталога укажите `data/asset-studio/assemblies/fleet.ron`)

```powershell
cargo run --locked --profile sim-test -j 2 -p render --example studio-volume -- out/volumes --fleet
python scripts/assembly_bake.py --volumes out/volumes --out out/assemblies/fleet.ron --stats out/assembly-stats.json --recipes out/recipes
cargo test --locked --profile sim-test -j 2 -p sim-core --lib -- blast::assembly::tests
```

Сборка исполняемых файлов для стенда, захват трасс и кадров в `scripts/assembly_capture.py`, сборка сравнительных роликов MP4 в `scripts/assembly_films.py` и браузерная страница разбора в `scripts/assembly_replay.py` на шаблоне `scripts/assembly-replay.html`. Каталог `--root` должен быть абсолютным путём без пробелов. Флаг `--game` нужен для нативных кадров клиента. Флаг `--only` сужает запуск до выбранных кейсов. Дополнительно в `assembly_replay.py` доступен флаг `--no-video`. Скриншоты осматривайте через `python scripts/image-preview.py`.

```powershell
cargo build --locked --profile sim-test -j 2 -p sim-cli --example studio-assemblies
cargo build --release --locked -j 2 -p render --bin blast
python scripts/assembly_capture.py --root D:/Show --sim target/sim-test/examples/studio-assemblies.exe --game target/release/blast.exe --resume
python scripts/assembly_films.py --manifest D:/Show/manifest.json --frames D:/Show/frames --out D:/Show/video --reel
python scripts/assembly_replay.py --manifest D:/Show/manifest.json --bindings out/assembly-stats.json --out D:/Show/Parts.html --embed
```

Для экспериментальной ветки Foundry добавлен флаг `--foundry` в `scripts/assembly_capture.py`. Он запускает 11 проверочных сцен активации графа из `FOUNDRY_CATALOG` поверх бинарников, собранных с `--features foundry`. Проверка отдельных швов без рендера выполняется примером `studio-joint-trials`. Для `Parts.html` выгрузите объёмы и связи одновременно флагами `--fleet --joints` и передайте в `--bindings` созданный `out/volumes-foundry/attachments.json`. Старый `out/assembly-stats.json` от классического запекания для Foundry не подходит. Перед упаковкой сборки через `fleet_release.py` обязательно сформируйте `Refit.html` скриптом `scripts/assembly_compare.py`, полный порядок подготовки классической базы и упаковки приведён в [Полное 3D и Foundry](full-3d.md).

```powershell
cargo build --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-assemblies
cargo build --release --locked -j 2 --features foundry -p render --bin blast
cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- Spider list
cargo run --locked --profile sim-test -j 2 --features foundry -p render --example studio-volume -- out/volumes-foundry --fleet --joints
python scripts/assembly_capture.py --foundry --root D:/ShowFoundry --sim target/sim-test/examples/studio-assemblies.exe --game target/release/blast.exe --resume
python scripts/assembly_replay.py --manifest D:/ShowFoundry/manifest.json --bindings out/volumes-foundry/attachments.json --out D:/ShowFoundry/Parts.html --embed
```
