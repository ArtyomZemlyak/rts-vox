//! Загрузка контента: RON плюс `.vox`.
//!
//! **Ванильный контент и мод — один и тот же путь.** `data/` это такой
//! же пак, как `mods/что-нибудь/`, и грузится тем же `load_pack`.
//! Если бы у ванили был свой путь, «мод работает как ванильный контент»
//! проверялось бы только на словах, а расходились бы они на первом же
//! поле, которое загрузчик мода не умеет.
//!
//! Формат — RON (ADR-008): человекочитаемый, с типами, без отступов
//! как синтаксиса.

use crate::{MatDef, PartTag, Registry, RegistryError};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

const MAX_RON_FILE: usize = 1 << 20;

#[derive(Debug)]
pub enum LoadError {
    Io(String, std::io::Error),
    TooBig(String, usize),
    Ron(String, String),
    Registry(String, RegistryError),
    Vox(String, crate::vox::VoxError),
    /// Путь из данных выходит за пределы пака. Пак приходит от игрока,
    /// и `../../../etc/passwd` в поле `model` — это не опечатка.
    Escape(String),
    /// Ядро вне тома: юнит без ядра неубиваем (`docs/05-units.md`).
    CoreOutside(String),
    /// В томе нет ни одного воксела ядра.
    NoCore(String),
    WeaponPath(String),
    LoadPath(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(w, e) => write!(f, "{w}: {e}"),
            LoadError::TooBig(w, limit) => write!(f, "{w}: file exceeds {limit} bytes"),
            LoadError::Ron(w, e) => write!(f, "{w}: разбор RON: {e}"),
            LoadError::Registry(w, e) => write!(f, "{w}: реестр: {e:?}"),
            LoadError::Vox(w, e) => write!(f, "{w}: разбор .vox: {e:?}"),
            LoadError::Escape(w) => write!(f, "{w}: путь выходит за пределы пака"),
            LoadError::CoreOutside(w) => write!(f, "{w}: ядро вне тома"),
            LoadError::NoCore(w) => write!(f, "{w}: в томе нет ядра"),
            LoadError::WeaponPath(w) => write!(f, "{w}: неверный путь орудия"),
            LoadError::LoadPath(w) => write!(f, "{w}: неверная геометрия ходовой"),
        }
    }
}

/// Файл материалов пака.
#[derive(Debug, Deserialize)]
pub struct MaterialsFile {
    pub materials: Vec<MatDef>,
}

/// Юнит как он описан в данных. Ни строчки кода: модель, раскраска,
/// ядро.
#[derive(Debug, Deserialize)]
pub struct UnitDef {
    pub name: String,
    /// Путь к `.vox` относительно корня пака.
    pub model: String,
    /// Что означает каждый номер цвета модели.
    pub palette: Vec<(u8, PartTag)>,
    /// Размер куба ядра в вокселях. Само положение ядра берётся из
    /// модели: это воксели, помеченные `Core`.
    pub core_size: u8,
    /// Up to eight alternative barrels: (local min, exclusive max, axis).
    /// Old packs keep the role-only subsystem rule when omitted.
    #[serde(default)]
    pub weapon_paths: Vec<([u8; 3], [u8; 3], u8)>,
    #[serde(default)]
    pub load_paths: Vec<([u8; 3], [u8; 3], u8)>,
}

/// Юнит, готовый к сборке в движковый том.
#[derive(Debug, Clone)]
pub struct UnitModel {
    pub name: String,
    pub nx: u8,
    pub ny: u8,
    pub nz: u8,
    pub core_size: u8,
    pub weapon_paths: Vec<([u8; 3], [u8; 3], u8)>,
    pub load_paths: Vec<([u8; 3], [u8; 3], u8)>,
    /// `(x, y, z, метка)`. Пустые воксели отсутствуют.
    pub voxels: Vec<(u8, u8, u8, PartTag)>,
}

impl UnitModel {
    pub fn solid_count(&self) -> usize {
        self.voxels.len()
    }
}

/// Загруженный пак: набор материалов и набор юнитов.
pub struct Pack {
    pub name: String,
    pub materials: Vec<MatDef>,
    pub units: Vec<UnitModel>,
}

