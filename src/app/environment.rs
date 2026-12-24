//! What a child program receives from the environment of the driver. A stray
//! secret of the shell stays behind. Everything a program needs in order to
//! behave as it does by hand on this machine goes with it.
use std::ffi::OsString;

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

pub(crate) fn inherited() -> Vec<(OsString, OsString)> {
    let names = BASIC.iter().chain(&LANGUAGE).chain(&DIRECTORIES);
    let mut found = values(names.chain(&NETWORK).copied());
    found.extend(
        std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(|s| s.starts_with("LC_"))),
    );
    found
}

pub(crate) fn network() -> Vec<(OsString, OsString)> {
    values(NETWORK)
}

// The project names them. A machine without one of them simply has none.
pub(crate) fn selected(names: &[String]) -> Vec<(OsString, OsString)> {
    values(names.iter().map(String::as_str))
}
