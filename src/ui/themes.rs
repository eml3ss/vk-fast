//! Read the theme catalog once, before opening the first window. Keep the
//! shipped JSON as a fallback for read-only installs and invalid local files.
//! Themes made in the theme editor join the catalog at once and are written
//! to their own files in the background.
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError, RwLock},
};

use serde::{Deserialize, Serialize};

use crate::{i18n::Language, ui::palette::Palette};

const MAX_BYTES: u64 = 32 * 1024;
const TEMPLATES: [(&str, &str); 9] = [
    ("dark.json", include_str!("../../assets/themes/dark.json")),
    ("oled.json", include_str!("../../assets/themes/oled.json")),
    (
        "graphite.json",
        include_str!("../../assets/themes/graphite.json"),
    ),
    (
        "midnight.json",
        include_str!("../../assets/themes/midnight.json"),
    ),
    ("light.json", include_str!("../../assets/themes/light.json")),
    (
        "kanagawa.json",
        include_str!("../../assets/themes/kanagawa.json"),
    ),
    (
        "catppuccin.json",
        include_str!("../../assets/themes/catppuccin.json"),
    ),
    (
        "tokyo-night.json",
        include_str!("../../assets/themes/tokyo-night.json"),
    ),
    (
        "rose-pine.json",
        include_str!("../../assets/themes/rose-pine.json"),
    ),
];

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    name: Names,
    pub palette: Palette,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Names {
    ru: String,
    en: String,
}

impl Definition {
    /// A theme named `name` in both languages.
    pub fn new(id: String, name: &str, palette: Palette) -> Self {
        let name = name.trim().to_owned();
        Self {
            id,
            name: Names {
                ru: name.clone(),
                en: name,
            },
            palette: palette.as_theme(),
        }
    }

    /// This theme renamed to `name` in both languages, unless that is
    /// already its name in `language` (then both names are kept).
    pub fn renamed(mut self, name: &str, language: Language) -> Self {
        let name = name.trim();
        if self.title(language) != name {
            self.name = Names {
                ru: name.to_owned(),
                en: name.to_owned(),
            };
        }
        self
    }

    pub fn title(&self, language: Language) -> &str {
        // These names are user data, not UI strings to register in diagnostics.
        match language {
            Language::Russian => self.name.ru.trim(),
            Language::English => self.name.en.trim(),
        }
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let theme: Self = serde_json::from_slice(bytes).ok()?;
        (valid_id(&theme.id)
            && [&theme.name.ru, &theme.name.en]
                .into_iter()
                .all(|name| valid_name(name))
            && theme.palette.valid_tones())
        .then_some(theme)
    }
}

/// A theme name that reads in a card: not empty, at most 80 characters.
pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

static BUNDLED: LazyLock<[Definition; TEMPLATES.len()]> = LazyLock::new(|| {
    TEMPLATES.map(|(_, json)| Definition::parse(json.as_bytes()).expect("Valid bundled theme"))
});
static BUNDLED_CATALOG: LazyLock<Vec<&'static Definition>> =
    LazyLock::new(|| BUNDLED.iter().collect());
/// Empty until [`initialize`]: the shipped themes stand in. A theme saved in
/// the editor is leaked into it (a few hundred bytes a save), so every
/// `&'static` handed out stays valid and a `Theme` keeps its index.
static CATALOG: RwLock<Vec<&'static Definition>> = RwLock::new(Vec::new());
/// The file each theme read from disk or saved in the editor lives in.
static PATHS: LazyLock<Mutex<HashMap<String, PathBuf>>> = LazyLock::new(Default::default);
/// One theme file written at a time, in the order they were saved.
static WRITING: Mutex<()> = Mutex::new(());

