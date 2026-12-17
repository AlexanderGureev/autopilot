// Read just the files belonging to a selected attempt. No child pipes,
// receipt parsing or authority to complete the attempt on this path.
use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

use rustix::fs::{Mode, OFlags, open, openat};

use super::{Provider, files};
use crate::app::Map;
use crate::app::activity::{Activity, Batch, Entry, Read};
use crate::app::steps::{Attempt, Source};

const WINDOW: u64 = 128 * 1024;
const RECORD: usize = 32 * 1024;

pub(crate) fn reader(
    root: &Path,
    attempt: &Attempt,
    providers: &Map<Provider>,
) -> Result<Read, String> {
    let path = root.join(files::key(&attempt.action.attempt_id));
    let format = match attempt.source {
        Source::Git => return Err("Git не имеет потоков процесса".into()),
        Source::Command(_) => Format::Text,
        Source::External(_) => Format::Hidden,
        Source::Agent(name) => Format::Provider(
            *providers
                .get(name)
                .ok_or_else(|| format!("Неизвестный исполнитель {name}"))?,
        ),
    };
    let mut reader = Reader::default();
    Ok(Box::new(move |done| {
        let mut batch = Batch::default();
        if let Err(e) = reader.read(&path, format, done, &mut batch) {
            batch.error = Some(e.to_string());
        }
        batch
    }))
}

#[derive(Clone, Copy)]
enum Format {
    Text,
    Hidden,
    Provider(Provider),
}

#[derive(Default)]
struct Cursor {
    identity: Option<(u64, u64)>,
    offset: u64,
}

#[derive(Default)]
struct Chunk {
    start: u64,
    bytes: Vec<u8>,
}

impl Cursor {
    fn read(
        &mut self,
        dir: &File,
        name: &str,
        published: Option<u64>,
        kind: Format,
        batch: &mut Batch,
    ) -> io::Result<Chunk> {
        let (file, meta) = files::regular(dir, name)?;

        let identity = (meta.dev(), meta.ino());
        // An index may be lost or rewound independently. Only the
        // material itself can tell us that this stream was truncated.
        let end = published
            .filter(|&n| n >= self.offset && n != 0)
            .map_or(meta.len(), |n| n.min(meta.len()));
        if self.identity.is_some_and(|old| old != identity) || end < self.offset {
            batch.reset = true;
            let change = if end < self.offset && self.identity == Some(identity) {
                "сокращён"
            } else {
                "заменён"
            };
            batch.gap = Some(format!("{name} {change} · пропуск"));
            self.offset = end;
        }
        self.identity = Some(identity);

        let start = self.offset.max(end.saturating_sub(WINDOW + 1));
        // A late observer may have missed the provider's initial session ID.
        // Read only the first packet header once, never replay its content.
        if self.offset == 0
            && start != 0
            && let Format::Provider(provider) = kind
        {
            let mut prefix = [0; 4096];
            file.read_exact_at(&mut prefix, 0)?;
            if let Some(end) = prefix.iter().position(|&b| b == b'\n') {
                let mut initial = Batch::default();
                provider.activity(&prefix[..end], None, &mut initial);
                batch.session = initial.session;
            }
        }

        let mut bytes = vec![0; (end - start) as usize];
        file.read_exact_at(&mut bytes, start)?;
        self.offset = end;
        Ok(Chunk { start, bytes })
    }
}

#[derive(Default)]
struct Stream {
    after: usize,
    cursor: Cursor,
    line: Vec<u8>,
    skip: bool,
    time: Option<u64>,
}

impl Stream {
    fn consume(
        &mut self,
        format: Format,
        stderr: bool,
        bytes: &[u8],
        time: Option<u64>,
        batch: &mut Batch,
    ) {
        for &byte in bytes {
            self.time = time;
            if byte == b'\n' {
                if !self.skip {
                    self.emit(format, stderr, batch);
                }
                self.skip = false;
            } else if !self.skip {
                if self.line.len() == RECORD {
                    self.line.clear();
                    self.skip = true;
                    batch.entries.push(Entry {
                        time,
                        activity: Activity::Damage("Длинная запись пропущена".into()),
                    });
                } else {
                    self.line.push(byte);
                }
            }
        }
    }

    fn text(&self, stderr: bool) -> Option<Entry> {
        let text = std::str::from_utf8(&self.line)
            .ok()
            .filter(|s| !s.contains('\0'))?;
        let activity = if stderr {
            Activity::Stderr(text.into())
        } else {
            Activity::Stdout(text.into())
        };
        Some(Entry {
            time: self.time,
            activity,
        })
    }

