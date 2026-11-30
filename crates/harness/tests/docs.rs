//! Связность документов — **проверкой, а не перечитыванием**.
//!
//! Базовые правила `CLAUDE.md` и полнота архивного индекса проверяются здесь:
//!
//! - каждое решение имеет строку в реестре `docs/12-decisions.md`
//!   **и** полный текст в `docs/analysis/10-decisions-full.md`;
//! - ссылок на несуществующие `ADR-NNN` в документах нет;
//! - когда вопрос закрыт, пометка удаляется, и **все входящие ссылки
//!   на этот `Q-NN` чинятся тем же коммитом** — иначе в документах
//!   остаётся ссылка на несуществующий вопрос, которая читается как
//!   открытый блокер.
//!
//! Проверял их человек, перечитывая оба файла целиком. Одна такая
//! ссылка и висела — `Q-64` в строке реестра ADR-145 (ADR-186).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    read_path(&root().join(rel))
}

fn read_path(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Все файлы канона — `docs/*.md`, без подкаталога анализа.
fn canon_files() -> Vec<(String, String)> {
    let dir = root().join("docs");
    let mut out = Vec::new();
    let rd = std::fs::read_dir(&dir).expect("docs/");
    let mut items: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    items.sort();
    for p in items {
        if p.extension().map(|e| e == "md").unwrap_or(false) {
            let name = p.file_name().expect("имя").to_string_lossy().into_owned();
            out.push((name, std::fs::read_to_string(&p).unwrap_or_default()));
        }
    }
    assert!(out.len() > 5, "канон не нашёлся: {} файлов", out.len());
    out
}

/// Числа после заданного префикса, по порядку появления.
fn numbers_after(text: &str, prefix: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(prefix) {
        rest = &rest[i + prefix.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            if let Ok(n) = digits.parse() {
                out.push(n);
            }
        }
    }
    out
}

/// Номера ADR: строка таблицы вида `| 145 | ... |`.
fn decision_rows(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| {
            let t = l.trim();
            let cell = t.strip_prefix('|')?.split('|').next()?.trim();
            if cell.len() == 3 && cell.chars().all(|c| c.is_ascii_digit()) {
                cell.parse().ok()
            } else {
                None
            }
        })
        .collect()
}

fn registry() -> Vec<u32> {
    decision_rows(&read("docs/12-decisions.md"))
}

/// Номера ADR из полного текста: заголовок `## ADR-145 — ...`.
fn full_text() -> Vec<u32> {
    read("docs/analysis/10-decisions-full.md")
        .lines()
        .filter_map(|l| l.strip_prefix("## ADR-"))
        .filter_map(|r| {
            let d: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
            d.parse().ok()
        })
        .collect()
}

/// **Реестр и полный текст — один список.**
///
/// Решение, у которого есть строка в реестре и нет текста, читается
/// как принятое и необоснованное; обратное — как принятое втайне.
#[test]
fn every_decision_is_in_both_files() {
    let (reg, full) = (registry(), full_text());
    assert!(reg.len() > 100, "реестр не разобрался: {} строк", reg.len());

    let dup = |v: &[u32]| -> Vec<u32> {
        let mut seen = BTreeSet::new();
        v.iter().filter(|n| !seen.insert(**n)).copied().collect()
    };
    assert!(dup(&reg).is_empty(), "дубли в реестре: {:?}", dup(&reg));
    assert!(dup(&full).is_empty(), "дубли в тексте: {:?}", dup(&full));

    let (rs, fs): (BTreeSet<u32>, BTreeSet<u32>) = (
        reg.iter().copied().collect(),
        full.iter().copied().collect(),
    );
    let only_reg: Vec<u32> = rs.difference(&fs).copied().collect();
    let only_full: Vec<u32> = fs.difference(&rs).copied().collect();
    assert!(
        only_reg.is_empty() && only_full.is_empty(),
        "реестр и полный текст разошлись:\nтолько в реестре {only_reg:?}\nтолько в тексте {only_full:?}"
    );
}