fn with_catalog<R>(read: impl FnOnce(&[&'static Definition]) -> R) -> R {
    let catalog = CATALOG.read().unwrap_or_else(PoisonError::into_inner);
    if catalog.is_empty() {
        read(&BUNDLED_CATALOG)
    } else {
        read(&catalog)
    }
}

pub fn count() -> usize {
    with_catalog(<[_]>::len)
}

pub fn get(index: usize) -> &'static Definition {
    with_catalog(|catalog| catalog.get(index).copied().unwrap_or(&BUNDLED[0]))
}

pub fn position(id: &str) -> Option<usize> {
    with_catalog(|catalog| catalog.iter().position(|theme| theme.id == id))
}

/// Put `theme` in the catalog: in place of the theme with its id, or among
/// the other added themes in the order of their ids. Returns its index; the
/// indexes after a new theme move up by one.
#[cfg_attr(test, allow(dead_code))]
pub fn upsert(theme: Definition) -> usize {
    let mut catalog = CATALOG.write().unwrap_or_else(PoisonError::into_inner);
    if catalog.is_empty() {
        catalog.clone_from(&BUNDLED_CATALOG);
    }
    insert_into(&mut catalog, Box::leak(Box::new(theme)))
}

fn insert_into(catalog: &mut Vec<&'static Definition>, theme: &'static Definition) -> usize {
    if let Some(index) = catalog.iter().position(|old| old.id == theme.id) {
        catalog[index] = theme;
        return index;
    }
    let index = BUNDLED.len().min(catalog.len())
        + catalog
            .iter()
            .skip(BUNDLED.len())
            .take_while(|old| old.id < theme.id)
            .count();
    catalog.insert(index, theme);
    index
}

/// Read the themes folder again in the background, as at startup, so themes
/// added, changed or removed by hand show without a restart. `done` gets the
/// new catalog for [`replace`]; nothing if the folder could not be read.
#[cfg_attr(test, allow(dead_code))]
pub fn reload(done: impl FnOnce(Vec<Definition>) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("vk-fast-theme-reload".into())
        .spawn(move || {
            // After any theme file still being written or deleted.
            let loaded = {
                let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
                crate::storage::app_paths::config_dir().and_then(|config| load_at(&config))
            };
            match loaded {
                Ok(catalog) => done(catalog),
                Err(_) => crate::diagnostics::event("appearance", "themes not reloaded"),
            }
        });
    if spawned.is_err() {
        crate::diagnostics::event("appearance", "themes not reloaded");
    }
}

/// Watch the themes folder: `changed` hears of every theme file added,
/// changed, renamed or removed there, by hand or by the editor, as the
/// system reports it (no polling). Dropping the watcher stops it.
#[cfg_attr(test, allow(dead_code))]
pub fn watch(changed: impl Fn() + Send + 'static) -> Option<notify::RecommendedWatcher> {
    let watcher = crate::storage::app_paths::config_dir()
        .map_err(notify::Error::io)
        .and_then(|config| watch_at(&config.join("themes"), changed));
    if watcher.is_err() {
        crate::diagnostics::event("appearance", "themes folder not watched");
    }
    watcher.ok()
}

fn watch_at(
    directory: &Path,
    changed: impl Fn() + Send + 'static,
) -> notify::Result<notify::RecommendedWatcher> {
    use notify::Watcher;
    fs::create_dir_all(directory).map_err(notify::Error::io)?;
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| touches_theme(&event)) {
            changed();
        }
    })?;
    watcher.watch(directory, notify::RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

/// A change to a theme file. Reading the themes (opening, access times) is
/// not one, or every reload would start the next; the editor's temporary
/// files count only once renamed to their `.json`.
fn touches_theme(event: &notify::Event) -> bool {
    use notify::{EventKind, event::ModifyKind};
    if event.need_rescan() {
        return true;
    }
    matches!(
        event.kind,
        EventKind::Any
            | EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Name(_))
    ) && event.paths.iter().any(|path| {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    })
}

/// Put a catalog read by [`reload`] in place of the current one. Themes that
/// did not change keep their place in memory; only new or changed ones are
/// leaked. Indexes may move: look a kept `Theme` up again by its id.
#[cfg_attr(test, allow(dead_code))]
pub fn replace(loaded: Vec<Definition>) {
    let mut catalog = CATALOG.write().unwrap_or_else(PoisonError::into_inner);
    let current = if catalog.is_empty() {
        BUNDLED_CATALOG.clone()
    } else {
        catalog.clone()
    };
    *catalog = merge(&current, loaded);
}

