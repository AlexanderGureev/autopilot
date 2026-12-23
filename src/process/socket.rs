use std::io;

pub(super) fn tempdir() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new().prefix("ap-").tempdir()?;
    // macOS limits Unix socket paths (sun_path) to 104 bytes.
    if dir.path().join("s").as_os_str().len() < 100 {
        return Ok(dir);
    }
    tempfile::Builder::new().prefix("ap-").tempdir_in("/tmp")
}
