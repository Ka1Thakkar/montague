//! Fonts the user added, beside those installed on the computer. They are
//! copied into Montague's own folder, so the files they came from can go, and
//! those a project uses are saved with it, so it looks the same elsewhere.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use parley::fontique::{Collection, CollectionOptions, FontStyle};
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::preview::titles;
use crate::project::Project;
use crate::workspace::Workspace;

/// Where a project keeps its fonts, in its folder.
const IN_PROJECT: &str = "fonts";
/// Kinds of file that can be added.
const EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];
/// The biggest file taken, bytes: the largest fonts for Chinese are near 30 MB.
const LARGEST: u64 = 64 << 20;
/// The most files read from a project's folder.
const MOST: usize = 200;

#[derive(Clone)]
struct File {
    path: PathBuf,
    data: Arc<Vec<u8>>,
    faces: Vec<Face>,
}

/// One style in a file.
#[derive(Clone, Debug, PartialEq)]
struct Face {
    family: String,
    /// Lightest and heaviest, which differ in a variable font.
    weight: (f32, f32),
    italic: bool,
}

impl File {
    fn read(path: &Path) -> Result<Self, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let size = std::fs::metadata(path).map_err(|e| format!("couldn't read {name}: {e}"))?.len();
        if size > LARGEST {
            return Err(format!("{name} is too big for a font"));
        }
        let data = std::fs::read(path).map_err(|e| format!("couldn't read {name}: {e}"))?;
        let faces = faces_in(&data);
        if faces.is_empty() {
            return Err(format!("{name} isn't a font Montague can use"));
        }
        Ok(Self { path: path.to_path_buf(), data: Arc::new(data), faces })
    }

    fn has(&self, family: &str) -> bool {
        self.faces.iter().any(|f| f.family == family)
    }
}

/// The styles in a font file; none if it isn't one.
fn faces_in(data: &[u8]) -> Vec<Face> {
    let mut alone = Collection::new(CollectionOptions { shared: false, system_fonts: false });
    let found = alone.register_fonts(data.to_vec().into(), None);
    let mut faces = Vec::new();
    for (id, fonts) in found {
        let Some(family) = alone.family_name(id).map(str::to_string) else { continue };
        for font in fonts {
            let weight = font.axes().iter().find(|a| a.tag == *b"wght").map_or((font.weight().value(), font.weight().value()), |a| (a.min, a.max));
            faces.push(Face { family: family.clone(), weight, italic: !matches!(font.style(), FontStyle::Normal) });
        }
    }
    faces
}

fn is_font(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// The fonts in `dir`, in order of name; those that can't be read are left out.
fn read_all(dir: &Path) -> Vec<File> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| is_font(p) && p.is_file()).collect();
    paths.sort();
    paths.truncate(MOST);
    paths.iter().filter_map(|p| File::read(p).map_err(|e| eprintln!("[fonts] {e}")).ok()).collect()
}

/// Copies `file` into `dir`, under a name of its own there unless the same
/// file is there already. Returns where it is.
fn put(file: &File, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let (stem, extension) = (file.path.file_stem().unwrap_or_default().to_string_lossy(), file.path.extension().unwrap_or_default().to_string_lossy());
    let mut n = 1;
    let to = loop {
        let to = dir.join(if n == 1 { format!("{stem}.{extension}") } else { format!("{stem} {n}.{extension}") });
        match std::fs::read(&to) {
            Ok(there) if there == *file.data => return Ok(to),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break to,
            _ => n += 1,
        }
    };
    // Whole or not at all.
    let partial = dir.join(format!(".{}.part", to.file_name().unwrap_or_default().to_string_lossy()));
    std::fs::write(&partial, &*file.data).and_then(|()| std::fs::rename(&partial, &to)).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })?;
    Ok(to)
}

