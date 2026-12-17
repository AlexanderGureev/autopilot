// Only the selected attempt has a reader. A slow read may finish after a
// selection change, but its private receiver goes away with the old view.
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

use super::steps::Attempt;

pub(crate) enum Activity {
    Stdout(String),
    Stderr(String),
    Message(String),
    Tool { name: String, target: String },
    Result { success: bool, output: String },
    Damage(String),
}

pub(crate) struct Entry {
    pub time: Option<u64>,
    pub activity: Activity,
}

#[derive(Default)]
pub(crate) struct Batch {
    pub entries: Vec<Entry>,
    pub partial: Vec<(usize, Entry)>,
    pub session: Option<String>,
    pub gap: Option<String>,
    pub error: Option<String>,
    pub reset: bool,
}

pub(crate) type Read = Box<dyn FnMut(bool) -> Batch + Send>;
pub(crate) type Open = fn(&str, &Attempt) -> Result<Read, String>;

struct Reader {
    request: SyncSender<bool>,
    replies: Receiver<Batch>,
    pending: bool,
}

#[derive(Default)]
pub(crate) struct Feed {
    reader: Option<Reader>,
    pub entries: VecDeque<Entry>,
    pub partial: Vec<(usize, Entry)>,
    pub session: Option<String>,
    pub error: Option<String>,
    pub gap: Option<String>,
    pub dropped: usize,
    bytes: usize,
}

impl Entry {
    fn size(&self) -> usize {
        match &self.activity {
            Activity::Tool { name, target } => name.len() + target.len(),
            Activity::Result { output, .. }
            | Activity::Message(output)
            | Activity::Stdout(output)
            | Activity::Stderr(output)
            | Activity::Damage(output) => output.len(),
        }
    }
}

impl Feed {
    pub fn open(run: &str, attempt: &Attempt, open: Open) -> Self {
        let start = || -> Result<Reader, String> {
            let mut read = open(run, attempt)?;
            let (request, requests) = mpsc::sync_channel(1);
            let (reply, replies) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .spawn(move || {
                    while let Ok(done) = requests.recv() {
                        if reply.send(read(done)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;

            Ok(Reader {
                request,
                replies,
                pending: false,
            })
        };
        let mut feed = Self::default();
        match start() {
            Ok(reader) => feed.reader = Some(reader),
            Err(e) => feed.error = Some(e),
        }
        feed
    }

    pub fn poll(&mut self, done: bool) {
        let Some(reader) = &mut self.reader else {
            return;
        };
        let batch = match reader.replies.try_recv() {
            Ok(batch) => {
                reader.pending = false;
                Some(batch)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.error = Some("Чтение прервано".into());
                self.reader = None;
                return;
            }
        };
        if !reader.pending {
            reader.pending = reader.request.try_send(done).is_ok();
        }

        if let Some(batch) = batch {
            self.append(batch);
        }
    }

    fn append(&mut self, batch: Batch) {
        if batch.reset {
            self.dropped += self.entries.len();
            self.entries.clear();
            self.bytes = 0;
            self.session = None;
        }
        if let Some(session) = batch.session {
            self.session = Some(session);
        }
        self.partial = batch.partial;
        self.error = batch.error;
        if batch.gap.is_some() {
            self.gap = batch.gap;
        }
        for entry in batch.entries {
            self.bytes += entry.size();
            self.entries.push_back(entry);
            while self.entries.len() > 1024 || self.bytes > 128 * 1024 {
                self.bytes -= self.entries.pop_front().unwrap().size();
                self.dropped += 1;
            }
        }
    }
}
