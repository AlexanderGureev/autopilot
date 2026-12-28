// Read just the files belonging to a selected attempt. No child pipes,
// receipt parsing or authority to complete the attempt on this path.
use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

use super::Provider;
use crate::app::Map;
use crate::app::activity::{Activity, Batch, Entry, RECORD, Range, Read};
use crate::app::steps::Source;
use crate::message::{Message, msg};

use super::marks::WINDOW;
use super::provider::Parts;

pub(crate) fn reader(
    root: &Path,
    attempt: &str,
    source: Source,
    providers: &Map<Provider>,
    range: Range,
) -> Result<Read, Message> {
    let path = crate::app::receipt::attempt_dir(root, attempt);
    let format = match source {
        Source::Git => return Err(msg!("Git has no process streams")),
        Source::Command(_) => Format::Text,
        Source::External(_) => Format::Hidden,
        Source::Agent { executor: name, .. } => Format::Provider(
            *providers
                .get(name)
                .ok_or_else(|| msg!("Unknown executor {name}", name))?,
        ),
    };
    let mut reader = Reader::default();
    let mut first = true;
    Ok(Box::new(move |done| {
        // The attachment boundary exists even before the process creates
        // its directory. A file first seen on a later poll is all new.
        let range = if !first && matches!(range, Range::Tail(_)) {
            Range::All
        } else {
            range
        };
        first = false;
        let mut batch = Batch {
            message_from_result: matches!(format, Format::Provider(p) if p.message_from_result()),
            ..Batch::default()
        };
        if let Err(e) = reader.read(&path, format, range, done, &mut batch) {
            batch.error = Some(e.into());
            batch.missing = [true, true];
            batch.more = false;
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

// Find enough complete visible records from the end of each stream.
// An unfinished line is retained even for --tail 0, but is never counted.
fn tail_start(file: &File, size: u64, format: Format, mut n: usize, done: bool) -> io::Result<u64> {
    if n == 0 && done {
        return Ok(size);
    }
    let mut end = size;
    let mut pos = size;
    let mut buf = [0; 8192];
    let mut line = Vec::new();
    while pos > 0 {
        let len = pos.min(buf.len() as u64) as usize;
        pos -= len as u64;
        file.read_exact_at(&mut buf[..len], pos)?;
        for (index, &b) in buf[..len].iter().enumerate().rev() {
            if b != b'\n' {
                if line.len() <= RECORD {
                    line.push(b);
                }
                continue;
            }
            let start = pos + index as u64 + 1;
            if n == 0 {
                return Ok(start);
            }
            if (end < size || done && start < end) && line.len() <= RECORD {
                line.reverse();
                let count = match format {
                    Format::Provider(p) => {
                        let mut batch = Batch::default();
                        p.activity(&line, None, &mut Parts::default(), &mut batch);
                        // One line may hold only the end of a message, so it
                        // cannot tell a copy of the result, which is hidden.
                        let unsure = p.message_from_result();
                        batch
                            .entries
                            .iter()
                            .filter(|e| match e.activity {
                                Activity::Damage(_) => false,
                                Activity::Message(_) => !unsure,
                                _ => true,
                            })
                            .count()
                    }
                    _ => usize::from(std::str::from_utf8(&line).is_ok() && !line.contains(&0)),
                };
                n = n.saturating_sub(count);
                if n == 0 {
                    return Ok(start);
                }
            }
            end = start - 1;
            line.clear();
        }
    }
    Ok(0)
}

#[derive(Default)]
struct Stream {
    after: usize,
    cursor: Cursor,
    line: Vec<u8>,
    skip: bool,
    parts: Parts,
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
                        activity: Activity::Damage(msg!("A long record was skipped")),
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
            Format::Provider(provider) => {
                provider.activity(&self.line, time, &mut self.parts, batch);
            }
            Format::Text => {
                batch
                    .entries
                    .push(self.text(stderr).unwrap_or_else(|| Entry {
                        time,
                        activity: Activity::Damage(msg!(
                            "{stream} · binary or damaged line",
                            stream = if stderr { "stderr" } else { "stdout" }
                        )),
                    }));
            }
            Format::Hidden => unreachable!(),
        }
        self.line.clear();
    }
}

struct Cut {
    done: bool,
    files: [Option<File>; 2],
    sizes: [u64; 2],
    marks: Option<super::marks::Snapshot>,
}

#[derive(Default)]
struct Reader {
    emitted: usize,
    last: usize,
    streams: [Stream; 2],
    index: super::marks::Index,
    cut: Option<Cut>,
}

impl Reader {
    fn snapshot(
        &mut self,
        path: &Path,
        kinds: [Format; 2],
        range: Range,
        done: bool,
        batch: &mut Batch,
    ) -> io::Result<Cut> {
        if !path.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("invalid attempt directory"));
        }
        // A mark precedes its bytes. Marks opened after the files cover
        // everything that is already there.
        let opened =
            ["stdout", "stderr"].map(|name| (name, crate::app::receipt::regular(&path.join(name))));
        let mut sizes = opened
            .each_ref()
            .map(|(_, file)| file.as_ref().map_or(0, |(_, meta)| meta.len()));
        let complete = opened.iter().all(|(_, file)| file.is_ok());
        let marks = super::marks::Snapshot::open(path).and_then(|mut marks| {
            if complete && !done {
                marks.settle(&mut sizes)?;
            }
            Ok(marks)
        });
        let marks = match marks {
            Ok(file) => Some(file),
            Err(e) => {
                batch.gap = Some(msg!(
                    "Marks are unavailable · {error}, the overall order is unknown",
                    error = Message::from(e)
                ));
                None
            }
        };
        let mut cut = Cut {
            done,
            files: [None, None],
            sizes,
            marks,
        };

        for (i, (name, opened)) in opened.into_iter().enumerate() {
            let (file, meta) = match opened {
                Ok(pair) => pair,
                Err(e) => {
                    batch.error = Some(Message::joined(" · ", [name.into(), e.into()]));
                    batch.missing[i] = true;
                    continue;
                }
            };
            let size = sizes[i];
            let stream = &mut self.streams[i];
            let id = (meta.dev(), meta.ino());
            if stream.cursor.identity.is_some_and(|old| old != id)
                || meta.len() < stream.cursor.offset
            {
                batch.gap = Some(if stream.cursor.identity == Some(id) {
                    msg!("{name} was truncated · skipped to byte {size}", name, size)
                } else {
                    msg!("{name} was replaced · skipped to byte {size}", name, size)
                });
                batch.reset = true;
                stream.line.clear();
                stream.parts.clear();
                stream.skip = false;
                stream.cursor.offset = size;
            } else if stream.cursor.identity.is_none() && !matches!(kinds[i], Format::Hidden) {
                let offset = match range {
                    Range::Window if size > WINDOW => {
                        let start = size - WINDOW;
                        let mut prev = [0];
                        file.read_exact_at(&mut prev, start - 1)?;
                        stream.skip = prev[0] != b'\n';
                        batch.gap = Some(msg!(
                            "Output is cut · {name} before byte {start} is outside the window",
                            name,
                            start
                        ));
                        start
                    }
                    Range::Tail(n) => tail_start(&file, size, kinds[i], n, done)?,
                    _ => 0,
                };
                stream.cursor.offset = offset;

                if offset > 0
                    && let Format::Provider(provider) = kinds[i]
                {
                    let mut prefix = vec![0; size.min(4096) as usize];
                    file.read_exact_at(&mut prefix, 0)?;
                    if let Some(end) = prefix.iter().position(|&b| b == b'\n') {
                        let mut initial = Batch::default();
                        provider.activity(
                            &prefix[..end],
                            None,
                            &mut Parts::default(),
                            &mut initial,
                        );
                        batch.session = initial.session;
                    }

                    // A message can begin before the range. Collect its parts
                    // from the lines that will not be shown, including one
                    // that the start of the window has cut.
                    let mut at = offset.saturating_sub(WINDOW);
                    let end = size.min(offset + RECORD as u64);
                    let mut earlier = vec![0; (end - at) as usize];
                    file.read_exact_at(&mut earlier, at)?;
                    for line in earlier.split(|&b| b == b'\n') {
                        if at >= offset {
                            break;
                        }
                        at += line.len() as u64 + 1;
                        provider.activity(line, None, &mut stream.parts, &mut Batch::default());
                    }
                }
            }
            stream.cursor.identity = Some(id);
            if matches!(kinds[i], Format::Hidden) {
                stream.cursor.offset = size;
            } else {
                cut.files[i] = Some(file);
            }
        }
        Ok(cut)
    }

    fn read(
        &mut self,
        path: &Path,
        format: Format,
        range: Range,
        done: bool,
        batch: &mut Batch,
    ) -> io::Result<()> {
        let kinds = [
            format,
            if matches!(format, Format::Provider(_)) {
                Format::Hidden
            } else {
                Format::Text
            },
        ];
        let cut = match self.cut.take() {
            Some(cut) => cut,
            None => self.snapshot(path, kinds, range, done, batch)?,
        };
        batch.sizes = cut.sizes;
        batch.hidden = matches!(format, Format::Provider(_)) && cut.sizes[1] > 0;

        let offsets = self.streams.each_ref().map(|s| s.cursor.offset);
        let mut marks = Vec::new();
        if let Some(file) = &cut.marks {
            match self.index.read(file, range, offsets, cut.sizes, batch) {
                Ok(m) => marks = m,
                Err(e) => {
                    let earlier = batch.gap.take().filter(|_| batch.reset);
                    batch.gap = Some(Message::joined(
                        " · ",
                        earlier.into_iter().chain([e.into()]),
                    ));
                }
            }
        }
        let mut chunks = [Vec::new(), Vec::new()];
        let mut ends = offsets;
        if batch.more {
            for m in &marks {
                ends[m.stream] = ends[m.stream].max(m.end);
            }
        } else {
            ends = cut.sizes;
        }

        for (i, chunk) in chunks.iter_mut().enumerate() {
            let Some(file) = &cut.files[i] else { continue };
            let len = ends[i].saturating_sub(offsets[i]);
            if len > WINDOW {
                batch.more = true;
            }
            chunk.resize(len.min(WINDOW) as usize, 0);
            file.read_exact_at(chunk, offsets[i])?;
        }

        let mut consume = |i: usize, end: u64, time: Option<u64>| {
            let stream = &mut self.streams[i];
            let start = (stream.cursor.offset - offsets[i]) as usize;
            let n = end.saturating_sub(offsets[i]).min(chunks[i].len() as u64) as usize;
            if start >= n {
                return;
            }
            stream.consume(kinds[i], i == 1, &chunks[i][start..n], time, batch);
            stream.cursor.offset = offsets[i] + n as u64;
            if cut.done && stream.cursor.offset == cut.sizes[i] && !stream.line.is_empty() {
                stream.emit(kinds[i], i == 1, batch);
            }
            stream.after = self.emitted + batch.entries.len();
            self.last = i;
        };
        for mark in marks {
            consume(mark.stream, mark.start, None);
            consume(mark.stream, mark.end, Some(mark.time));
        }
        for i in 0..2 {
            consume(i, u64::MAX, None);
        }

        for i in [1 - self.last, self.last] {
            let stream = &mut self.streams[i];
            if stream.line.is_empty() {
                continue;
            }
            if cut.done && !batch.more && cut.files[i].is_some() {
                stream.emit(kinds[i], i == 1, batch);
            } else if matches!(kinds[i], Format::Text)
                && let Some(entry) = stream.text(i == 1)
            {
                batch.partial.push((stream.after, entry));
            }
        }

        self.emitted += batch.entries.len();
        if batch.more {
            self.cut = Some(cut);
        } else if done && !cut.done {
            // Completion arrived between chunks. Take a final snapshot
            // before treating any unfinished packet as EOF.
            batch.more = true;
        }
        Ok(())
    }
}