/// **Ссылок на несуществующие решения нет.**
///
/// `ADR-NNN` в тексте — обещание, что такое решение принято. Ссылка
/// на непринятое читается как принятое.
#[test]
fn every_referenced_decision_exists() {
    let known: BTreeSet<u32> = registry().into_iter().collect();
    let mut bad: Vec<String> = Vec::new();
    for (name, text) in canon_files() {
        for n in numbers_after(&text, "ADR-") {
            if !known.contains(&n) {
                bad.push(format!("docs/{name}: ADR-{n:03}"));
            }
        }
    }
    for n in numbers_after(&read("docs/analysis/10-decisions-full.md"), "ADR-") {
        if !known.contains(&n) {
            bad.push(format!("10-decisions-full.md: ADR-{n:03}"));
        }
    }
    // **Код и данные проверяются наравне с документами.** Первая
    // редакция смотрела только в `docs/`, и четыре решения — 219, 221,
    // 225, 226 — жили одними комментариями в коде и сообщениями
    // коммитов: реестр о них не знал, и никто этого не заметил, пока
    // не пересчитали руками. Ссылка в коде — то же обещание, что
    // и в каноне.
    for (path, text) in sources_and_data() {
        for n in numbers_after(&text, "ADR-") {
            if !known.contains(&n) {
                bad.push(format!("{path}: ADR-{n:03}"));
            }
        }
    }
    bad.sort();
    bad.dedup();
    assert!(
        bad.is_empty(),
        "ссылки на несуществующие решения:\n{}",
        bad.join("\n")
    );
}