/// Разрешить путь из данных внутри пака. Ни `..`, ни корня, ни
/// префикса диска.
fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, LoadError> {
    // Apply the same rules on every host, including Windows path syntax in
    // manifests inspected on Unix. Reject Win32's trailing dot/space aliases.
    let portable = rel.replace('\\', "/");
    let path = Path::new(&portable);
    if rel.is_empty()
        || rel.contains([':', '\0'])
        || portable.split('/').any(|part| part.ends_with(['.', ' ']))
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(LoadError::Escape(rel.to_owned()));
    }
    contained_path(root, &root.join(path))
}

fn path_io(path: &Path, error: io::Error) -> LoadError {
    LoadError::Io(path.display().to_string(), error)
}

fn contained_path(root: &Path, path: &Path) -> Result<PathBuf, LoadError> {
    let resolved = path.canonicalize().map_err(|e| path_io(path, e))?;
    if resolved.starts_with(root) {
        Ok(resolved)
    } else {
        Err(LoadError::Escape(path.display().to_string()))
    }
}

fn optional_path(root: &Path, name: &str) -> Result<Option<PathBuf>, LoadError> {
    let path = root.join(name);
    match fs::symlink_metadata(&path) {
        Ok(_) => contained_path(root, &path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(path_io(&path, e)),
    }
}

fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, LoadError> {
    let not_file = || {
        path_io(
            path,
            io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file"),
        )
    };
    // Reject special files before open, which can block on a FIFO.
    if !path.metadata().map_err(|e| path_io(path, e))?.is_file() {
        return Err(not_file());
    }
    let file = File::open(path).map_err(|e| path_io(path, e))?;
    let metadata = file.metadata().map_err(|e| path_io(path, e))?;
    if !metadata.is_file() {
        return Err(not_file());
    }
    let too_big = || LoadError::TooBig(path.display().to_string(), limit);
    if metadata.len() > limit as u64 {
        return Err(too_big());
    }
    // The file may grow after metadata was read. Keep the read bounded too.
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| path_io(path, e))?;
    if bytes.len() > limit {
        return Err(too_big());
    }
    Ok(bytes)
}

/// Загрузить пак из каталога.
///
/// Обход каталога с юнитами идёт **по отсортированному списку имён**,
/// а не в порядке файловой системы: порядок каталога различается между
/// машинами, а порядок юнитов задаёт их номера в флоте.
pub fn load_pack(dir: &Path) -> Result<Pack, LoadError> {
    let name = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string());

    let root = dir.canonicalize().map_err(|e| path_io(dir, e))?;
    let materials = if let Some(mats_path) = optional_path(&root, "materials.ron")? {
        let bytes = read_file(&mats_path, MAX_RON_FILE)?;
        let text = String::from_utf8_lossy(&bytes);
        let f: MaterialsFile = ron::from_str(&text)
            .map_err(|e| LoadError::Ron(mats_path.display().to_string(), e.to_string()))?;
        f.materials
    } else {
        Vec::new()
    };

    let mut ron_files: Vec<PathBuf> = Vec::new();
    if let Some(units_dir) = optional_path(&root, "units")?.filter(|p| p.is_dir()) {
        let rd = std::fs::read_dir(&units_dir)
            .map_err(|e| LoadError::Io(units_dir.display().to_string(), e))?;
        for e in rd {
            let e = e.map_err(|e| LoadError::Io(units_dir.display().to_string(), e))?;
            let p = e.path();
            if p.extension().map(|x| x == "ron").unwrap_or(false) {
                ron_files.push(p);
            }
        }
    }
    ron_files.sort();

    let mut units = Vec::new();
    for p in ron_files {
        let where_ = p.display().to_string();
        let bytes = read_file(&contained_path(&root, &p)?, MAX_RON_FILE)?;
        let text = String::from_utf8_lossy(&bytes);
        let def: UnitDef =
            ron::from_str(&text).map_err(|e| LoadError::Ron(where_.clone(), e.to_string()))?;
        let model_path = safe_join(&root, &def.model)?;
        let bytes = read_file(&model_path, crate::vox::MAX_FILE)?;
        let vm = crate::vox::read(&bytes)
            .map_err(|e| LoadError::Vox(model_path.display().to_string(), e))?;
        units.push(build_unit(&where_, def, vm)?);
    }

    Ok(Pack {
        name,
        materials,
        units,
    })
}