/// The fonts `project` asks for by name, on any of its timelines: whatever
/// has one calls it `font`.
fn used(project: &Project) -> BTreeSet<String> {
    fn look(value: &serde_json::Value, found: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                for (name, value) in fields {
                    match value.as_str() {
                        Some(font) if name == "font" && !font.is_empty() => drop(found.insert(font.to_string())),
                        _ => look(value, found),
                    }
                }
            }
            serde_json::Value::Array(all) => all.iter().for_each(|v| look(v, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    look(&serde_json::to_value(project).unwrap_or_default(), &mut found);
    found
}

struct Inner {
    /// Montague's own folder of them.
    dir: PathBuf,
    own: Vec<File>,
    /// Those that came with the open project.
    project: Vec<File>,
    /// Whether they are saved with projects.
    keep: bool,
}

pub struct Fonts(Mutex<Inner>);

/// A family, as the UI lists it.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Family {
    name: String,
    /// Added here, rather than having come with the project.
    own: bool,
    styles: Vec<Style>,
}

#[derive(Clone, Debug, serde::Serialize)]
struct Style {
    /// Which of the family's files it is in.
    file: usize,
    weight: (f32, f32),
    italic: bool,
}

impl Inner {
    /// Files that aren't both here and in the project count once.
    fn files(&self) -> impl Iterator<Item = (&File, bool)> {
        let theirs = self.project.iter().filter(|f| !f.faces.iter().all(|face| self.own.iter().any(|o| o.has(&face.family))));
        self.own.iter().map(|f| (f, true)).chain(theirs.map(|f| (f, false)))
    }

    fn families(&self) -> Vec<Family> {
        let mut all: Vec<Family> = Vec::new();
        let mut names: Vec<(&str, bool)> = Vec::new();
        for (file, own) in self.files() {
            for face in &file.faces {
                if !names.iter().any(|(n, _)| *n == face.family) {
                    names.push((&face.family, own));
                }
            }
        }
        for (name, own) in names {
            let files = self.files().filter(|(f, _)| f.has(name)).enumerate();
            let styles = files.flat_map(|(i, (f, _))| f.faces.iter().filter(|face| face.family == name).map(move |face| Style { file: i, weight: face.weight, italic: face.italic }));
            all.push(Family { name: name.to_string(), own, styles: styles.collect() });
        }
        all.sort_by_key(|f| f.name.to_lowercase());
        all
    }

    /// Lets titles use them, in place of those they could before.
    fn offer(&self) {
        titles::set_added(self.files().map(|(f, _)| f.data.clone()));
    }

    /// Those of them `project` uses.
    fn needed(&self, project: &Project) -> Vec<File> {
        let used = used(project);
        self.files().filter(|(f, _)| f.faces.iter().any(|face| used.contains(&face.family))).map(|(f, _)| f.clone()).collect()
    }
}

impl Fonts {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes up the fonts of the project in `dir`, in place of the last one's.
    /// The disk is read before anything is locked.
    pub fn open(app: &AppHandle, dir: Option<&Path>) {
        let theirs = dir.map(|d| read_all(&d.join(IN_PROJECT))).unwrap_or_default();
        let fonts = app.state::<Fonts>();
        let mut inner = fonts.lock();
        if theirs.is_empty() && inner.project.is_empty() {
            return;
        }
        inner.project = theirs;
        inner.offer();
        let _ = app.emit("fonts://changed", ());
    }

    /// Saves the added fonts `project` uses with it, in `dir`, unless that is
    /// turned off. Those there already stay, used or not: undo may want them.
    pub fn save(&self, project: &Project, dir: &Path) -> Result<(), String> {
        let needed = {
            let inner = self.lock();
            if !inner.keep {
                return Ok(());
            }
            inner.needed(project)
        };
        for file in needed {
            put(&file, &dir.join(IN_PROJECT)).map_err(|e| format!("the project is saved, but not its font {}: {e}", file.faces[0].family))?;
        }
        Ok(())
    }
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?.join("fonts");
    let inner = Inner { own: read_all(&dir), dir, project: Vec::new(), keep: true };
    if !inner.own.is_empty() {
        inner.offer();
    }
    app.manage(Fonts(Mutex::new(inner)));
    Ok(())
}

/// Tells the UI, and draws what is on screen again.
fn changed(app: &AppHandle) -> Result<(), String> {
    let _ = app.emit("fonts://changed", ());
    app.state::<Workspace>().lock().redraw(app)
}

/// The added families, and those that came with the project.
#[tauri::command]
pub async fn fonts_added(fonts: State<'_, Fonts>) -> Result<Vec<Family>, String> {
    Ok(fonts.lock().families())
}

/// Adds font files; returns the families in them. All of them or none.
#[tauri::command]
pub async fn fonts_add(app: AppHandle, fonts: State<'_, Fonts>, paths: Vec<PathBuf>) -> Result<Vec<String>, String> {
    let files = paths.iter().map(|p| File::read(p)).collect::<Result<Vec<_>, _>>()?;
    let mut names = BTreeSet::new();
    {
        let mut inner = fonts.lock();
        for mut file in files {
            file.path = put(&file, &inner.dir).map_err(|e| format!("couldn't keep the font: {e}"))?;
            names.extend(file.faces.iter().map(|f| f.family.clone()));
            if !inner.own.iter().any(|f| f.path == file.path) {
                inner.own.push(file);
            }
        }
        inner.offer();
    }
    changed(&app)?;
    Ok(names.into_iter().collect())
}

/// Removes an added family, with the files it is in.
#[tauri::command]
pub async fn fonts_remove(app: AppHandle, fonts: State<'_, Fonts>, name: String) -> Result<(), String> {
    {
        let mut inner = fonts.lock();
        for file in inner.own.iter().filter(|f| f.has(&name)) {
            match std::fs::remove_file(&file.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("couldn't remove {name}: {e}")),
                _ => {}
            }
        }
        inner.own.retain(|f| !f.has(&name));
        inner.offer();
    }
    changed(&app)
}