/// Все исходники и данные: `crates/**/*.rs` и `data/**/*.ron`.
///
/// Каталоги сборки и чужие рабочие деревья под `.claude/` сюда
/// не попадают: обход начинается с `crates/` и `data/`.
fn sources_and_data() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut items: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        items.sort();
        for p in items {
            if p.is_dir() {
                if p.file_name().map(|n| n == "target").unwrap_or(false) {
                    continue;
                }
                walk(&p, out);
            } else if p
                .extension()
                .map(|e| e == "rs" || e == "ron")
                .unwrap_or(false)
            {
                let rel = p
                    .strip_prefix(root())
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    let mut out = Vec::new();
    walk(&root().join("crates"), &mut out);
    walk(&root().join("data"), &mut out);
    assert!(out.len() > 20, "исходники не нашлись: {} файлов", out.len());
    out
}

/// **В каноне нет ссылок на закрытые вопросы.**
///
/// `CLAUDE.md`: пометка удаляется, текст становится утвердительным,
/// обоснование уходит в ADR — и все входящие ссылки чинятся тем же
/// коммитом. Оставшийся `Q-NN` читается как открытый блокер, которого
/// нет.
///
/// Анализ не проверяется: он ненормативен, и упоминание закрытого
/// вопроса там — история, а не блокер.
#[test]
fn the_canon_never_points_at_a_closed_question() {
    let files = canon_files();
    // Открытые вопросы: пометки живут только в `docs/`.
    let mut open: BTreeSet<u32> = BTreeSet::new();
    for (_, text) in &files {
        for n in numbers_after(text, "[QUESTION Q-") {
            open.insert(n);
        }
    }
    assert!(
        !open.is_empty(),
        "ни одной пометки не нашлось — разбор сломан"
    );

    let mut bad: Vec<String> = Vec::new();
    for (name, text) in &files {
        for n in numbers_after(text, "Q-") {
            if !open.contains(&n) {
                bad.push(format!("docs/{name}: Q-{n}"));
            }
        }
    }
    bad.sort();
    bad.dedup();
    assert!(
        bad.is_empty(),
        "канон ссылается на закрытые вопросы — они читаются как открытые блокеры:\n{}",
        bad.join("\n")
    );
}

/// **Канон `docs/01..NN` пронумерован непрерывно и озаглавлен единообразно.**
///
/// Единственные ненумерованные файлы в корне `docs/` — входной указатель
/// `README.md` и оперативная сводка состояния UI `ui-optical-work.md`
/// (`AGENTS.md`). Все остальные файлы обязаны иметь вид `NN-имя.md` и
/// первый заголовок `# NN — Название`.
#[test]
fn canon_docs_are_numbered_and_titled_consistently() {
    let mut nums: Vec<u32> = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    for (name, text) in canon_files() {
        if name == "README.md" || name == "ui-optical-work.md" {
            continue;
        }
        let Some((prefix, rest)) = name.split_once('-') else {
            bad.push(format!("docs/{name}: ненумерованный файл в корне канона"));
            continue;
        };
        if prefix.len() != 2
            || !prefix.chars().all(|c| c.is_ascii_digit())
            || !rest.ends_with(".md")
        {
            bad.push(format!("docs/{name}: ожидается формат NN-slug.md"));
            continue;
        }
        let n: u32 = prefix.parse().expect("число канона");
        nums.push(n);
        let h1 = text.lines().find(|l| l.starts_with("# ")).unwrap_or("");
        let expected = format!("# {prefix} — ");
        if !h1.starts_with(&expected) {
            bad.push(format!(
                "docs/{name}: заголовок '{h1}' не начинается с '{expected}'"
            ));
        }
    }
    nums.sort_unstable();
    let expected: Vec<u32> = (1..=nums.len() as u32).collect();
    if nums != expected {
        bad.push(format!(
            "нумерация канона нарушена (ожидалось 1..={}, получено {nums:?})",
            nums.len()
        ));
    }
    assert!(
        bad.is_empty(),
        "несогласованность канона:\n{}",
        bad.join("\n")
    );
}

/// **В `docs/analysis/` нет дублей номеров и ненумерованных `.md`-отчётов.**
#[test]
fn analysis_docs_have_unique_numbers_and_no_unnumbered_reports() {
    let dir = root().join("docs/analysis");
    let rd = std::fs::read_dir(&dir).expect("docs/analysis/");
    let mut items: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    items.sort();
    let mut by_num: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut bad: Vec<String> = Vec::new();
    for p in items {
        if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let name = p.file_name().expect("имя").to_string_lossy().into_owned();
        if name == "README.md" {
            continue;
        }
        let Some((prefix, _)) = name.split_once('-') else {
            bad.push(format!(
                "docs/analysis/{name}: отчёт без числового префикса"
            ));
            continue;
        };
        if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_digit()) {
            bad.push(format!(
                "docs/analysis/{name}: неверный числовой префикс '{prefix}'"
            ));
            continue;
        }
        let n: u32 = prefix.parse().expect("номер отчёта");
        by_num.entry(n).or_default().push(name);
    }
    for (n, names) in by_num {
        if names.len() > 1 {
            bad.push(format!("дубль номера {n} в docs/analysis/: {names:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "нарушена нумерация в docs/analysis/:\n{}",
        bad.join("\n")
    );
}

/// **Таблицы в `docs/12-decisions.md` не разорваны пустыми строками.**
#[test]
fn decisions_registry_tables_are_unbroken() {
    let text = read("docs/12-decisions.md");
    let lines: Vec<&str> = text.lines().collect();
    let mut bad: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix('|') else {
            continue;
        };
        let Some(cell) = rest.split('|').next().map(str::trim) else {
            continue;
        };
        if cell.len() == 3 && cell.chars().all(|c| c.is_ascii_digit()) {
            let prev = if i > 0 { lines[i - 1].trim() } else { "" };
            if !prev.starts_with('|') {
                bad.push(format!("строка {}: ADR-{cell} оторван от таблицы", i + 1));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "разорванные таблицы в docs/12-decisions.md:\n{}",
        bad.join("\n")
    );
}

fn documentation_paths() -> Vec<PathBuf> {
    fn collect_md(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut items: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.expect("запись каталога документации").path())
            .collect();
        items.sort();
        for p in items {
            if p.is_dir() {
                collect_md(&p, out);
            } else if p.extension().and_then(|e| e.to_str()) == Some("md") {
                out.push(p);
            }
        }
    }

    let mut files: Vec<PathBuf> = Vec::new();
    for top in ["README.md", "CLAUDE.md", "AGENTS.md"] {
        let p = root().join(top);
        if p.exists() {
            files.push(p);
        }
    }
    collect_md(&root().join("docs"), &mut files);
    files
}

fn markdown_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut fence = None;
    text.lines().enumerate().filter(move |&(_, line)| {
        let trimmed = line.trim_start();
        if let Some((marker, width)) = fence {
            let run = trimmed.bytes().take_while(|&c| c == marker).count();
            if run >= width && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            return false;
        }
        if let Some(marker @ (b'`' | b'~')) = trimmed.bytes().next() {
            let width = trimmed.bytes().take_while(|&c| c == marker).count();
            if width >= 3 {
                fence = Some((marker, width));
                return false;
            }
        }
        true
    })
}

// Ссылки вида [подпись](относительный-путь#якорь), используемые в каноне.
fn markdown_links(line: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = line;
    let mut label = false;
    std::iter::from_fn(move || {
        while let Some(index) = rest.find(['`', '\\', '[', ']']) {
            let marker = rest.as_bytes()[index];
            rest = &rest[index + 1..];
            match marker {
                b'`' => {
                    let width = rest.bytes().take_while(|&c| c == b'`').count() + 1;
                    rest = &rest[width - 1..];
                    let mut candidate = rest;
                    while let Some(i) = candidate.find('`') {
                        let run = candidate[i..].bytes().take_while(|&c| c == b'`').count();
                        candidate = &candidate[i + run..];
                        if run == width {
                            rest = candidate;
                            break;
                        }
                    }
                }
                b'\\' => {
                    if rest.starts_with(|c: char| c.is_ascii_punctuation()) {
                        rest = &rest[1..];
                    }
                }
                b'[' => label = true,
                b']' if std::mem::take(&mut label) => {
                    let Some((target, tail)) =
                        rest.strip_prefix('(').and_then(|s| s.split_once(')'))
                    else {
                        continue;
                    };
                    rest = tail;
                    let target = target.trim();
                    if target.is_empty() || target.contains("://") || target.starts_with("mailto:")
                    {
                        continue;
                    }
                    return Some(target.split_once('#').unwrap_or((target, "")));
                }
                _ => {}
            }
        }
        None
    })
}

fn relative_links(text: &str) -> impl Iterator<Item = (usize, &str, &str)> {
    markdown_lines(text).flat_map(|(index, line)| {
        markdown_links(line).map(move |(path, anchor)| (index + 1, path, anchor))
    })
}

fn generated_artifact(path: &str) -> bool {
    path.trim_start_matches("../").starts_with("out/")
}

/// **Относительные ссылки между документами ведут на существующие файлы.**
#[test]
fn every_relative_markdown_link_resolves() {
    let mut bad: Vec<String> = Vec::new();
    for file in documentation_paths() {
        let text = read_path(&file);
        let parent = file.parent().unwrap_or_else(|| Path::new("."));
        let rel_src = file
            .strip_prefix(root())
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        for (line, path, _) in relative_links(&text) {
            if path.is_empty() || generated_artifact(path) {
                continue;
            }
            if !parent.join(path).exists() {
                bad.push(format!("{rel_src}:{line}: {path}"));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "битые относительные ссылки в документации:\n{}",
        bad.join("\n")
    );
}

#[derive(Debug, PartialEq, Eq)]
struct AnalysisIndexRow {
    number: u32,
    filename: String,
    link: String,
    lines: usize,
}

fn analysis_index_rows(text: &str) -> Vec<AnalysisIndexRow> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.trim().split('|').map(str::trim).collect();
            if fields.len() < 5 {
                return None;
            }
            let number = fields[1]
                .strip_prefix('`')?
                .strip_suffix('`')?
                .parse()
                .ok()?;
            let cell = fields[2];
            let filename = cell.strip_prefix('[')?.split_once(']')?.0.to_owned();
            let link = cell.split_once("](")?.1.split(')').next()?.to_owned();
            let lines = fields[3].parse().ok()?;
            Some(AnalysisIndexRow {
                number,
                filename,
                link,
                lines,
            })
        })
        .collect()
}

fn numbered_analysis_files() -> BTreeMap<u32, PathBuf> {
    let mut result = BTreeMap::new();
    for entry in std::fs::read_dir(root().join("docs/analysis")).expect("docs/analysis/") {
        let path = entry.expect("analysis entry").path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let name = path.file_name().expect("имя").to_string_lossy();
        if let Some((prefix, _)) = name.split_once('-') {
            if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
                let number = prefix.parse().expect("номер отчёта");
                assert!(
                    result.insert(number, path).is_none(),
                    "дубль номера {number}"
                );
            }
        }
    }
    assert!(!result.is_empty(), "архив не найден");
    result
}

