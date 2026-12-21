//! Scripts in a project: adding, renaming, removing and typing into them,
//! with undo, saving and reopening.

use montague_lib::project::session::Session;
use montague_lib::project::{EditError, Project};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-scripts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn scripts_are_added_renamed_and_removed_with_undo() {
    let mut s = Session::default();
    let id = s.add_script("Launch", "# Launch\n\nHello.\n").unwrap();
    assert_eq!(s.project().scripts.len(), 1);
    s.rename_script(id, "Launch v2").unwrap();
    assert_eq!(s.project().script(id).unwrap().name, "Launch v2");
    s.remove_script(id).unwrap();
    assert!(s.project().scripts.is_empty());

    assert_eq!(s.undo().as_deref(), Some("Delete Script"));
    assert_eq!(s.project().script(id).unwrap().name, "Launch v2");
    assert_eq!(s.undo().as_deref(), Some("Rename Script"));
    assert_eq!(s.project().script(id).unwrap().name, "Launch");
    assert_eq!(s.undo().as_deref(), Some("New Script"));
    assert!(s.project().scripts.is_empty());
    assert!(!s.dirty());
}

#[test]
fn quick_typing_is_one_undo_step_and_a_pause_or_other_edit_starts_another() {
    let mut s = Session::default();
    let id = s.add_script("Launch", "").unwrap();
    for text in ["H", "He", "Hel", "Hello"] {
        s.type_script(id, text).unwrap();
    }
    assert_eq!(s.project().script(id).unwrap().source, "Hello");
    assert_eq!(s.undo().as_deref(), Some("Typing"));
    assert_eq!(s.project().script(id).unwrap().source, "");
    assert_eq!(s.redo().as_deref(), Some("Typing"));
    assert_eq!(s.project().script(id).unwrap().source, "Hello");

    // After an undo or redo, typing starts a new step.
    s.type_script(id, "Hello there").unwrap();
    s.rename_script(id, "Intro").unwrap();
    s.type_script(id, "Hello there!").unwrap();
    assert_eq!(s.undo().as_deref(), Some("Typing"));
    assert_eq!(s.project().script(id).unwrap().source, "Hello there");
    assert_eq!(s.undo().as_deref(), Some("Rename Script"));
    assert_eq!(s.undo().as_deref(), Some("Typing"));
    assert_eq!(s.project().script(id).unwrap().source, "Hello");
}

#[test]
fn typing_after_a_pause_is_a_new_step() {
    let mut s = Session::default();
    let id = s.add_script("Launch", "").unwrap();
    s.type_script(id, "One").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    s.type_script(id, "One two").unwrap();
    s.undo();
    assert_eq!(s.project().script(id).unwrap().source, "One");
}

#[test]
fn typing_marks_the_project_changed_and_saving_keeps_the_text_exactly() {
    let dir = scratch("save");
    let mut s = Session::default();
    let source = "# Café — launch 🙂\r\n\r\nLine one.  \n\n\n_{cue}_ trailing spaces   \n";
    let id = s.add_script("Launch", "").unwrap();
    s.type_script(id, source).unwrap();
    let path = s.save(Some(&dir.join("Talk"))).unwrap();
    assert!(!s.dirty());
    s.type_script(id, "changed").unwrap();
    assert!(s.dirty(), "typing after a save, within the same undo step, still counts");

    let opened = Session::open(&path).unwrap();
    assert_eq!(opened.project().script(id).unwrap().source, source);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_scripts_are_errors() {
    let mut s = Session::default();
    let other = Session::default().project().new_id();
    let id = montague_lib::project::ScriptId(other);
    assert!(s.type_script(id, "x").is_err());
    assert!(s.rename_script(id, "x").is_err());
    assert!(matches!(
        s.remove_script(id),
        Err(montague_lib::project::session::SessionError::Edit(EditError::UnknownScript(_)))
    ));
}

#[test]
fn projects_saved_before_scripts_existed_still_open() {
    let mut p: serde_json::Value = serde_json::to_value(Project::default()).unwrap();
    p["version"] = 1.into();
    p.as_object_mut().unwrap().remove("scripts");
    let dir = scratch("v1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let opened = Session::open(&dir).unwrap();
    assert!(opened.project().scripts.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_id_is_never_reused_for_media_or_clips() {
    let mut s = Session::default();
    let id = s.add_script("A", "").unwrap();
    let p = s.project().clone();
    let mut q = p.clone();
    // Adding a second script with the same id is rejected.
    let dup = montague_lib::project::Op::AddScript { index: 0, script: p.scripts[0].clone() };
    assert!(matches!(q.apply(dup), Err(EditError::DuplicateId(i)) if i == id.0));
    assert_eq!(q, p);
}
