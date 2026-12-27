//! What a child program receives from the environment of the driver. A stray
//! secret of the shell stays behind. Everything a program needs in order to
//! behave as it does by hand on this machine goes with it.
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::app::{FORMAT, local};
use crate::message::{Message, msg};

const BASIC: [&str; 6] = ["PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR"];
const LANGUAGE: [&str; 3] = ["LANG", "LANGUAGE", "TZ"];
const DIRECTORIES: [&str; 7] = [
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
];

// A company proxy and its certificates. Without them nothing gets out.
const NETWORK: [&str; 15] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "GIT_SSL_CAINFO",
    "NIX_SSL_CERT_FILE",
];

fn values<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<(OsString, OsString)> {
    names
        .into_iter()
        .filter_map(|name| Some((name.into(), std::env::var_os(name)?)))
        .collect()
}

pub(crate) fn offline() -> Vec<(OsString, OsString)> {
    let names = BASIC.iter().chain(&LANGUAGE).chain(&DIRECTORIES);
    let mut found = values(names.copied());
    found.extend(
        std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(|s| s.starts_with("LC_"))),
    );
    found
}

pub(crate) fn inherited() -> Vec<(OsString, OsString)> {
    let mut found = offline();
    found.extend(network());
    found
}

pub(crate) fn network() -> Vec<(OsString, OsString)> {
    values(NETWORK)
}

// The project names them. A machine without one of them simply has none.
pub(crate) fn selected(names: &[String]) -> Vec<(OsString, OsString)> {
    values(names.iter().map(String::as_str))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    format: u32,
    state: String,
    builds: String,
}

// State and builds form one kit. Changing only one XDG root must not reuse
// or release builds against another database.
pub(crate) struct Kit {
    pub state: PathBuf,
    pub builds: PathBuf,
}

impl Kit {
    pub(crate) fn resolve() -> Result<Self, Message> {
        let state = local("state/autopilot").map_err(Message::from)?;
        let builds = local("share/autopilot").map_err(Message::from)?;
        Ok(Self { state, builds })
    }

    pub(crate) fn state_str(&self) -> Result<&str, Message> {
        self.state.to_str().ok_or_else(|| {
            msg!(
                "{path}: expected a UTF-8 state directory path",
                path = self.state.display()
            )
        })
    }

    pub(crate) fn builds_str(&self) -> Result<&str, Message> {
        self.builds.to_str().ok_or_else(|| {
            msg!(
                "{path}: expected a UTF-8 builds directory path",
                path = self.builds.display()
            )
        })
    }

    fn expected(&self) -> Result<Binding, Message> {
        Ok(Binding {
            format: FORMAT,
            state: self.state_str()?.to_owned(),
            builds: self.builds_str()?.to_owned(),
        })
    }

    fn check_binding(&self, path: &Path, owner_label: &str) -> Result<(), Message> {
        let meta = path.symlink_metadata().map_err(Message::from)?;
        if !meta.is_file() {
            return Err(Message::sentences([
                msg!(
                    "{path}: unexpected link or non-regular file.",
                    path = path.display()
                ),
                msg!("Keep the old installation, builds and state aside, see docs/guide.md"),
            ]));
        }
        let saved: Binding = serde_json::from_reader(File::open(path).map_err(Message::from)?)
            .map_err(|_| {
                Message::sentences([
                    msg!(
                        "{path}: damaged kit binding, expected format {format}.",
                        path = path.display(),
                        format = FORMAT
                    ),
                    msg!("Keep the old installation, builds and state aside, see docs/guide.md"),
                ])
            })?;
        if saved.format != FORMAT {
            return Err(Message::sentences([
                msg!(
                    "{path}: incompatible kit format {found}, expected {format}.",
                    path = path.display(),
                    found = saved.format,
                    format = FORMAT
                ),
                msg!("Keep the old installation, builds and state aside, see docs/guide.md"),
            ]));
        }
        if Path::new(&saved.state) != self.state || Path::new(&saved.builds) != self.builds {
            return Err(Message::sentences([
                msg!(
                    "{owner}: bound to state {saved_state} and builds {saved_builds}, not {state} and {builds}.",
                    owner = owner_label,
                    saved_state = &saved.state,
                    saved_builds = &saved.builds,
                    state = self.state.display(),
                    builds = self.builds.display()
                ),
                msg!(
                    "Use matching XDG_STATE_HOME and XDG_DATA_HOME or keep the old installation, builds and state aside, see docs/guide.md"
                ),
            ]));
        }
        Ok(())
    }

