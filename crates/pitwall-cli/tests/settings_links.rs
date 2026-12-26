use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use pitwall_cli::config::{Change, save};

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_linked_config_is_written_through_the_links_and_keeps_its_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, home) = (dir.path().join("dotfiles"), dir.path().join("home"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&home).unwrap();
    let real = repo.join("pitwall.toml");
    fs::write(&real, "# kept in my repo\n").unwrap();
    fs::set_permissions(&real, Permissions::from_mode(0o640)).unwrap();
    symlink("../dotfiles/pitwall.toml", home.join("middle")).unwrap();
    let link = home.join("config.toml");
    symlink(home.join("middle"), &link).unwrap();

    save(&link, Change::Mouse(false)).unwrap();

    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    let text = fs::read_to_string(&real).unwrap();
    assert!(
        text.contains("mouse = false") && text.contains("# kept"),
        "{text}"
    );
    assert_eq!(mode(&real), 0o640);
}

#[test]
fn a_link_to_a_file_that_is_not_there_yet_creates_it() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("config.toml");
    symlink("later/pitwall.toml", &link).unwrap();

    save(&link, Change::FullCmd(true)).unwrap();

    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    let made = fs::read_to_string(dir.path().join("later/pitwall.toml")).unwrap();
    assert_eq!(made, "full_cmd = true\n");
}

#[test]
fn a_read_only_file_and_a_link_loop_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked.toml");
    fs::write(&locked, "full_cmd = false\n").unwrap();
    fs::set_permissions(&locked, Permissions::from_mode(0o444)).unwrap();
    let looped = dir.path().join("loop.toml");
    symlink(&looped, &looped).unwrap();

    for path in [&locked, &looped] {
        assert!(save(path, Change::FullCmd(true)).is_err(), "{path:?}");
    }
    assert_eq!(fs::read_to_string(&locked).unwrap(), "full_cmd = false\n");
}