fn merge(current: &[&'static Definition], loaded: Vec<Definition>) -> Vec<&'static Definition> {
    loaded
        .into_iter()
        .map(|theme| {
            current
                .iter()
                .copied()
                .find(|old| **old == theme)
                .unwrap_or_else(|| Box::leak(Box::new(theme)))
        })
        .collect()
}

/// Take the user's theme `id` out of the catalog; the shipped ones stay.
/// The indexes after it move down by one.
#[cfg_attr(test, allow(dead_code))]
pub fn remove(id: &str) -> bool {
    let mut catalog = CATALOG.write().unwrap_or_else(PoisonError::into_inner);
    if catalog.is_empty() {
        catalog.clone_from(&BUNDLED_CATALOG);
    }
    remove_from(&mut catalog, id)
}

fn remove_from(catalog: &mut Vec<&'static Definition>, id: &str) -> bool {
    if builtin_id(id) {
        return false;
    }
    let before = catalog.len();
    catalog.retain(|theme| theme.id != id);
    catalog.len() != before
}

/// Delete the file of the user's theme `id` in the background. `done` hears
/// whether it is gone.
#[cfg_attr(test, allow(dead_code))]
pub fn delete(id: &str, done: impl FnOnce(bool) + Send + 'static) {
    let id = id.to_owned();
    let spawned = std::thread::Builder::new()
        .name("vk-fast-theme-delete".into())
        .spawn(move || {
            let deleted = delete_file(&id).is_ok();
            crate::diagnostics::event(
                "appearance",
                if deleted {
                    "theme file deleted"
                } else {
                    "theme file not deleted"
                },
            );
            done(deleted);
        });
    if spawned.is_err() {
        crate::diagnostics::event("appearance", "theme file not deleted");
    }
}

fn delete_file(id: &str) -> io::Result<()> {
    if builtin_id(id) {
        return Err(io::Error::other("A shipped theme"));
    }
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let path = PATHS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(id)
        .ok_or_else(|| io::Error::other("Unknown theme file"))?;
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            // Still there: an edit can write it again.
            PATHS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id.to_owned(), path);
            Err(error)
        }
        _ => Ok(()),
    }
}

/// A new theme's id from its `name`: Latin letters and digits (Cyrillic
/// spelled out in Latin), words joined by hyphens, not taken by any theme.
pub fn new_id(name: &str) -> String {
    let mut base = String::new();
    for character in name.trim().chars().flat_map(char::to_lowercase) {
        let latin = match character {
            'a'..='z' | '0'..='9' => {
                base.push(character);
                continue;
            }
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'ё' | 'э' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' | 'ы' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ъ' | 'ь' => "",
            'ю' => "yu",
            'я' => "ya",
            _ => "-",
        };
        if latin != "-" || !base.is_empty() && !base.ends_with('-') {
            base.push_str(latin);
        }
    }
    base.truncate(48);
    let base = base.trim_end_matches('-');
    let base = if base.is_empty() { "theme" } else { base };
    let taken = |id: &str| position(id).is_some() || builtin_id(id);
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|number| format!("{base}-{number}"))
        .find(|id| !taken(id))
        .unwrap_or_default()
}

/// Write `theme` to its file in the background: the one it was read from or
/// last saved to, or a new `<id>.json` next to the other themes. `done`
/// hears whether it was written.
#[cfg_attr(test, allow(dead_code))]
pub fn save(theme: &Definition, done: impl FnOnce(bool) + Send + 'static) {
    let theme = theme.clone();
    let spawned = std::thread::Builder::new()
        .name("vk-fast-theme-save".into())
        .spawn(move || {
            let saved = crate::storage::app_paths::config_dir()
                .and_then(|config| save_at(&config.join("themes"), &theme))
                .is_ok();
            crate::diagnostics::event(
                "appearance",
                if saved {
                    "theme file saved"
                } else {
                    "theme file not saved"
                },
            );
            done(saved);
        });
    if spawned.is_err() {
        crate::diagnostics::event("appearance", "theme file not saved");
    }
}

fn save_at(directory: &Path, theme: &Definition) -> io::Result<()> {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut json = serde_json::to_vec_pretty(theme).map_err(io::Error::other)?;
    json.push(b'\n');
    fs::create_dir_all(directory)?;
    let known = PATHS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&theme.id)
        .cloned()
        .filter(|path| path.parent() == Some(directory));
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&json)?;
    file.as_file().sync_all()?;
    let path = if let Some(path) = known {
        // An edit replaces the whole file at once.
        file.persist(&path).map_err(|error| error.error)?;
        path
    } else {
        // A new theme never takes another file's place.
        let mut number = 1;
        loop {
            let name = if number == 1 {
                format!("{}.json", theme.id)
            } else {
                format!("{}-{number}.json", theme.id)
            };
            let path = directory.join(name);
            match file.persist_noclobber(&path) {
                Ok(_) => break path,
                Err(error)
                    if error.error.kind() == io::ErrorKind::AlreadyExists && number < 100 =>
                {
                    file = error.file;
                    number += 1;
                }
                Err(error) => return Err(error.error),
            }
        }
    };
    PATHS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(theme.id.clone(), path);
    Ok(())
}