#[test]
fn analysis_index_matches_the_actual_archive() {
    let files = numbered_analysis_files();
    let text = read("docs/analysis/README.md");
    let rows = analysis_index_rows(&text);
    let mut by_number = BTreeMap::new();
    let mut bad = Vec::new();
    for row in &rows {
        if by_number.insert(row.number, row).is_some() {
            bad.push(format!("повторная строка индекса {}", row.number));
        }
        let Some(path) = files.get(&row.number) else {
            bad.push(format!("лишняя строка индекса {}", row.number));
            continue;
        };
        let filename = path.file_name().expect("имя").to_string_lossy();
        if row.filename != filename || row.link != filename {
            bad.push(format!(
                "ADR-архив {}: имя '{}' и ссылка '{}' не совпадают с '{}'",
                row.number, row.filename, row.link, filename
            ));
        }
        let actual = read_path(path).lines().count();
        if row.lines != actual {
            bad.push(format!(
                "{filename}: в индексе {} строк, фактически {actual}",
                row.lines
            ));
        }
    }
    for (number, path) in &files {
        if !by_number.contains_key(number) {
            bad.push(format!("нет в индексе: {}", path.display()));
        }
    }

    let min = *files.keys().next().expect("первый отчёт");
    let max = *files.keys().next_back().expect("последний отчёт");
    for expected in [
        format!("Полный числовой реестр отчётов ({min:02}–{max})"),
        format!("диапазон `{min:02}–{max}`"),
        format!("Всего в каталоге: **{}**", files.len()),
    ] {
        if !text.contains(&expected) {
            bad.push(format!("устаревшая сводка индекса: ожидается '{expected}'"));
        }
    }

    let summary = text
        .lines()
        .find(|l| l.starts_with("Всего в каталоге:"))
        .expect("сводка числа отчётов");
    let gaps = summary
        .split("пропуски номеров `")
        .nth(1)
        .and_then(|s| s.split_once('`').map(|(gaps, _)| gaps))
        .unwrap_or("");
    let mut listed_gaps = BTreeSet::new();
    for item in gaps.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (first, last) = item.split_once('–').map_or((item, item), |v| v);
        let first: u32 = first.parse().expect("начало пропуска");
        let last: u32 = last.parse().expect("конец пропуска");
        assert!(first <= last, "обратный диапазон пропусков: {item}");
        listed_gaps.extend(first..=last);
    }
    let actual_gaps: BTreeSet<u32> = (min..=max).filter(|n| !files.contains_key(n)).collect();
    if listed_gaps != actual_gaps {
        bad.push(format!(
            "пропуски в индексе {listed_gaps:?}, фактические {actual_gaps:?}"
        ));
    }
    assert!(
        bad.is_empty(),
        "индекс архива разошёлся с деревом:\n{}",
        bad.join("\n")
    );
}

