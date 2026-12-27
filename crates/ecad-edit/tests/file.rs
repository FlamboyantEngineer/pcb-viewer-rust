//! Files on disk (`PV-EDIT-8`).

use std::fs;
use std::path::{Path, PathBuf};

use ecad_edit::file::{Keep, ReplaceError, backup_of, replace};

/// A folder of its own for a test, gone afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("ecad-edit-file-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn count(&self) -> usize {
        fs::read_dir(&self.0).unwrap().count()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn no_lock(_: &Path) -> Option<PathBuf> {
    None
}

#[test]
fn edits_in_a_row_have_one_backup_and_no_backup_of_the_user_is_replaced() {
    // PV-EDIT-8.1, PV-EDIT-8.3
    let folder = Folder::new("row");
    let path = folder.0.join("a.pcb");
    let first = folder.0.join("a.pcb.bak");
    fs::write(&path, "user").unwrap();
    assert_eq!(backup_of(&path), first);
    for (old, new) in [("user", "one"), ("one", "two")] {
        let kept = replace(&path, old.as_bytes(), new.as_bytes(), Keep::Beside, no_lock);
        assert_eq!(kept.unwrap(), Some(first.clone()));
        assert_eq!(fs::read_to_string(&path).unwrap(), new);
        assert_eq!(fs::read_to_string(&first).unwrap(), "user");
    }
    // The user goes on, and that is another version to keep.
    fs::write(&path, "user again").unwrap();
    let second = folder.0.join("a.pcb.2.bak");
    let kept = replace(&path, b"user again", b"three", Keep::Beside, no_lock);
    assert_eq!(kept.unwrap(), Some(second.clone()));
    assert_eq!(fs::read_to_string(&second).unwrap(), "user again");
    assert_eq!(fs::read_to_string(&first).unwrap(), "user");
    assert_eq!(folder.count(), 3);
}

#[test]
fn a_folder_with_versions_of_its_own_gets_no_backup() {
    // PV-EDIT-8.3
    let folder = Folder::new("nothing");
    let path = folder.0.join("a.pcb");
    fs::write(&path, "user").unwrap();
    let kept = replace(&path, b"user", b"new", Keep::Nothing, no_lock).unwrap();
    assert_eq!((kept, folder.count()), (None, 1));
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
}

#[test]
fn a_file_that_changed_or_is_open_stays_as_it_is() {
    // PV-EDIT-8.2
    let folder = Folder::new("refused");
    let path = folder.0.join("a.pcb");
    fs::write(&path, "someone else").unwrap();
    let edit = |lock: fn(&Path) -> Option<PathBuf>| {
        replace(&path, b"user", b"new", Keep::Beside, lock).unwrap_err()
    };
    let late = edit(no_lock);
    assert!(matches!(&late, ReplaceError::Changed(p) if *p == path));
    assert!(
        late.to_string()
            .ends_with("changed meanwhile: read it again")
    );

    let staging = folder.0.join("a.pcb.editing");
    fs::create_dir(&staging).unwrap();
    assert!(matches!(edit(no_lock), ReplaceError::Busy { staging: s } if s == staging));
    fs::remove_dir(&staging).unwrap();

    let lock = path.with_extension("lck");
    let lock_of = |p: &Path| Some(p.with_extension("lck"));
    fs::write(&lock, "").unwrap();
    assert!(matches!(edit(lock_of), ReplaceError::Open { lock: l } if l == lock));
    fs::remove_file(&lock).unwrap();
    assert!(matches!(edit(lock_of), ReplaceError::Changed(_)));

    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    assert!(matches!(edit(no_lock), ReplaceError::ReadOnly(_)));
    assert_eq!(fs::read_to_string(&path).unwrap(), "someone else");
    assert_eq!(folder.count(), 1);

    let missing = folder.0.join("b.pcb");
    let error = replace(&missing, b"", b"new", Keep::Beside, no_lock).unwrap_err();
    assert!(matches!(&error, ReplaceError::Io { path, .. } if *path == missing));
    assert!(std::error::Error::source(&error).is_some());
}

#[cfg(unix)]
#[test]
fn a_link_stays_one_and_its_file_can_be_the_open_one() {
    // PV-EDIT-8.1, PV-EDIT-8.2
    let folder = Folder::new("link");
    let path = folder.0.join("a.pcb");
    let link = folder.0.join("link.pcb");
    fs::write(&path, "user").unwrap();
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let lock_of = |p: &Path| Some(p.with_extension("lck"));
    fs::write(folder.0.join("a.lck"), "").unwrap();
    let open = replace(&link, b"user", b"new", Keep::Nothing, lock_of);
    assert!(matches!(open, Err(ReplaceError::Open { .. })));
    fs::remove_file(folder.0.join("a.lck")).unwrap();
    replace(&link, b"user", b"new", Keep::Nothing, lock_of).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
}
