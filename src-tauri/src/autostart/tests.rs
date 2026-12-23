use super::*;
use std::fs;

fn portable(folder: &Path, version: &str) -> PathBuf {
    let path = folder.join(format!("Voice Dictator-{version}-win-x64-Portable.exe"));
    fs::write(&path, b"fixture").unwrap();
    path
}

fn fixture(dir: &tempfile::TempDir) -> Location {
    Location {
        link: dir.path().join("autostart.lnk"),
        exe: portable(dir.path(), "0.2.10"),
    }
}

fn save(location: &Location, requested: bool) -> Result<Change, String> {
    let mut change = Change::new(Some(requested));
    change.apply_with(|| {
        Ok(Location {
            link: location.link.clone(),
            exe: location.exe.clone(),
        })
    })?;
    Ok(change)
}

#[test]
fn untouched_setting_never_queries_startup() {
    let mut change = Change::new(None);
    change.apply_with(|| panic!("unexpected lookup")).unwrap();
    change.finish(Ok(())).unwrap();
}

#[test]
fn only_explicit_enable_creates_the_shortcut() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut location = fixture(&dir);
    let folder = dir.path().join("Автозагрузка");
    location.link = folder.join("Voice Dictator.lnk");
    location.refresh("0.2.10")?;
    assert_eq!(location.status()?, "disabled");
    assert!(!folder.exists());
    save(&location, true).unwrap().finish(Ok(())).unwrap();
    assert_eq!(location.status()?, "enabled");
    assert!(save(&location, true).unwrap().undo.is_none());
    save(&location, false).unwrap().finish(Ok(())).unwrap();
    assert!(!location.link.exists());

    save(&location, true).unwrap().finish(Ok(())).unwrap();
    fs::remove_file(&location.link)?;
    location.refresh("0.2.10")?;
    assert_eq!(location.status()?, "disabled");
    Ok(())
}

#[test]
fn reset_preserves_another_copy_and_foreign_files() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let location = fixture(&dir);
    let other = portable(dir.path(), "0.2.9");
    shortcut::write(&location.link, &other, None)?;
    assert_eq!(location.status()?, "other");
    assert!(save(&location, false).unwrap().undo.is_none());
    assert_eq!(shortcut::read(&location.link)?, Some(other));
    save(&location, true).unwrap().finish(Ok(())).unwrap();
    assert_eq!(location.status()?, "enabled");

    fs::write(&location.link, b"foreign")?;
    assert!(save(&location, false).unwrap().undo.is_none());
    assert_eq!(save(&location, true).err().as_deref(), Some(OCCUPIED));
    assert_eq!(fs::read(&location.link)?, b"foreign");
    Ok(())
}

#[test]
fn failed_save_restores_create_remove_and_replacement() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let location = fixture(&dir);
    let old = portable(dir.path(), "0.2.9");
    for previous in [None, Some(&location.exe), Some(&old)] {
        if let Some(target) = previous {
            shortcut::write(&location.link, target, None)?;
        }
        let mut change = save(&location, previous != Some(&location.exe)).unwrap();
        // Повторная запись JSON при откате горячей клавиши.
        change.apply_with(|| panic!("second write")).unwrap();
        let failure = Err::<(), _>("save failed".to_owned());
        assert_eq!(change.finish(failure.clone()), failure);
        assert_eq!(shortcut::read(&location.link)?.as_ref(), previous);
        if previous.is_some() {
            fs::remove_file(&location.link)?;
        }
    }
    Ok(())
}

#[test]
fn failed_rollback_does_not_overwrite_an_external_change() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let location = fixture(&dir);
    let change = save(&location, true).unwrap();
    let other = portable(dir.path(), "0.2.9");
    shortcut::write(&location.link, &other, Some(&location.exe))?;
    assert_eq!(
        change.finish::<()>(Err("save failed".into())).unwrap_err(),
        RESTORE_FAILED
    );
    assert_eq!(shortcut::read(&location.link)?, Some(other));
    Ok(())
}

#[test]
fn release_refreshes_a_previous_version_but_not_downgrades_or_renamed_builds() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let location = fixture(&dir);
    let old = portable(dir.path(), "0.2.9");
    shortcut::write(&location.link, &old, None)?;
    location.refresh("0.2.8")?;
    assert_eq!(location.status()?, "other");
    location.refresh("0.2.10")?;
    assert_eq!(location.status()?, "enabled");

    assert!(!can_follow(&location.exe, &old, "0.2.9"));
    let preview = portable(dir.path(), "0.2.11-rc.1");
    assert!(!can_follow(&location.exe, &preview, "0.2.11-rc.1"));
    assert!(!can_follow(
        &location.exe,
        &dir.path().join("dev.exe"),
        "0.2.11"
    ));
    Ok(())
}

#[test]
fn moving_an_exe_and_copying_it_have_different_results() -> io::Result<()> {
    let original = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    let location = fixture(&dir);
    let old = portable(original.path(), "0.2.10");
    shortcut::write(&location.link, &old, None)?;
    location.refresh("0.2.10")?;
    assert_eq!(location.status()?, "other");
    fs::remove_file(old)?;
    location.refresh("0.2.10")?;
    assert_eq!(location.status()?, "enabled");
    Ok(())
}
