// The two drain workers share only this writer. A record publishes the
// complete byte ranges of both files after one read from a pipe. It precedes
// its bytes, so output without a record has no known time at all. Readers only
// consume complete records, without locking the writer.
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::message::msg;

pub(super) const WINDOW: u64 = 128 * 1024;
const NAME: &str = "activity";
const SIZE: usize = 32;
const MARKS_PER_READ: u64 = 2048;

pub(super) struct Writer {
    file: File,
    ends: [u64; 2],
}

pub(super) type Shared = Arc<Mutex<Option<Writer>>>;

pub(super) fn create(dir: &Path) -> Shared {
    let path = dir.join(NAME);
    let writer = File::create_new(&path)
        .ok()
        .map(|file| Writer { file, ends: [0; 2] });
    Arc::new(Mutex::new(writer))
}

impl Writer {
    fn append(&mut self, index: usize, n: usize) -> io::Result<()> {
        let time = crate::app::now()?;
        self.ends[index] += n as u64;
        let fields = [
            time,
            self.ends[0],
            self.ends[1],
            ((n as u64) << 1) | index as u64,
        ];
        let mut bytes = [0; SIZE];
        for (chunk, value) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(fields) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        self.file.write_all(&bytes)
    }
}

// Call before the bytes themselves are written.
pub(super) fn received(writer: &Shared, index: usize, n: usize) {
    let mut guard = writer.lock().unwrap();
    if let Some(w) = guard.as_mut()
        && w.append(index, n).is_err()
    {
        // Preserve the complete prefix even if the last write was partial.
        *guard = None;
    }
}

#[derive(Default)]
pub(super) struct Index {
    identity: Option<(u64, u64)>,
    offset: u64,
    ends: [u64; 2],
    last: Option<u64>,
    broken: bool,
}

pub(super) struct Mark {
    pub time: u64,
    pub stream: usize,
    pub start: u64,
    pub end: u64,
}

use crate::app::activity::{Batch, Range};

pub(super) struct Snapshot {
    file: File,
    size: u64,
    identity: (u64, u64),
}

impl Snapshot {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let (file, meta) = crate::app::receipt::regular(&dir.join(NAME))?;
        Ok(Self {
            file,
            size: meta.len(),
            identity: (meta.dev(), meta.ino()),
        })
    }

    fn ends(&self, index: u64) -> io::Result<[u64; 2]> {
        let mut buf = [0; 16];
        self.file.read_exact_at(&mut buf, index * SIZE as u64 + 8)?;
        Ok([field(&buf, 0), field(&buf, 8)])
    }

    // How many records lie within these bounds. Both ends only grow.
    fn within(&self, bounds: [u64; 2]) -> io::Result<u64> {
        let mut low = 0;
        let mut high = self.size / SIZE as u64;
        while low < high {
            let i = (low + high) / 2;
            let ends = self.ends(i)?;
            if ends[0] <= bounds[0] && ends[1] <= bounds[1] {
                low = i + 1;
            } else {
                high = i;
            }
        }
        Ok(low)
    }

    // The bytes of the last records may still be on their way. Leave these
    // records and everything after them to the next snapshot.
    pub fn settle(&mut self, sizes: &mut [u64; 2]) -> io::Result<()> {
        let n = self.within(*sizes)?;
        if n < self.size / SIZE as u64 {
            *sizes = if n == 0 { [0; 2] } else { self.ends(n - 1)? };
            self.size = n * SIZE as u64;
        }
        Ok(())
    }

    fn start(&self, range: Range, offsets: [u64; 2]) -> io::Result<u64> {
        match range {
            Range::All => Ok(0),
            Range::Window => Ok((self.size / SIZE as u64).saturating_sub(MARKS_PER_READ)),
            Range::Tail(_) => Ok(self.within(offsets)?.saturating_sub(1)),
        }
    }
}

fn field(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

impl Index {
    pub fn read(
        &mut self,
        file: &Snapshot,
        range: Range,
        offsets: [u64; 2],
        sizes: [u64; 2],
        batch: &mut Batch,
    ) -> io::Result<Vec<Mark>> {
        let size = file.size / SIZE as u64;
        if self.identity.is_none() {
            self.identity = Some(file.identity);
            self.offset = file.start(range, offsets)?;
            if self.offset > 0 {
                self.ends = file.ends(self.offset - 1)?;
                if matches!(range, Range::Window) {
                    batch.gap = Some(msg!(
                        "Marks before portion {n} are outside the window",
                        n = self.offset + 1
                    ));
                }
            }
        }

        if self.identity != Some(file.identity) || size < self.offset {
            self.broken = true;
        }
        if self.broken {
            return Err(msg!("Marks were replaced, truncated or damaged").into());
        }

        let mut marks = Vec::new();
        let count = (size - self.offset).min(MARKS_PER_READ) as usize;
        let mut bytes = vec![0; count * SIZE];
        file.file
            .read_exact_at(&mut bytes, self.offset * SIZE as u64)?;
        for record in bytes.as_chunks::<SIZE>().0 {
            let ends = [field(record, 8), field(record, 16)];
            let stream = (field(record, 24) & 1) as usize;
            let len = field(record, 24) >> 1;
            let start = self.ends[stream];
            let end = ends[stream];

            if len == 0
                || start.checked_add(len) != Some(end)
                || ends[1 - stream] != self.ends[1 - stream]
                || end > sizes[stream]
            {
                self.broken = true;
                batch.gap = Some(msg!(
                    "Mark {n} is damaged · stream {stream}, bytes {start}..{end}",
                    n = self.offset + 1,
                    stream,
                    start,
                    end
                ));
                break;
            }
            if !marks.is_empty() && end.saturating_sub(offsets[stream]) > WINDOW {
                break;
            }

            let time = field(record, 0);
            marks.push(Mark {
                time,
                stream,
                start,
                end,
            });
            self.ends = ends;
            self.last = Some(time);
            self.offset += 1;
        }
        batch.more = !self.broken && self.offset < size;
        if !batch.more && !self.broken {
            if self.ends != sizes || !file.size.is_multiple_of(SIZE as u64) {
                batch.gap = Some(msg!(
                    "Marks are incomplete · bounds {ends}..{sizes}, the overall order is unknown",
                    ends = format!("{:?}", self.ends),
                    sizes = format!("{sizes:?}")
                ));
            }
            if self.ends == sizes {
                batch.last_output = self.last;
            }
        }
        Ok(marks)
    }
}