#[test]
fn analysis_index_section_counts_and_ranges_match_their_rows() {
    let text = read("docs/analysis/README.md");
    let lines: Vec<&str> = text.lines().collect();
    let mut bad = Vec::new();
    let mut covered_rows = 0;
    let mut previous_end = 0;
    for (start, heading) in lines.iter().enumerate() {
        let Some(title) = heading.strip_prefix("### ") else {
            continue;
        };
        let Some(open) = title.rfind(" (") else {
            continue;
        };
        let Some(expected) = title[open + 2..]
            .strip_suffix(')')
            .and_then(|n| n.parse::<usize>().ok())
        else {
            continue;
        };
        let range = title[..open].split(':').next().unwrap_or("");
        let Some((first, last)) = range.split_once('–') else {
            continue;
        };
        let (Ok(first), Ok(last)) = (first.parse::<u32>(), last.parse::<u32>()) else {
            continue;
        };
        let end = (start + 1..lines.len())
            .find(|&i| lines[i].starts_with("### ") || lines[i].starts_with("## "))
            .unwrap_or(lines.len());
        let section = lines[start + 1..end].join("\n");
        let rows = analysis_index_rows(&section);
        covered_rows += rows.len();
        if first <= previous_end || first > last {
            bad.push(format!("пересекающийся или неверный диапазон {range}"));
        }
        previous_end = last;
        if rows.len() != expected {
            bad.push(format!("{range}: указано {expected}, строк {}", rows.len()));
        }
        for row in rows {
            if !(first..=last).contains(&row.number) {
                bad.push(format!(
                    "отчёт {} находится вне раздела {range}",
                    row.number
                ));
            }
        }
    }
    assert_eq!(
        covered_rows,
        analysis_index_rows(&text).len(),
        "в индексе есть записи вне разобранных диапазонов"
    );
    assert!(
        bad.is_empty(),
        "разделы архива не согласованы:\n{}",
        bad.join("\n")
    );
}

