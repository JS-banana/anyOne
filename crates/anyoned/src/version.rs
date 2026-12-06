use std::{fs, io, os::unix::fs::MetadataExt, path::Path};

/// Identity of the installed executable, with the package version as fallback.
/// The App bundle is recreated by `install` (new inode) and `codesign` rewrites
/// the executable (new mtime), even when the package version stays the same.
pub fn executable_version(executable: Option<&Path>) -> String {
    executable
        .and_then(|path| executable_identity(path).ok())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
}

/// Returns the complete identity only when metadata names a regular file.
pub fn executable_identity(executable: &Path) -> io::Result<String> {
    let meta = fs::metadata(executable)?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let version = env!("CARGO_PKG_VERSION");
    let mtime_ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
    Ok(format!(
        "{version}+exe.{}.{}.{}.{mtime_ns}",
        meta.dev(),
        meta.ino(),
        meta.size()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::FileTimes, time::Duration};

    #[test]
    fn version_follows_the_executable_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("anyoned");
        let copy = dir.path().join("copy");
        assert_eq!(executable_version(None), env!("CARGO_PKG_VERSION"));
        assert_eq!(
            executable_version(Some(&original)),
            env!("CARGO_PKG_VERSION")
        );

        fs::write(&original, b"executable").unwrap();
        let identity = executable_version(Some(&original));
        assert_eq!(executable_version(Some(&original)), identity);
        let mtime = original.metadata().unwrap().modified().unwrap();
        fs::copy(&original, &copy).unwrap();
        let set_mtime = |path: &Path, time| {
            fs::File::open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(time))
                .unwrap();
        };
        set_mtime(&copy, mtime);
        assert_ne!(executable_version(Some(&copy)), identity);

        fs::write(&original, b"new executable").unwrap();
        set_mtime(&original, mtime);
        let rewritten = executable_version(Some(&original));
        assert_ne!(rewritten, identity);
        set_mtime(&original, mtime + Duration::from_secs(1));
        assert_ne!(executable_version(Some(&original)), rewritten);
    }
}
