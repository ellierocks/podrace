// SPDX-License-Identifier: GPL-2.0-or-later
//! Finding the player's copy of the game and checking that it's the right build.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The game's executable.
pub const EXE_NAME: &str = "LegoStarwars.exe";

/// The Japanese 1.0 executable, the build lsw1-decomp maps (`pc_jp_retail`).
pub const JP_SHA256: &str = "e224197c7ca58891d8bc0f3da6a3d29ed9ff213f9b8ef52e3708ec0db2f0921b";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub root: PathBuf,
    pub exe: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    Missing(PathBuf),
    NotFound(PathBuf),
    /// Some other build of the executable, by its SHA-256.
    Unsupported(String),
    Incomplete(Vec<String>),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "{} isn't there anymore.", path.display()),
            Self::NotFound(path) => write!(
                f,
                "There's no {EXE_NAME} in {}. Choose the game's folder, or the file itself.",
                path.display()
            ),
            Self::Unsupported(sha256) => write!(
                f,
                "This {EXE_NAME} isn't the Japanese 1.0 release (its SHA-256 is {sha256}). \
                 Other PC releases carry SecuROM and aren't supported."
            ),
            Self::Incomplete(missing) => write!(
                f,
                "The game's folder is missing {}. Copy the whole folder again, or reinstall the game.",
                missing.join(", ")
            ),
        }
    }
}

/// Lower-case SHA-256 of a file.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    sha256_of(File::open(path)?)
}

pub fn sha256_of(mut file: File) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn named(path: &Path, name: &str) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(name))
}

/// `name` in `dir`, in any case: the disc's names are upper or mixed case, and Linux is strict.
pub(crate) fn entry(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.exists() {
        return Some(direct);
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| named(p, name))
}

/// The executable at `path`, or in the folder `path`.
fn locate_exe(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return named(path, EXE_NAME).then(|| path.to_path_buf());
    }
    entry(path, EXE_NAME).filter(|p| p.is_file())
}

/// Checks `path` (the executable, or its folder) against the build `sha256`.
pub fn check_against(path: &Path, sha256: &str) -> Result<Install, InstallError> {
    if !path.exists() {
        return Err(InstallError::Missing(path.to_path_buf()));
    }
    let exe = locate_exe(path).ok_or_else(|| InstallError::NotFound(path.to_path_buf()))?;
    let found = sha256_file(&exe).map_err(|_| InstallError::NotFound(path.to_path_buf()))?;
    if !found.eq_ignore_ascii_case(sha256) {
        return Err(InstallError::Unsupported(found));
    }
    let root = exe.parent().unwrap_or(path).to_path_buf();
    let mut missing = Vec::new();
    if entry(&root, "lego_data").is_none_or(|p| !p.is_dir()) {
        missing.push("lego_data".to_string());
    }
    if entry(&root, "binkw32.dll").is_none_or(|p| !p.is_file()) {
        missing.push("binkw32.dll".to_string());
    }
    if !missing.is_empty() {
        return Err(InstallError::Incomplete(missing));
    }
    Ok(Install { root, exe })
}

/// Checks `path` against the Japanese 1.0 release.
pub fn check(path: &Path) -> Result<Install, InstallError> {
    check_against(path, JP_SHA256)
}