pub fn original_dark() -> &'static Palette {
    &BUNDLED[0].palette
}

pub fn builtin_id(id: &str) -> bool {
    BUNDLED.iter().any(|theme| theme.id == id)
}

pub fn initialize() {
    let mut catalog = CATALOG.write().unwrap_or_else(PoisonError::into_inner);
    if !catalog.is_empty() {
        return;
    }
    let loaded = crate::storage::app_paths::config_dir()
        .and_then(|config| load_at(&config))
        .unwrap_or_else(|_| {
            crate::diagnostics::event("appearance", "theme catalog unavailable; using defaults");
            BUNDLED.to_vec()
        });
    *catalog = loaded
        .into_iter()
        .map(|theme| &*Box::leak(Box::new(theme)))
        .collect();
}

fn load_at(config: &Path) -> io::Result<Vec<Definition>> {
    let directory = config.join("themes");
    fs::create_dir_all(&directory)?;
    if !fs::symlink_metadata(&directory)?.is_dir() {
        return Err(io::Error::other("Invalid themes directory"));
    }
    let mut paths: Vec<_> = fs::read_dir(&directory)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        })
        .collect();
    paths.sort_unstable();

    let mut catalog = BUNDLED.to_vec();
    let mut seen = HashSet::new();
    let mut skipped = 0;
    let mut files = HashMap::new();
    for path in paths {
        let Some(theme) = read_theme(&path).filter(|theme| seen.insert(theme.id.clone())) else {
            skipped += 1;
            continue;
        };
        files.insert(theme.id.clone(), path);
        if let Some(index) = BUNDLED.iter().position(|builtin| builtin.id == theme.id) {
            catalog[index] = theme;
        } else {
            catalog.push(theme);
        }
    }
    // Keep the built-ins in their original order, independent of their names.
    catalog[BUNDLED.len()..].sort_unstable_by(|left, right| left.id.cmp(&right.id));

    let mut install_failed = 0;
    for ((filename, json), theme) in TEMPLATES.iter().zip(BUNDLED.iter()) {
        if !seen.contains(&theme.id) && install_template(&directory.join(filename), json).is_err() {
            install_failed += 1;
        }
    }
    // What was read now is where this folder's themes live: a file removed
    // by hand no longer has a path.
    let mut known = PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    known.retain(|_, path| path.parent() != Some(directory.as_path()));
    known.extend(files);
    drop(known);
    if skipped != 0 || install_failed != 0 {
        crate::diagnostics::event(
            "appearance",
            &format!("themes skipped={skipped} defaults_not_written={install_failed}"),
        );
    }
    Ok(catalog)
}

fn read_theme(path: &Path) -> Option<Definition> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    Definition::parse(&bytes)
}