    fn emit(&mut self, format: Format, stderr: bool, batch: &mut Batch) {
        let time = self.time;
        match format {
            Format::Provider(provider) => provider.activity(&self.line, time, batch),
            Format::Text => {
                batch
                    .entries
                    .push(self.text(stderr).unwrap_or_else(|| Entry {
                        time,
                        activity: Activity::Damage(format!(
                            "{} · бинарная или повреждённая строка",
                            if stderr { "stderr" } else { "stdout" }
                        )),
                    }));
            }
            Format::Hidden => unreachable!(),
        }
        self.line.clear();
    }
}

#[derive(Default)]
struct Reader {
    emitted: usize,
    last: usize,
    streams: [Stream; 2],
    index: super::marks::Index,
}

impl Reader {
    fn read(
        &mut self,
        path: &Path,
        format: Format,
        done: bool,
        batch: &mut Batch,
    ) -> io::Result<()> {
        let flags = files::FLAGS | OFlags::DIRECTORY;
        let root = open(path.parent().unwrap(), flags, Mode::empty())?;
        let dir = File::from(openat(
            root,
            path.file_name().unwrap(),
            flags,
            Mode::empty(),
        )?);
        let marks = match self.index.read(&dir) {
            Ok(marks) => Some(marks),
            Err(e) => {
                self.index = Default::default();
                if e.kind() != io::ErrorKind::NotFound {
                    batch.gap = Some("Повреждены метки вывода".into());
                }
                None
            }
        };

        let kinds = [
            format,
            if matches!(format, Format::Provider(_)) {
                Format::Hidden
            } else {
                Format::Text
            },
        ];
        let mut chunks = [Chunk::default(), Chunk::default()];
        for (i, name) in ["stdout", "stderr"].into_iter().enumerate() {
            if matches!(kinds[i], Format::Hidden) {
                continue;
            }
            let stream = &mut self.streams[i];
            let old = stream.cursor.offset;
            let published = marks.as_ref().filter(|_| !done).map(|_| self.index.ends[i]);
            let chunk = match stream.cursor.read(&dir, name, published, kinds[i], batch) {
                Ok(chunk) => chunk,
                Err(e) => {
                    batch.error = Some(format!("{name} · {e}"));
                    continue;
                }
            };
            if chunk.start != old {
                stream.line.clear();
                stream.skip = true;
                if !batch.reset {
                    batch.gap = Some(if old == 0 {
                        "Вывод усечён".into()
                    } else {
                        "Пропуск вывода".into()
                    });
                }
            }
            chunks[i] = chunk;
        }
        if batch.reset {
            for stream in &mut self.streams {
                stream.line.clear();
                stream.skip = false;
            }
            return Ok(());
        }

        // Use the receipt order in the index. Before its first retained
        // range, and without an index, only per-stream order is known.
        let mut consume = |i: usize, end: u64, time: Option<u64>| {
            let chunk = &chunks[i];
            let stream = &mut self.streams[i];
            let start = stream
                .cursor
                .offset
                .saturating_sub(chunk.bytes.len() as u64);
            let n = end.saturating_sub(start).min(chunk.bytes.len() as u64) as usize;
            let at = chunk.start.saturating_sub(start) as usize;
            if n > at {
                stream.consume(kinds[i], i == 1, &chunk.bytes[at..n], time, batch);
                stream.after = self.emitted + batch.entries.len();
                self.last = i;
                chunks[i].start = start + n as u64;
            }
        };
        for mark in marks.into_iter().flatten() {
            consume(mark.stream, mark.start, None);
            consume(mark.stream, mark.end, Some(mark.time));
        }
        for i in 0..2 {
            consume(i, u64::MAX, None);
        }

        // Unterminated text stays at its receipt position, including at
        // EOF. A partial JSON packet is never exposed as an event.
        for i in [1 - self.last, self.last] {
            let stream = &mut self.streams[i];
            if stream.line.is_empty() {
                continue;
            }

            if matches!(kinds[i], Format::Text)
                && let Some(entry) = stream.text(i == 1)
            {
                batch.partial.push((stream.after, entry));
                continue;
            }

            if done {
                stream.emit(kinds[i], i == 1, batch);
            }
        }
        self.emitted += batch.entries.len();
        Ok(())
    }
}
