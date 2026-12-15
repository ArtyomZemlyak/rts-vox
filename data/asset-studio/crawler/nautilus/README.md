# «Наутилус» · новый корпус штатного краулера

[Демонстрационная сцена](demo.ron) · [Варианты силуэта и разрез](study.png) · [Окраска](art.png)

У первого варианта в [эскизе ImageGen](study.txt) с высоты хорошо видны две кассеты охлаждения и медные трубы между ними. Поэтому для игры выбрали его. У жёлтого варианта основные отличия сосредоточены на бортах. У готовой модели четыре штатных гусеничных блока и исходный диаметр диска.

## Что меняется в игре

Профили корпуса и внутренние отсеки собраны на сетке 184 × 52 × 80. Борта прикрывают две галереи с компрессором, накопителями и транспортёром. Открытые после повреждения ячейки показывают собственные материалы. Сетка из `surface.bin` определяет занятые ячейки и воздух в `voxel::unit::crawler()`. У каждой видимой ячейки собственные координаты в симуляции. Если ячейка разрушена, её нет и на оторванном фрагменте. Назначение существующих частей берётся из исходной разметки ролей.

## Как повторить сборку

Выполните из корня проекта в PowerShell. Для чтения PNG нужен FFmpeg или Windows PowerShell. Сборка заменит `surface.bin` и `tiles.txt` в этом каталоге.

```powershell
New-Item -ItemType Directory -Force out/nautilus | Out-Null
cargo run --locked --profile sim-test -j 2 -p render --example stock-surface -- Crawler out/nautilus/stock.jsonl
if ($LASTEXITCODE) { throw "Ошибка экспорта краулера" }
python scripts/asset-studio-crawler.py out/nautilus/stock.jsonl --guide out/nautilus/guide.png
python scripts/asset-studio-crawler.py out/nautilus/stock.jsonl
cargo run --locked --release -j 2 -p render --bin blast -- --range data/asset-studio/crawler/nautilus/demo.ron --skip-menu --paused --view exposed --zoom 1.3 --fps-limit 200
```

[Исходная развёртка](guide.png) предшествует доработке ходовой и люка. Для следующей итерации используйте свежую развёртку и [задание на окраску](art.txt). Сохраните результат в `art.png`. Верхняя проекция отвечает за борт, нижняя за половину крыши. При сборке рисунок зеркалится на другую сторону с учётом направления граней. Для окраски доступны только светлые панели. Расхождение с маской более 4% останавливает сборку. Двоичные данные модели и микроплитки встраиваются в клиент при компиляции.

## Как проверить работу

Сначала выполните сборку выше. Если задан `CARGO_TARGET_DIR`, замените `target` в путях к клиенту.

```powershell
$env:VOX_CRAWLER_CAPTURES = "$PWD/out/nautilus"
python scripts/test-fast.py --package sim-core --target lib --filter crawler_side_cut_keeps --out out/nautilus/test
target/release/blast.exe --load out/nautilus/near.bin --skip-menu --paused --view exposed --zoom 1.3 --fps-limit 200
target/release/blast.exe --load out/nautilus/front-1.bin --skip-menu --realtime --view gun --zoom 1.69 --fps-limit 200
```

Тест открывает борт по сетке, восстанавливает состояние и сравнивает положение головки, начало резания и количество добытых ячеек с целой машиной на протяжении 40 тактов. Для съёмки бурения используется небольшая тестовая площадка с увеличенным объёмом бака.
