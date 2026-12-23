use std::{ffi::OsStr, io, panic::Location, path::Path};

const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;

pub(crate) fn required() -> bool {
    std::env::var_os("XRAY_TEST_REQUIRE_SYMLINKS").as_deref() == Some(OsStr::new("1"))
}

#[track_caller]
pub(crate) fn created(result: io::Result<()>, target: &Path, link: &Path, required: bool) -> bool {
    match result {
        Ok(()) => true,
        Err(error) if error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) && !required => {
            eprintln!(
                "Skipping Windows symlink assertions at {}: {} -> {} (OS error 1314: {error})",
                Location::caller(), link.display(), target.display(),
            );
            false
        }
        Err(error) => panic!(
            "Cannot create Windows test symlink {} -> {}: {error}",
            link.display(), target.display(),
        ),
    }
}