/// Собрать модель юнита из описания и `.vox`.
///
/// Положение ядра здесь **не считается**. Оно выводится из разметки уже
/// на стороне движка (`UnitBody::seat_core`), и это единственное место,
/// где правило живёт: пока их было два — число в коде и разметка
/// в данных, — зашитый танк и загруженный получали разные ядра, оба
/// верные и разные (ADR-115). Загрузчик проверяет только, что ядро
/// вообще есть: юнит без ядра неубиваем.
fn build_unit(
    where_: &str,
    def: UnitDef,
    vm: crate::vox::VoxModel,
) -> Result<UnitModel, LoadError> {
    if vm.nx > u8::MAX as u32 || vm.ny > u8::MAX as u32 || vm.nz > u8::MAX as u32 {
        return Err(LoadError::Vox(
            where_.to_string(),
            crate::vox::VoxError::Size(vm.nx, vm.ny, vm.nz),
        ));
    }
    let mut voxels = Vec::with_capacity(vm.voxels.len());
    let size = [vm.nx, vm.ny, vm.nz];
    for (paths, load) in [(&def.weapon_paths, false), (&def.load_paths, true)] {
        if paths.len() > 8
            || paths.iter().any(|(min, max, axis)| {
                *axis >= 3 || (0..3).any(|a| min[a] >= max[a] || u32::from(max[a]) > size[a])
            })
        {
            return Err(if load {
                LoadError::LoadPath(where_.to_string())
            } else {
                LoadError::WeaponPath(where_.to_string())
            });
        }
    }
    let mut has_core = false;
    for &(x, y, z, colour) in &vm.voxels {
        let tag = crate::vox::tag_at(&def.palette, colour);
        has_core |= tag == PartTag::Core;
        voxels.push((x, y, z, tag));
    }
    if !has_core {
        return Err(LoadError::NoCore(where_.to_string()));
    }
    let cs = def.core_size.max(1);
    if cs as u32 > vm.nx || cs as u32 > vm.ny || cs as u32 > vm.nz {
        return Err(LoadError::CoreOutside(where_.to_string()));
    }
    // Порядок вокселей задаёт порядок сборки тома, значит и всё, что
    // из него считается. Файл этот порядок задавать не должен.
    voxels.sort_by_key(|&(x, y, z, _)| (z, y, x));
    Ok(UnitModel {
        name: def.name,
        nx: vm.nx as u8,
        ny: vm.ny as u8,
        nz: vm.nz as u8,
        core_size: cs,
        weapon_paths: def.weapon_paths,
        load_paths: def.load_paths,
        voxels,
    })
}

/// Сложить паки в один реестр материалов. Порядок паков задаёт только
/// сообщение об ошибке: столкновение номеров — ошибка загрузки, а не
/// «последний побеждает» (ADR-028).
/// Разобрать файл материалов из текста.
///
/// Без ввода-вывода: этим пользуются и тесты, и тот, кто подшил
/// `data/materials.ron` в двоичный файл через `include_str!`.
/// Реестр материалов нужен экономике — плотность решает, сколько
/// материи в вокселе (ADR-230), — и тянуть ради этого разбор RON
/// в каждый крейт было бы лишней зависимостью.
pub fn materials_from_ron(s: &str) -> Result<Registry, LoadError> {
    let f: MaterialsFile =
        ron::from_str(s).map_err(|e| LoadError::Ron("materials.ron".into(), e.to_string()))?;
    let mut r = Registry::new();
    for m in f.materials {
        r.insert(m)
            .map_err(|e| LoadError::Registry("materials.ron".into(), e))?;
    }
    Ok(r)
}

