use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nix::sys::signal::Signal;
use signal_hook::{
    SigId,
    consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM},
    flag, low_level,
};

pub(super) struct Signals {
    read: UnixStream,
    flags: [(Signal, Arc<AtomicBool>); 3],
    ids: Vec<SigId>,
}

impl Signals {
    pub(super) fn new() -> io::Result<Self> {
        let (read, write) = UnixStream::pair()?;
        read.set_nonblocking(true)?;

        let flags = [
            (Signal::SIGINT, Arc::new(AtomicBool::new(false))),
            (Signal::SIGTERM, Arc::new(AtomicBool::new(false))),
            (Signal::SIGHUP, Arc::new(AtomicBool::new(false))),
        ];
        let mut signals = Self {
            read,
            flags,
            ids: Vec::with_capacity(7),
        };

        // Register each flag before the wakeup pipe so a reader that drains
        // the pipe first and then swaps the flags can never miss a signal.
        let stop = [SIGINT, SIGTERM, SIGHUP];
        for (i, &sig) in stop.iter().enumerate() {
            signals
                .ids
                .push(flag::register(sig, Arc::clone(&signals.flags[i].1))?);
            signals
                .ids
                .push(low_level::pipe::register(sig, write.try_clone()?)?);
        }
        signals.ids.push(low_level::pipe::register(SIGCHLD, write)?);

        Ok(signals)
    }

    pub(super) fn fd(&self) -> BorrowedFd<'_> {
        self.read.as_fd()
    }

    fn drain(&mut self) {
        let mut buf = [0u8; 64];
        loop {
            match self.read.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    pub(super) fn take(&mut self) -> [Option<Signal>; 3] {
        self.drain();
        self.flags
            .each_ref()
            .map(|(sig, flag)| flag.swap(false, Ordering::AcqRel).then_some(*sig))
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            low_level::unregister(id);
        }
    }
}