fn install_template(path: &Path, json: &str) -> io::Result<()> {
    // Publish a complete file and never replace an existing one, even a broken
    // theme or a different theme sharing the template's filename.
    if fs::symlink_metadata(path).is_ok() {
        return Ok(());
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Invalid theme path"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(json.as_bytes())?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    fn edited_dark(id: &str, ru: &str, en: &str) -> serde_json::Value {
        let mut theme: serde_json::Value = serde_json::from_str(TEMPLATES[0].1).unwrap();
        theme["id"] = id.into();
        theme["name"] = serde_json::json!({ "ru": ru, "en": en });
        theme["palette"]["background"] = "#172538".into();
        theme
    }

    #[test]
    fn new_ids_spell_names_in_latin_and_never_take_an_existing_one() {
        assert_eq!(new_id("Ночная дорога"), "nochnaya-doroga");
        assert_eq!(new_id("  Щука и Ёж!  "), "shchuka-i-ezh");
        assert_eq!(new_id("Rosé  Pine 2"), "ros-pine-2");
        assert_eq!(new_id("Dark"), "dark-2");
        assert_eq!(new_id("…"), "theme");
        assert!(valid_id(&new_id(&"Очень длинное название ".repeat(10))));
    }

    #[test]
    fn a_new_theme_goes_among_the_added_ones_by_id_and_an_edit_keeps_its_place() {
        let theme =
            |id: &str| &*Box::leak(Box::new(Definition::new(id.into(), id, *original_dark())));
        let mut catalog: Vec<&'static Definition> = BUNDLED.iter().collect();
        catalog.push(theme("alpha"));
        catalog.push(theme("gamma"));
        assert_eq!(insert_into(&mut catalog, theme("beta")), BUNDLED.len() + 1);
        assert_eq!(insert_into(&mut catalog, theme("aaa")), BUNDLED.len());
        assert_eq!(insert_into(&mut catalog, theme("zeta")), BUNDLED.len() + 4);
        let edited = theme("gamma");
        assert_eq!(insert_into(&mut catalog, edited), BUNDLED.len() + 3);
        assert!(std::ptr::eq(catalog[BUNDLED.len() + 3], edited));
        let ids: Vec<&str> = catalog[BUNDLED.len()..]
            .iter()
            .map(|theme| theme.id.as_str())
            .collect();
        assert_eq!(ids, ["aaa", "alpha", "beta", "gamma", "zeta"]);
        assert_eq!(catalog[0].id, "dark");
    }

    #[test]
    fn a_saved_theme_reads_back_whole_and_never_replaces_another_file() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        fs::create_dir(&directory).unwrap();
        // Another file already has the name the new theme would take.
        let other = directory.join("editor-saved-dusk.json");
        fs::write(&other, b"{not a theme").unwrap();
        let mut palette = *original_dark();
        palette.background = Color32::from_rgb(0x2a, 0x15, 0x20);
        palette.on_primary = Some(Color32::from_rgb(1, 2, 3));
        let theme = Definition::new("editor-saved-dusk".into(), " Сумерки ", palette);
        save_at(&directory, &theme).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"{not a theme");
        let path = directory.join("editor-saved-dusk-2.json");
        let saved = read_theme(&path).unwrap();
        assert_eq!(saved.id, "editor-saved-dusk");
        assert_eq!(saved.title(Language::Russian), "Сумерки");
        assert_eq!(saved.title(Language::English), "Сумерки");
        assert_eq!(saved.palette, theme.palette);

        // Saving it again (an edit) replaces its own file.
        let mut edited = saved.renamed("Dusk", Language::English);
        edited.palette.on_primary = None;
        save_at(&directory, &edited).unwrap();
        let files = fs::read_dir(&directory).unwrap().count();
        assert_eq!(files, 2);
        let saved = read_theme(&path).unwrap();
        assert_eq!(saved.title(Language::English), "Dusk");
        assert_eq!(saved.palette.on_primary, None);
        // The same name in a language keeps both translations.
        let kept = BUNDLED[0].clone().renamed("Dark", Language::English);
        assert_eq!(kept.title(Language::Russian), "Тёмная");
        let renamed = BUNDLED[0].clone().renamed("Night", Language::English);
        assert_eq!(renamed.title(Language::Russian), "Night");
    }

    #[test]
    fn a_users_theme_is_deleted_with_its_file_but_shipped_ones_never_are() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        fs::create_dir(&directory).unwrap();
        let theme = Definition::new("editor-deleted-dawn".into(), "Рассвет", *original_dark());
        save_at(&directory, &theme).unwrap();
        let path = directory.join("editor-deleted-dawn.json");
        assert!(path.exists());
        let mut catalog: Vec<&'static Definition> = BUNDLED.iter().collect();
        catalog.push(Box::leak(Box::new(theme)));
        assert!(!remove_from(&mut catalog, "dark"));
        assert!(remove_from(&mut catalog, "editor-deleted-dawn"));
        assert_eq!(catalog.len(), BUNDLED.len());
        delete_file("editor-deleted-dawn").unwrap();
        assert!(!path.exists());
        assert!(delete_file("editor-deleted-dawn").is_err());
        assert!(delete_file("dark").is_err());
    }

    #[test]
    fn a_reread_folder_shows_added_changed_and_removed_themes_and_reuses_the_rest() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        let first = load_at(root.path()).unwrap();
        let current = merge(&BUNDLED.iter().collect::<Vec<_>>(), first);
        assert!(
            current
                .iter()
                .zip(BUNDLED.iter())
                .all(|(kept, bundled)| std::ptr::eq(*kept, bundled))
        );
        // A theme added and another edited by hand, without a restart.
        fs::write(
            directory.join("by-hand.json"),
            edited_dark("by-hand", "Вручную", "By hand").to_string(),
        )
        .unwrap();
        let mut oled: serde_json::Value = serde_json::from_str(TEMPLATES[1].1).unwrap();
        oled["palette"]["accent"] = "#e0559a".into();
        fs::write(directory.join("oled.json"), oled.to_string()).unwrap();
        let reread = merge(&current, load_at(root.path()).unwrap());
        assert_eq!(reread.len(), TEMPLATES.len() + 1);
        assert_eq!(reread.last().unwrap().id, "by-hand");
        assert_eq!(
            reread[1].palette.accent,
            Color32::from_rgb(0xe0, 0x55, 0x9a)
        );
        assert!(!std::ptr::eq(reread[1], current[1]));
        assert!(
            std::ptr::eq(reread[0], current[0]),
            "unchanged themes are reused"
        );
        // Removed by hand: gone at the next read, and so is its path.
        fs::remove_file(directory.join("by-hand.json")).unwrap();
        let reread = merge(&reread, load_at(root.path()).unwrap());
        assert_eq!(reread.len(), TEMPLATES.len());
        assert!(reread.iter().all(|theme| theme.id != "by-hand"));
        assert!(!PATHS.lock().unwrap().contains_key("by-hand"));
    }

    #[test]
    fn only_changes_to_theme_files_count_and_reading_them_does_not() {
        use notify::event::{
            AccessKind, CreateKind, DataChange, EventKind, MetadataKind, ModifyKind, RemoveKind,
            RenameMode,
        };
        let event = |kind, path: &str| notify::Event::new(kind).add_path(PathBuf::from(path));
        for kind in [
            EventKind::Create(CreateKind::File),
            EventKind::Remove(RemoveKind::File),
            EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            EventKind::Any,
        ] {
            assert!(touches_theme(&event(kind, "/themes/dusk.JSON")), "{kind:?}");
            assert!(
                !touches_theme(&event(kind, "/themes/.tmpA1b2C3")),
                "{kind:?}"
            );
        }
        for kind in [
            EventKind::Access(AccessKind::Any),
            EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)),
        ] {
            assert!(
                !touches_theme(&event(kind, "/themes/dusk.json")),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn the_watcher_hears_a_theme_file_added_and_removed_by_hand() {
        use std::sync::mpsc;
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let _watcher = watch_at(&directory, move || {
            let _ = sender.lock().unwrap().send(());
        })
        .unwrap();
        let path = directory.join("by-hand.json");
        let heard = |what: &str| {
            receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("{what} was not heard"));
            while receiver.try_recv().is_ok() {}
        };
        fs::write(
            &path,
            edited_dark("by-hand", "Вручную", "By hand").to_string(),
        )
        .unwrap();
        heard("adding");
        // Reading the folder again is not a change.
        load_at(root.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut extra = 0;
        while receiver.try_recv().is_ok() {
            extra += 1;
        }
        // load_at writes the missing templates: those are changes, reading is not.
        let templates = TEMPLATES.len();
        assert!(extra <= templates * 4, "{extra} events after a read");
        load_at(root.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            receiver.try_recv().is_err(),
            "reading the themes is not a change"
        );
        fs::remove_file(&path).unwrap();
        heard("removing");
    }

    #[test]
    fn missing_templates_are_written_but_edits_to_existing_files_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("Музыка и настройки").join("config");
        let catalog = load_at(&config).unwrap();
        let directory = config.join("themes");
        assert_eq!(catalog.len(), TEMPLATES.len());
        for ((filename, _), theme) in TEMPLATES.iter().zip(&catalog) {
            let saved = read_theme(&directory.join(filename)).unwrap();
            assert_eq!(saved.id, theme.id);
            assert_eq!(saved.palette, theme.palette);
        }

        let path = directory.join("dark.json");
        let edited = serde_json::to_vec(&edited_dark("dark", "Моя тёмная", "My dark")).unwrap();
        fs::write(&path, &edited).unwrap();
        let catalog = load_at(&config).unwrap();
        assert_eq!(catalog.len(), TEMPLATES.len());
        assert_eq!(catalog[0].title(Language::Russian), "Моя тёмная");
        assert_eq!(catalog[0].palette.background, Color32::from_rgb(23, 37, 56));
        assert_eq!(fs::read(path).unwrap(), edited);
        assert_eq!(original_dark().background, Color32::from_rgb(15, 17, 21));
    }

    #[test]
    fn translated_names_and_identity_are_read_from_json_after_renaming() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("На диске совсем другое имя.JSON");
        let edited = edited_dark("night-drive", "Ночная дорога", "Night drive");
        fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
        for pass in 0..2 {
            if pass != 0 {
                fs::rename(&path, directory.join("Renamed theme.json")).unwrap();
            }
            let catalog = load_at(root.path()).unwrap();
            assert_eq!(catalog.len(), TEMPLATES.len() + 1);
            let theme = catalog
                .iter()
                .find(|theme| theme.id == "night-drive")
                .unwrap();
            assert_eq!(theme.title(Language::Russian), "Ночная дорога");
            assert_eq!(theme.title(Language::English), "Night drive");
            assert_eq!(theme.palette.background, Color32::from_rgb(23, 37, 56));
        }
    }

    #[test]
    fn a_theme_can_set_its_navigation_fill_and_text_on_filled_buttons() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        fs::create_dir(&directory).unwrap();
        let mut theme = edited_dark("bright", "Яркая", "Bright");
        theme["palette"]["active"] = "#76946a".into();
        theme["palette"]["on_active"] = "#1f1f28".into();
        theme["palette"]["on_primary"] = "#16161d".into();
        fs::write(
            directory.join("bright.json"),
            serde_json::to_vec(&theme).unwrap(),
        )
        .unwrap();
        let mut broken = edited_dark("broken", "Сломанная", "Broken");
        broken["palette"]["on_primary"] = "dark".into();
        fs::write(
            directory.join("broken.json"),
            serde_json::to_vec(&broken).unwrap(),
        )
        .unwrap();
        let catalog = load_at(root.path()).unwrap();
        let bright = catalog.iter().find(|theme| theme.id == "bright").unwrap();
        assert_eq!(
            bright.palette.active,
            Some(Color32::from_rgb(0x76, 0x94, 0x6a))
        );
        assert_eq!(
            bright.palette.on_active,
            Some(Color32::from_rgb(0x1f, 0x1f, 0x28))
        );
        assert_eq!(
            bright.palette.on_primary,
            Some(Color32::from_rgb(0x16, 0x16, 0x1d))
        );
        assert!(catalog.iter().all(|theme| theme.id != "broken"));
        // Themes without them keep the selected fill and their usual text.
        let dark = catalog.iter().find(|theme| theme.id == "dark").unwrap();
        assert_eq!(
            (
                dark.palette.active,
                dark.palette.on_active,
                dark.palette.on_primary
            ),
            (None, None, None)
        );
    }

    #[test]
    fn invalid_files_and_duplicate_ids_do_not_break_the_default_catalog() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        fs::create_dir(&directory).unwrap();
        let dark = directory.join("dark.json");
        fs::write(&dark, b"{invalid").unwrap();
        let mut bad = edited_dark("bad", "Ошибка", "Bad");
        bad["palette"]["background"] = "blue".into();
        fs::write(directory.join("bad.json"), bad.to_string()).unwrap();
        let mut duplicate = edited_dark("drive", "Первая", "First");
        fs::write(directory.join("01.json"), duplicate.to_string()).unwrap();
        duplicate["name"]["en"] = "Second".into();
        fs::write(directory.join("02.json"), duplicate.to_string()).unwrap();

        let catalog = load_at(root.path()).unwrap();
        assert_eq!(catalog.len(), TEMPLATES.len() + 1);
        assert_eq!(catalog[0].palette, *original_dark());
        assert_eq!(fs::read(dark).unwrap(), b"{invalid");
        let drive = &catalog[TEMPLATES.len()];
        assert_eq!(drive.id, "drive");
        assert_eq!(drive.title(Language::English), "First");
    }

    #[test]
    fn an_existing_theme_can_use_another_filename_without_seeding_a_duplicate() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        fs::create_dir(&directory).unwrap();
        let edited = edited_dark("dark", "Тёмная на диске", "Dark on disk");
        fs::write(directory.join("something else.json"), edited.to_string()).unwrap();
        let catalog = load_at(root.path()).unwrap();
        assert_eq!(catalog.len(), TEMPLATES.len());
        assert_eq!(catalog[0].title(Language::English), "Dark on disk");
        assert!(!directory.join("dark.json").exists());
    }
}
