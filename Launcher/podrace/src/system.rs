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
    open_in_system(url.as_ref());
}

pub(crate) fn open_path(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    open_in_system(path);
}

/// A file, a folder or a web page.
pub(crate) fn open_in_system(what: &std::path::Path) {
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    let _ = std::process::Command::new(program).arg(what).spawn();
}
