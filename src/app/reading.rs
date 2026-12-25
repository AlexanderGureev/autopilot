use std::time::{Duration, Instant};

use super::{activity::Line, events::Entry, inspection::Inspection, view::Summary};

use super::{
    Error,
    activity::{Open, Output, Range},
    control::{Reader, Registry},
    events::Timeline,
    now,
};
use crate::message::msg;

pub(crate) struct Wait {
    pub attention: bool,
    pub timeout: Option<Duration>,
}

impl Wait {
    pub fn duration(value: &str) -> Result<Duration, &'static str> {
        crate::core::duration_ms(value)
            .map(Duration::from_millis)
            .ok_or("expected a positive whole duration with the suffix s, m or h")
    }

    pub fn observe(
        &self,
        id: &str,
        mut read: impl FnMut(bool) -> Result<Option<(u8, Summary)>, Error>,
        elapsed: impl Fn() -> Duration,
        mut sleep: impl FnMut(Duration),
    ) -> Result<(u8, Summary), Error> {
        loop {
            // The final read must start at or after the deadline. A read
            // which merely crossed it cannot decide a timeout.
            let expired = self.timeout.is_some_and(|limit| elapsed() >= limit);
            if let Some(result) = read(self.attention)? {
                return Ok(result);
            }
            if expired {
                return Err(Error::WaitTimeout(id.into()));
            }

            let poll = Duration::from_millis(50);
            let delay = self
                .timeout
                .map_or(poll, |limit| poll.min(limit.saturating_sub(elapsed())));
            if !delay.is_zero() {
                sleep(delay);
            }
        }
    }
}

impl super::view::Artifact {
    pub fn label(&self) -> String {
        self.index.map_or_else(
            || self.name.clone(),
            |index| format!("{}[{index}]", self.name),
        )
    }

    pub(super) fn locate(&mut self, run: &str) -> Result<std::path::PathBuf, Error> {
        let store = super::local("state/autopilot")
            .map_err(Error::io)?
            .join(run)
            .join("artifacts");
        self.path = Some(store.join(&self.sha256).display().to_string());
        Ok(store)
    }
}
impl Summary {
    pub fn located(mut self) -> Result<Self, Error> {
        if let Some(run) = &self.run_id {
            for file in &mut self.artifacts {
                file.locate(run)?;
            }
        }
        Ok(self)
    }
}

impl super::Session {
    pub(super) fn observed_summary(
        &self,
        id: &str,
        live: bool,
        open: Open,
    ) -> Result<Summary, Error> {
        self.snapshot(id, live, now().map_err(Error::Runtime)?, Some(open))
            .located()
    }
}

impl<D: Registry> Reader<D> {
    pub fn refresh(&mut self) -> Result<bool, Error> {
        self.db
            .refresh(&self.id, &mut self.session)
            .map_err(Error::Storage)
    }

    pub fn wait(&mut self, wait: Wait, open: Open) -> Result<(u8, Summary), Error> {
        let start = Instant::now();
        wait.observe(
            &self.id,
            |attention| {
                let active = self
                    .db
                    .refresh(&self.id, &mut self.session)
                    .map_err(Error::Storage)?;
                Ok(self.session.wait(
                    &self.id,
                    active,
                    attention,
                    now().map_err(Error::Runtime)?,
                    Some(open),
                ))
            },
            || start.elapsed(),
            std::thread::sleep,
        )
        .and_then(|(code, s)| Ok((code, s.located()?)))
    }

    pub fn status(&mut self, open: Open) -> Result<Summary, Error> {
        let live = self.refresh()?;
        self.session.observed_summary(&self.id, live, open)
    }

    pub fn watch<E: From<Error>>(
        &mut self,
        since: Option<usize>,
        open: Open,
        connected: impl Fn() -> Result<bool, E>,
        emit: &mut dyn FnMut(Summary) -> bool,
    ) -> Result<(), E> {
        let mut cursor = since;
        let mut receipts = self.session.receipts.len();
        let mut was_live = false;
        loop {
            let live = self.refresh()?;
            let s = &self.session;
            // A delivery or a lost driver can change the operator's next step
            // without advancing the event cursor.
            if cursor.is_none_or(|n| n < s.history.len())
                || cursor == Some(s.history.len())
                    && (receipts != s.receipts.len() || was_live && !live)
            {
                if !emit(s.observed_summary(&self.id, live, open)?) {
                    break;
                }
                cursor = Some(s.history.len());
                receipts = s.receipts.len();
            }
            if !live || !connected()? {
                break;
            }
            was_live = true;
        }
        Ok(())
    }

