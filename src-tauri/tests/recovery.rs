//! Headless tests of crash recovery: copies of unsaved work, and bringing
//! them back.

use std::path::{Path, PathBuf};

use montague_lib::project::recovery::Recovery;
use montague_lib::project::session::{Session, blank_project};

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-recovery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn a_copy_left_by_a_crash_is_offered_and_restored_as_unsaved() {
    let dir = dir("restore");
    let mut project = blank_project();
    project.settings.width = 1280;
    let origin = PathBuf::from("/Users/someone/Talk.montague");

    let crashed = Recovery::new(dir.clone());
    crashed.write(&project, Some(&origin)).unwrap();
    // The run that wrote it doesn't offer its own copy.
    assert!(crashed.others().is_empty());

    let next = Recovery::new(dir.clone());
    let slots = next.others();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].origin.as_deref(), Some(origin.as_path()));
    let (restored, at) = next.load(&slots[0].id).unwrap();
    assert_eq!(restored, project);

    let session = Session::recovered(restored, at);
    assert!(session.dirty(), "a restored copy hasn't been saved where it belongs");
    assert_eq!(session.path(), Some(origin.as_path()));

    next.discard(&slots[0].id);
    assert!(next.others().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cleared_copy_is_not_offered() {
    let dir = dir("clear");
    let run = Recovery::new(dir.clone());
    run.write(&blank_project(), None).unwrap();
    run.clear();
    assert!(Recovery::new(dir.clone()).others().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_newer_copy_replaces_the_older_in_the_same_slot() {
    let dir = dir("rewrite");
    let run = Recovery::new(dir.clone());
    let mut project = blank_project();
    run.write(&project, None).unwrap();
    project.settings.width = 640;
    run.write(&project, None).unwrap();
    let next = Recovery::new(dir.clone());
    let slots = next.others();
    assert_eq!(slots.len(), 1);
    assert_eq!(next.load(&slots[0].id).unwrap().0.settings.width, 640);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ids_that_are_paths_are_refused() {
    let dir = dir("paths");
    let run = Recovery::new(dir.clone());
    run.write(&blank_project(), None).unwrap();
    let outside = dir.join("..").join("keep");
    std::fs::create_dir_all(&outside).unwrap();
    let next = Recovery::new(dir.clone());
    next.discard("../keep");
    assert!(outside.exists());
    assert!(next.load("../keep").is_err());
    let _ = std::fs::remove_dir_all(&outside);
    let _ = std::fs::remove_dir_all(&dir);
}
