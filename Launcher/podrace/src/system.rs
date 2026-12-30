//! Opening pages and folders, and copying to a card.

/// Copies a file and waits until it's on the card. Not `fs::copy`: it empties a file copied onto
/// itself, and FAT cards can refuse the permissions it copies.
pub(crate) fn copy_to_card(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    if dst.exists() && src.canonicalize()? == dst.canonicalize()? {
        return Err(std::io::Error::other("that's Podrace's own copy. Pick another folder."));
    }
    let mut from = std::fs::File::open(src)?;
    let mut to = std::fs::File::create(dst)?;
    std::io::copy(&mut from, &mut to)?;
    to.sync_all()
}

/// Opens a web page in the player's browser.
pub(crate) fn open_url(url: &str) {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("explorer");
        c.arg(url);
        c
    } else {
        let mut c = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        });
        c.arg(url);
        c
    };
    let _ = command.spawn();
}

pub(crate) fn open_path(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    open_in_system(path);
}

pub(crate) fn open_in_system(path: &std::path::Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(path).spawn();
}
