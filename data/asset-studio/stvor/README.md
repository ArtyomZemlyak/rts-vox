# «Створ» T3

Тяжёлый штурмовой проходчик для расчистки заграждений перед наступлением.
Воксельный корпус размером 11,2 × 10,4 × 6 м стоит на четырёх раздельных
гусеничных блоках. В проёме рамы шириной 3,6 м видны четыре эмиттера.
Прототип использует шасси Tank и штатный режим аннигиляции. Он доступен
на отдельном полигоне. Производство на заводе и баланс T3 ещё предстоит проверить.

## Запуск

```powershell
target/release/blast.exe --range data/asset-studio/stvor/stvor.ron --skip-menu --realtime --view overview --select-unit 0 --fps-limit 200
```

Нажмите «Начать бой», затем «Огонь по точке» и укажите нижнюю часть бетонной
преграды перед машиной. Вражеская вышка служит для запуска боевого режима.
На этом полигоне низкое попадание уничтожает бетон вместе с частью грунта.
[До выстрела](before-shot.jpg) · [После выстрела](after-shot.jpg).

## Сборка и проверка

Встроенный ImageGen сгенерировал [концепт корпуса](concept.png) по
[сохранённому промпту](imagegen-prompt.md). По нему собран [рецепт](stvor.json)
с геометрией, отделкой и отдельными физическими ролями. Внутренние детали
размечены под ядро, двигатель, топливо, сенсор и канал выстрела.

```powershell
python scripts/asset-studio.py build data/asset-studio/stvor/stvor.json --out data/asset-studio/stvor/stvor.ron
target/sim-test/asset-studio-check.exe data/asset-studio/stvor/stvor.ron --drive 239 271
target/sim-test/asset-studio-check.exe data/asset-studio/stvor/stvor.ron --clear 172 91 271
```

К проверке выстрела можно добавить `--snapshot FILE`. Сохранение после попадания
открывается в клиенте через `blast --load FILE`.
