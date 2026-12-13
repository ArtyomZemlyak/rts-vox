# «Створ» T3

Тяжёлый штурмовой проходчик для расчистки заграждений перед наступлением.
Воксельный корпус размером 11,2 × 10,4 × 6 м стоит на четырёх раздельных
гусеничных блоках. В проёме рамы шириной 3,6 м видны четыре эмиттера.
Прототип использует шасси Tank и штатный режим аннигиляции. Он доступен
на отдельном полигоне. Производство на заводе и баланс T3 ещё предстоит проверить.

[Сравнить до и после](compare.html) · [Посмотреть разрез](inspect.html) · [Вид сзади](after-rear.jpg) · [Открыть полигон в Windows](play.cmd)

![Обновлённый «Створ» на полигоне](in-game.jpg)

## Отделка корпуса

Первый проход ImageGen по общей развёртке нарисовал катки даже на торцах.
Для короткой и длинной гусениц, настила, кабины и стойки рамы сделали
отдельные развёртки. Парные детали получили одну и ту же окраску зеркально.
На коротких блоках по три катка, на длинных по четыре. Катки и решётки
нарисованы на поверхности. Отдельной анимации у них нет.

В [рецепте](stvor.json) сохранили исходные объёмы и добавили секцию `paint`.
Все шесть результатов ImageGen лежат рядом. Для повторной сборки генерация
и ключи API не нужны. В [сравнении](compare.html) можно открыть исходные PNG.
В шаблонах лиловым отмечен фон, сетка нанесена только внутри силуэта.

```powershell
$dir = "data/asset-studio/stvor"
python scripts/asset-studio.py paint-guide "$dir/stvor.json" --asset stvor-t3 --out out/stvor/guide.png
python scripts/asset-studio.py paint-guide "$dir/stvor.json" --asset stvor-t3 --group 0 --out out/stvor/short.png
python scripts/asset-studio.py build "$dir/stvor.json" --out out/stvor/stvor.ron --inspect out/stvor/inspect.html
python -m unittest scripts.test_asset_studio_cuboids
```

Номера групп идут от 0 до 4 в порядке `short`, `long`, `deck`, `cab`, `pillar`.
На 36 проекциях совпадение силуэта по площади составило 98,4–100%.
Тест отдельно сравнивает заполнение и роли всех 87 360 ячеек и проверяет
адреса мелких деталей на открытых гранях. В этой версии таких граней 3 696.

## Запуск

Для просмотра крупным планом запустите `play.cmd` после сборки
`cargo build --release -p render --bin blast`. Сцена откроется на паузе.
Кадры `before-shot.jpg` и `after-shot.jpg` ниже относятся к первой версии корпуса.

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