/// The bytes of the `file`th file of family `name`, for the UI to draw with.
#[tauri::command]
pub async fn fonts_file(fonts: State<'_, Fonts>, name: String, file: usize) -> Result<Response, String> {
    let data = fonts.lock().files().filter(|(f, _)| f.has(&name)).nth(file).map(|(f, _)| f.data.clone());
    data.map(|d| Response::new(d.to_vec())).ok_or_else(|| format!("{name} is gone"))
}

/// Whether added fonts are saved with the projects that use them.
#[tauri::command]
pub fn fonts_keep(fonts: State<'_, Fonts>, on: bool) {
    fonts.lock().keep = on;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Title;

    /// A font of this computer's in a file of its own, outside `dir`.
    fn some_font(dir: &Path) -> Option<File> {
        let data = titles::any_font()?;
        let from = dir.join("from");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("Some Font.ttf"), data).unwrap();
        File::read(&from.join("Some Font.ttf")).ok()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("montague-fonts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_fonts_are_fonts() {
        let dir = folder("not");
        std::fs::write(dir.join("words.ttf"), "not a font").unwrap();
        assert!(File::read(&dir.join("words.ttf")).err().unwrap().contains("isn't a font"));
        assert!(read_all(&dir).is_empty());
        assert!(read_all(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_is_kept_once_and_never_over_another() {
        let dir = folder("put");
        let own = dir.join("own");
        let mut file = File { path: "/elsewhere/A.ttf".into(), data: Arc::new(vec![1]), faces: Vec::new() };
        assert_eq!(put(&file, &own).unwrap(), own.join("A.ttf"));
        assert_eq!(put(&file, &own).unwrap(), own.join("A.ttf"));
        file.data = Arc::new(vec![2]);
        assert_eq!(put(&file, &own).unwrap(), own.join("A 2.ttf"));
        assert_eq!(std::fs::read(own.join("A.ttf")).unwrap(), [1]);
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_project_is_saved_with_the_added_fonts_it_uses() {
        let dir = folder("save");
        let Some(font) = some_font(&dir) else { return };
        let family = font.faces[0].family.clone();
        let fonts = Fonts(Mutex::new(Inner { dir: dir.join("own"), own: vec![font], project: Vec::new(), keep: true }));
        let mut project = Project::default();
        let to = dir.join("A.montague");

        fonts.save(&project, &to).unwrap();
        assert!(!to.join(IN_PROJECT).exists(), "it uses none");

        project.look.font = family.clone();
        assert_eq!(used(&project), BTreeSet::from([family.clone()]));
        fonts.lock().keep = false;
        fonts.save(&project, &to).unwrap();
        assert!(!to.join(IN_PROJECT).exists(), "it is turned off");

        fonts.lock().keep = true;
        fonts.save(&project, &to).unwrap();
        let there = read_all(&to.join(IN_PROJECT));
        assert!(there.len() == 1 && there[0].has(&family));

        // Where it isn't one of the user's own, it is the project's.
        let mut inner = fonts.lock();
        inner.own.clear();
        inner.project = there;
        assert!(inner.families().iter().any(|f| f.name == family && !f.own));
        drop(inner);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn titles_say_which_font_they_use() {
        let title = serde_json::to_value(Title { font: "Futura".into(), ..Title::default() }).unwrap();
        assert_eq!(title["font"], "Futura", "`used` finds it by this name");
    }
}
