# Киль

Четыре уровня завода занимают одну площадку 32 × 24 м. Размер вокселя 40 см.
Геометрия, границы проезда и размеры ворот заданы в `crates/voxel/src/unit/kil.rs`.
Файлы `t1.ron` … `t4.ron` открывают отдельные сцены для осмотра.

В `study.png` собраны варианты силуэта из ImageGen. По выбранному варианту
собрана разрушаемая модель. Её проекции образуют `guide.png`, по которому
ImageGen нарисовал `art.png`. Рядом сохранены запросы к модели.

Выполните из корня проекта в PowerShell. Для чтения PNG нужен FFmpeg или
Windows PowerShell. Последняя команда заменит `t1.bin` … `t4.bin` в этом каталоге.

```powershell
New-Item out/kil -ItemType Directory -Force | Out-Null
foreach ($t in 1..4) {
    cargo run --locked --profile sim-test -j 2 -p render --example stock-surface -- "KilFactoryT$t" "out/kil/t$t.jsonl"
    if ($LASTEXITCODE) { throw "Ошибка экспорта Т$t" }
}
python scripts/asset-studio-skin.py out/kil/t1.jsonl --ivory --guide out/kil/guide.png
python scripts/asset-studio-skin.py out/kil/t1.jsonl --ivory --art data/asset-studio/kil/art.png --out out/kil/base.bin
python scripts/asset-studio-kil.py out/kil
```

Для проверки пересоберите клиент и откройте нужную сцену, например
`cargo run --locked --release -j 2 -p render --bin blast -- --range data/asset-studio/kil/t1.ron --skip-menu --paused --view exposed --fps-limit 200`.

После изменения силуэта сравните новую развёртку с исходной перед переносом
окраски. Скрипт переносит рисунок крыши по координатам XZ на верхние светлые
панели каждого уровня. На стенах он оставляет только совпадающие внешние грани
и размечает верхний ряд панелей Т3 и Т4. Внутренние срезы сохраняют материал
вокселей. Створки строятся отдельно в клиенте.
