use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    Error,
    activity::{Open, Output, Range},
    control::{Reader, Registry},
    events::Timeline,
    now,
};

pub(crate) struct Wait {
    pub attention: bool,
    pub timeout: Option<Duration>,
}

impl Wait {
    pub fn duration(value: &str) -> Result<Duration, &'static str> {
        crate::core::duration_ms(value)
            .map(Duration::from_millis)
            .ok_or("Укажите положительное целое время с суффиксом s, m или h")
    }

    pub fn observe(
        &self,
        id: &str,
        mut read: impl FnMut(bool) -> Result<Option<(u8, Value)>, Error>,
        elapsed: impl Fn() -> Duration,
        mut sleep: impl FnMut(Duration),
    ) -> Result<(u8, Value), Error> {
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

impl<D: Registry> Reader<D> {
    pub fn refresh(&mut self) -> Result<bool, Error> {
        self.db
            .refresh(&self.id, &mut self.session)
            .map_err(Error::Storage)
    }

    pub fn wait(&mut self, wait: Wait, open: Open) -> Result<(u8, Value), Error> {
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
    }

    pub fn status(&mut self, open: Open) -> Result<Value, Error> {
        let live = self.refresh()?;
        Ok(self
            .session
            .snapshot(&self.id, live, now().map_err(Error::Runtime)?, Some(open)))
    }

    pub fn inspect(
        &mut self,
        node: Option<&str>,
        attempt: Option<&str>,
        open: Open,
    ) -> Result<Value, Error> {
        let live = self.refresh()?;
        if let Some(key) = attempt {
            let a = self.session.attempt(key).map_err(Error::Request)?;
            let mut data =
                self.session
                    .inspect_attempt(&a, &self.id, live, now().map_err(Error::Runtime)?);
            a.observe(&self.id, live, open, &mut data);
            return Ok(data);
        }
        let mut data = self
            .session
            .inspect(node.unwrap(), &self.id, live)
            .map_err(Error::Request)?;
        let mut rows = self.session.exports(data["jobId"].as_str());
        for row in &mut rows {
            let store = super::local("state/autopilot")
                .map_err(Error::io)?
                .join(&self.id)
                .join("artifacts");
            let hash = row["sha256"].as_str().unwrap();
            let size = super::materials::verify(&store, hash)
                .map_err(|e| Error::Storage(format!("artifact {hash}: {e}")))?;
            row["path"] = json!(store.join(hash));
            row["sizeBytes"] = json!(size);
        }
        data["artifacts"] = json!(rows);
        Ok(data)
    }

    pub fn logs(
        &mut self,
        node: Option<&str>,
        attempt: Option<&str>,
        tail: usize,
        open: Open,
    ) -> Result<Value, Error> {
        let live = self.refresh()?;
        if let Some(key) = attempt {
            let a = self.session.attempt(key).map_err(Error::Request)?;
            let mut reader = Output::new(&self.id, &a, Range::Tail(tail), open);
            return Ok(Value::Array(reader.tail(&a, live, tail)));
        }

        let timeline = Timeline {
            run: &self.id,
            live,
            open,
        };
        self.session
            .logs(node.unwrap(), tail, timeline)
            .map(Value::Array)
            .map_err(Error::Request)
    }

    pub fn follow<E: From<Error>>(
        &mut self,
        key: &str,
        tail: usize,
        open: Open,
        connected: impl Fn() -> Result<bool, E>,
        emit: &mut dyn FnMut(Value) -> bool,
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
        emit: &mut dyn FnMut(Value) -> bool,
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

    pub fn inbox(&self) -> Value {
        json!(
            self.session
                .state
                .requests()
                .keys()
                .filter_map(|k| self.session.show(k))
                .collect::<Vec<_>>()
        )
    }
}