pub fn merge_materials(packs: &[Pack]) -> Result<Registry, LoadError> {
    let mut r = Registry::new();
    for p in packs {
        for m in &p.materials {
            r.insert(*m)
                .map_err(|e| LoadError::Registry(p.name.clone(), e))?;
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "rts-vox-pack-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn pack_checks_file_sizes_before_decoding() {
        let dir = TestDir::new();
        let materials = dir.0.join("materials.ron");
        fs::write(&materials, "(materials: [])").unwrap();
        assert!(load_pack(&dir.0).unwrap().materials.is_empty());
        assert_eq!(read_file(&materials, 15).unwrap(), b"(materials: [])");
        File::options()
            .write(true)
            .open(materials)
            .unwrap()
            .set_len(MAX_RON_FILE as u64 + 1)
            .unwrap();
        assert!(matches!(
            load_pack(&dir.0),
            Err(LoadError::TooBig(_, MAX_RON_FILE))
        ));

        fs::remove_file(dir.0.join("materials.ron")).unwrap();
        fs::create_dir(dir.0.join("units")).unwrap();
        fs::write(
            dir.0.join("units/tank.ron"),
            include_bytes!("../../../data/units/tank.ron"),
        )
        .unwrap();
        let model = dir.0.join("units/tank.vox");
        fs::write(&model, include_bytes!("../../../data/units/tank.vox")).unwrap();
        assert_eq!(load_pack(&dir.0).unwrap().units.len(), 1);
        File::options()
            .write(true)
            .open(model)
            .unwrap()
            .set_len(crate::vox::MAX_FILE as u64 + 1)
            .unwrap();
        assert!(matches!(
            load_pack(&dir.0),
            Err(LoadError::TooBig(_, crate::vox::MAX_FILE))
        ));
    }

    #[test]
    fn manifest_paths_reject_traversal_and_windows_aliases() {
        let dir = TestDir::new();
        let root = dir.0.canonicalize().unwrap();
        for path in [
            "",
            "../x.vox",
            r"..\x.vox",
            "/x.vox",
            r"C:x.vox",
            r"C:\x.vox",
            r"\\host\share\x.vox",
            "x.vox:stream",
            "x\0.vox",
            "dir/.. /x.vox",
        ] {
            assert!(
                matches!(safe_join(&root, path), Err(LoadError::Escape(_))),
                "{path:?}"
            );
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn pack_directories_and_models_cannot_resolve_outside_root() {
        let dir = TestDir::new();
        let pack = dir.0.join("pack");
        let outside = dir.0.join("pack-neighbor");
        fs::create_dir(&pack).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("tank.vox"), b"outside").unwrap();
        let link = pack.join("units");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(windows)]
        {
            let result = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let root = pack.canonicalize().unwrap();
        assert!(matches!(
            safe_join(&root, "units/tank.vox"),
            Err(LoadError::Escape(_))
        ));
        assert!(matches!(load_pack(&pack), Err(LoadError::Escape(_))));
    }

    #[cfg(unix)]
    #[test]
    fn pack_file_symlinks_must_stay_inside_root() {
        let dir = TestDir::new();
        let pack = dir.0.join("pack");
        fs::create_dir(&pack).unwrap();
        let materials = pack.join("materials.ron");
        let inside = pack.join("inside.ron");
        fs::write(&inside, "(materials: [])").unwrap();
        std::os::unix::fs::symlink(inside, &materials).unwrap();
        assert!(load_pack(&pack).unwrap().materials.is_empty());
        fs::remove_file(&materials).unwrap();
        let outside = dir.0.join("outside.ron");
        fs::write(&outside, "(materials: [])").unwrap();
        std::os::unix::fs::symlink(outside, &materials).unwrap();
        assert!(matches!(load_pack(&pack), Err(LoadError::Escape(_))));
    }

    #[test]
    fn weapon_paths_load_from_data_and_invalid_geometry_is_refused() {
        let text = include_str!("../../../data/units/tank.ron");
        let model = crate::vox::read(include_bytes!("../../../data/units/tank.vox")).unwrap();
        let def: UnitDef = ron::from_str(text).unwrap();
        let built = build_unit("tank", def, model.clone()).unwrap();
        assert_eq!(built.weapon_paths, vec![([34, 21, 13], [60, 26, 18], 0)]);
        assert_eq!(built.load_paths.len(), 2);
        for bad in [
            ([0; 3], [1; 3], 3),
            ([0; 3], [255; 3], 0),
            ([2; 3], [1; 3], 0),
        ] {
            let mut def: UnitDef = ron::from_str(text).unwrap();
            def.weapon_paths = vec![bad];
            assert!(matches!(
                build_unit("bad", def, model.clone()),
                Err(LoadError::WeaponPath(_))
            ));
            let mut def: UnitDef = ron::from_str(text).unwrap();
            def.load_paths = vec![bad];
            assert!(matches!(
                build_unit("bad", def, model.clone()),
                Err(LoadError::LoadPath(_))
            ));
        }
        let legacy: UnitDef =
            ron::from_str(r#"(name: "legacy", model: "x.vox", palette: [], core_size: 1)"#)
                .unwrap();
        assert!(legacy.weapon_paths.is_empty());
        assert!(legacy.load_paths.is_empty());
    }
}