    pub fn inspect(
        &mut self,
        node: Option<&str>,
        attempt: Option<&str>,
        open: Open,
    ) -> Result<Inspection, Error> {
        let live = self.refresh()?;
        if let Some(key) = attempt {
            let a = self.session.attempt(key).map_err(Error::Request)?;
            let mut data =
                self.session
                    .inspect_attempt(&a, &self.id, live, now().map_err(Error::Runtime)?);
            data.activity = Some(a.observe(
                &self.id,
                live,
                open,
                Some(&mut data.session),
                |entry| entry.data(key),
                std::convert::identity,
            ));
            return Ok(Inspection::Attempt(Box::new(data)));
        }
        let mut data = self
            .session
            .inspect_at(
                node.ok_or_else(|| Error::Request(msg!("Give a step or an attempt")))?,
                &self.id,
                live,
                now().map_err(Error::Runtime)?,
            )
            .map_err(Error::Request)?;
        for row in &mut data.artifacts {
            let store = row.locate(&self.id)?;
            let hash = &row.sha256;
            let size = super::materials::verify(&store, hash)
                .map_err(|e| Error::Storage(format!("artifact {hash}: {e}").into()))?;

            row.size_bytes = Some(size);
        }
        Ok(Inspection::Nodes(Box::new(data)))
    }

    pub fn logs(
        &mut self,
        node: Option<&str>,
        attempt: Option<&str>,
        tail: usize,
        open: Open,
    ) -> Result<Vec<Line>, Error> {
        let live = self.refresh()?;
        if let Some(key) = attempt {
            let a = self.session.attempt(key).map_err(Error::Request)?;
            let mut reader = Output::new(&self.id, &a, Range::Tail(tail), open);
            return Ok(reader.tail(&a, live, tail));
        }

        let timeline = Timeline {
            run: &self.id,
            live,
            open,
        };
        self.session
            .logs(
                node.ok_or_else(|| Error::Request(msg!("Give a step or an attempt")))?,
                tail,
                timeline,
            )
            .map_err(Error::Request)
    }

    pub fn follow<E: From<Error>>(
        &mut self,
        key: &str,
        tail: usize,
        open: Open,
        connected: impl Fn() -> Result<bool, E>,
        emit: &mut dyn FnMut(Line) -> bool,
    ) -> Result<(), E> {
        let mut live = self.refresh()?;
        let a = self.session.attempt(key).map_err(Error::Request)?;
        if tail == 0 && a.output_done(live) {
            return Ok(());
        }

        let mut reader = Output::new(&self.id, &a, Range::Tail(tail), open);
        let mut done = a.output_done(live);
        for row in reader.tail(&a, live, tail) {
            if !emit(row) {
                return Ok(());
            }
        }

        while !done {
            if !reader.more && !connected()? {
                break;
            }
            live = self.refresh()?;
            let a = self.session.attempt(key).map_err(Error::Storage)?;
            for row in reader.follow(&a, live) {
                if !emit(row) {
                    return Ok(());
                }
            }
            done = !reader.more && a.output_done(live);
        }
        Ok(())
    }

    pub fn events(
        &mut self,
        attempt: Option<&str>,
        since: usize,
        open: Option<Open>,
        emit: &mut dyn FnMut(Entry) -> bool,
    ) -> Result<(), Error> {
        let live = self.refresh()?;
        if let Some(key) = attempt {
            self.session.attempt(key).map_err(Error::Request)?;
        }
        let cut = open.map(|open| Timeline {
            run: &self.id,
            live,
            open,
        });
        self.session.events(attempt, since, cut, emit);
        Ok(())
    }

    pub fn inbox(&self) -> Vec<super::view::InboxItem> {
        self.session.inbox()
    }
}
