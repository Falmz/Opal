//! Check the bytes on disk with bounded memory. Keep the read handle open
//! while testing the new executable or moving it into place.
use super::{Release, LARGEST};
pub(super) use smooth_platform::checked_file::open;
use smooth_platform::checked_file::{digest, identity};
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub(super) fn check(path: &Path, r: &Release, allow_rename: bool) -> Option<File> {
    if !(1..=LARGEST).contains(&r.size) {
        return None;
    }
    let file = open(path, allow_rename)?;
    if file.metadata().ok()?.len() != r.size || digest((&file).take(r.size + 1)).ok()? != r.sum {
        return None;
    }
    Some(file)
}

/// Rename needs delete sharing. Pin the destination against further renames
/// and check that it names the same open file before starting the handover.
pub(super) fn after_move(path: &Path, verified: &File) -> Option<File> {
    let file = open(path, false)?;
    (identity(&file)? == identity(verified)?).then_some(file)
}