#[test]
fn decision_domain_counts_match_their_tables() {
    let text = read("docs/12-decisions.md");
    let mut sections = text
        .split("\n## ")
        .skip(1)
        .filter_map(|s| s.split_once('\n'))
        .map(|(title, body)| (title.trim_end(), body));
    let (title, toc) = sections.next().expect("содержание доменов");
    assert_eq!(title, "Содержание");
    let tables: BTreeMap<_, _> = sections
        .map(|(title, body)| (title, decision_rows(body).len()))
        .filter(|&(_, count)| count != 0)
        .collect();
    let mut listed = BTreeSet::new();
    let mut bad = Vec::new();
    for line in toc.lines().filter(|line| line.starts_with("- [")) {
        let Some((title, rest)) = line[3..].split_once("](#") else {
            bad.push(format!("неверная строка содержания: {line}"));
            continue;
        };
        if !listed.insert(title) {
            bad.push(format!("повтор домена в содержании: {title}"));
        }
        let Some(expected) = rest
            .rsplit_once(") (")
            .and_then(|(_, n)| n.strip_suffix(')')?.parse::<usize>().ok())
        else {
            bad.push(format!("не указан счётчик домена: {title}"));
            continue;
        };
        let Some(&actual) = tables.get(title) else {
            bad.push(format!("нет таблицы домена: {title}"));
            continue;
        };
        if actual != expected {
            bad.push(format!("{title}: указано {expected}, фактически {actual}"));
        }
    }
    for title in tables.keys() {
        if !listed.contains(title) {
            bad.push(format!("нет в содержании: {title}"));
        }
    }
    assert_eq!(
        tables.values().sum::<usize>(),
        decision_rows(&text).len(),
        "в реестре есть решения вне уникальных доменов"
    );
    assert!(
        bad.is_empty(),
        "счётчики доменов ADR устарели:\n{}",
        bad.join("\n")
    );
}