    pub(crate) fn check_state(&self, db_exists: bool) -> Result<(), Message> {
        let kit_path = self.state.join("kit");
        match kit_path.symlink_metadata() {
            Ok(_) => self.check_binding(&kit_path, &self.state.display().to_string()),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if db_exists {
                    return Err(Message::sentences([
                        msg!(
                            "{path}: state directory has no format {format} kit binding.",
                            path = self.state.display(),
                            format = FORMAT
                        ),
                        msg!(
                            "Keep the old installation, builds and state aside, see docs/guide.md"
                        ),
                    ]));
                }
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    pub(crate) fn check_builds(&self, db_exists: bool) -> Result<(), Message> {
        let meta = match self.builds.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if !meta.is_dir() {
            return Err(Message::sentences([
                msg!(
                    "{path}: expected a directory.",
                    path = self.builds.display()
                ),
                msg!("Keep the old installation, builds and state aside, see docs/guide.md"),
            ]));
        }

        // A first run stages its binding in this directory. Inspect the
        // binding and directory contents on the same side of publication.
        let directory = File::open(&self.builds).map_err(Message::from)?;
        directory.lock_shared().map_err(Message::from)?;
        let kit_path = self.builds.join("kit");
        match kit_path.symlink_metadata() {
            Ok(_) => self.check_binding(&kit_path, &self.builds.display().to_string())?,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if fs::read_dir(&self.builds)
                    .map_err(Message::from)?
                    .next()
                    .transpose()
                    .map_err(Message::from)?
                    .is_some()
                {
                    return Err(Message::sentences([
                        msg!(
                            "{path}: builds directory has no format {format} kit binding.",
                            path = self.builds.display(),
                            format = FORMAT
                        ),
                        msg!(
                            "Keep the old installation, builds and state aside, see docs/guide.md"
                        ),
                    ]));
                }
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }

        let marker = self.builds.join("database");
        match marker.symlink_metadata() {
            Ok(meta) if !meta.is_file() => {
                return Err(Message::sentences([
                    msg!(
                        "{path}: unexpected link or non-regular file.",
                        path = marker.display()
                    ),
                    msg!("Keep the old installation, builds and state aside, see docs/guide.md"),
                ]));
            }
            Ok(_) if !db_exists => {
                return Err(Message::sentences([
                    msg!(
                        "{path}: runs.sqlite3 is missing for builds directory {builds}.",
                        path = self.state.join("runs.sqlite3").display(),
                        builds = self.builds.display()
                    ),
                    msg!(
                        "Restore the original state directory or keep the old installation, builds and state aside, see docs/guide.md"
                    ),
                ]));
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn write_binding(&self, dir: &Path) -> Result<(), Message> {
        let expected = self.expected()?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(Message::from)?;
        let kit_path = dir.join("kit");
        if kit_path.symlink_metadata().is_ok() {
            return self.check_binding(&kit_path, &dir.display().to_string());
        }

        let directory = File::open(dir).map_err(Message::from)?;
        directory.lock().map_err(Message::from)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".kit-")
            .tempfile_in(dir)
            .map_err(Message::from)?;
        temp.write_all(&serde_json::to_vec(&expected).map_err(|e| Message::from(e.to_string()))?)
            .map_err(Message::from)?;
        temp.as_file().sync_all().map_err(Message::from)?;
        match temp.persist_noclobber(&kit_path) {
            Ok(_) => directory.sync_all().map_err(Message::from),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
                self.check_binding(&kit_path, &dir.display().to_string())
            }
            Err(e) => Err(e.error.into()),
        }
    }

    pub(crate) fn bind(&self) -> Result<(), Message> {
        self.write_binding(&self.builds)
    }

    pub(crate) fn bind_state(&self) -> Result<(), Message> {
        self.write_binding(&self.state)
    }

    pub(crate) fn mark_database(&self) -> Result<(), Message> {
        let marker = self.builds.join("database");
        match marker.symlink_metadata() {
            Ok(meta) if meta.is_file() => return Ok(()),
            Ok(_) => {
                return Err(msg!(
                    "{path}: unexpected link or non-regular file.",
                    path = marker.display()
                ));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        match File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&marker)
        {
            Ok(file) => {
                file.sync_all().map_err(Message::from)?;
                File::open(&self.builds)
                    .and_then(|f| f.sync_all())
                    .map_err(Message::from)
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                if marker.symlink_metadata().map_err(Message::from)?.is_file() {
                    Ok(())
                } else {
                    Err(msg!(
                        "{path}: unexpected link or non-regular file.",
                        path = marker.display()
                    ))
                }
            }
            Err(e) => Err(e.into()),
        }
    }
}