fn markdown_slug(title: &str) -> String {
    let mut text = String::new();
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                for c in chars.by_ref() {
                    if c == '>' {
                        break;
                    }
                }
            }
            ']' if chars.peek() == Some(&'(') => {
                chars.next();
                for c in chars.by_ref() {
                    if c == ')' {
                        break;
                    }
                }
            }
            '[' | '`' | '*' | '~' => {}
            '\\' => {
                if let Some(c) = chars.next() {
                    text.push(c);
                }
            }
            _ => text.push(c),
        }
    }
    text.trim()
        .chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c)
            } else if c.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

fn markdown_anchors(text: &str) -> BTreeSet<String> {
    let mut explicit = BTreeSet::new();
    let mut generated = BTreeSet::new();
    let mut next_suffix = BTreeMap::new();
    for (_, line) in markdown_lines(text) {
        let trimmed = line.trim_start();
        for marker in ["<a id=\"", "<a name=\""] {
            let mut rest = line;
            while let Some((_, after)) = rest.split_once(marker) {
                if let Some((id, _)) = after.split_once('"') {
                    explicit.insert(id.to_owned());
                }
                rest = after;
            }
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if !(1..=6).contains(&level) || !trimmed[level..].starts_with(char::is_whitespace) {
            continue;
        }
        let title = trimmed[level..].trim();
        let slug = markdown_slug(title);
        if generated.insert(slug.clone()) {
            continue;
        }
        let suffix = next_suffix.entry(slug.clone()).or_insert(1);
        while !generated.insert(format!("{slug}-{suffix}")) {
            *suffix += 1;
        }
        *suffix += 1;
    }
    generated.extend(explicit);
    generated
}

#[test]
fn local_markdown_anchors_resolve() {
    let mut cache = BTreeMap::<PathBuf, BTreeSet<String>>::new();
    let mut bad = Vec::new();
    for file in documentation_paths() {
        let text = read_path(&file);
        let parent = file.parent().expect("родитель документа");
        let source = file
            .strip_prefix(root())
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        for (line, path, anchor) in relative_links(&text) {
            if anchor.is_empty() || generated_artifact(path) {
                continue;
            }
            let destination = if path.is_empty() {
                file.clone()
            } else {
                parent.join(path)
            };
            if destination.extension().and_then(|e| e.to_str()) != Some("md")
                || !destination.is_file()
            {
                continue;
            }
            let anchors = cache
                .entry(destination.clone())
                .or_insert_with(|| markdown_anchors(&read_path(&destination)));
            if !anchors.contains(anchor) {
                bad.push(format!("{source}:{line}: {path}#{anchor}"));
            }
        }
    }
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "битые Markdown-якоря:\n{}", bad.join("\n"));
}

#[test]
fn markdown_checks_ignore_examples_and_handle_colliding_anchors() {
    let text = concat!(
        "~~~~md\n",
        "~~~\n# Hidden\n[example](#missing)\n```\n~~~~\n",
        "# Раздел\n# Раздел-1\n# Раздел\n",
        "<a id=\"explicit\"></a>\n",
        "``[code](#missing) ` `` [ссылка с `кодом`](#раздел-2)\n",
        "\\[escaped](#missing) [other](other.md#explicit)\n",
    );
    assert_eq!(
        relative_links(text).collect::<Vec<_>>(),
        [(11, "", "раздел-2"), (12, "other.md", "explicit")]
    );
    assert_eq!(
        markdown_anchors(text),
        ["explicit", "раздел", "раздел-1", "раздел-2"]
            .map(String::from)
            .into()
    );
}
