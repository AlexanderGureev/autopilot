// The two drain workers share only this writer. A record publishes the
// complete byte ranges available in both files after one read from a pipe.
// Readers take no lock. Rotation replaces the index, never the output.
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tempfile::NamedTempFile;

const NAME: &str = "activity";
const SIZE: usize = 32;
const LIMIT: usize = 2048 * SIZE;

pub(super) struct Writer {
    path: PathBuf,
    file: File,
    bytes: usize,
    ends: [u64; 2],
}

pub(super) type Shared = Arc<Mutex<Option<Writer>>>;

pub(super) fn create(dir: &Path) -> Shared {
    let path = dir.join(NAME);
    let writer = File::create_new(&path).ok().map(|file| Writer {
        path,
        file,
        bytes: 0,
        ends: [0; 2],
    });
    Arc::new(Mutex::new(writer))
}

impl Writer {
    fn append(&mut self, index: usize, n: usize) -> io::Result<()> {
        let time = crate::app::now().map_err(io::Error::other)?;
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
        if self.bytes == LIMIT {
            let mut file = NamedTempFile::new_in(self.path.parent().unwrap())?;
            file.write_all(&bytes)?;
            self.file = file.persist(&self.path)?;
            self.bytes = SIZE;
        } else {
            self.file.write_all(&bytes)?;
            self.bytes += SIZE;
        }
        Ok(())
    }
}

pub(super) fn received(writer: &Shared, index: usize, n: usize) {
    let mut guard = writer.lock().unwrap();
    if let Some(w) = guard.as_mut()
        && w.append(index, n).is_err()
    {
        // Losing observation is not a pipe error. Without the index readers
        // fall back to un-timed ranges in the two full output files.
        let _ = std::fs::remove_file(&w.path);
        *guard = None;
    }
}

#[derive(Default)]
pub(super) struct Index {
    identity: Option<(u64, u64)>,
    offset: u64,
    pub ends: [u64; 2],
}

pub(super) struct Mark {
    pub time: u64,
    pub stream: usize,
    pub start: u64,
    pub end: u64,
}

impl Index {
    pub fn read(&mut self, dir: &File) -> io::Result<Vec<Mark>> {
        let (file, metadata) = super::files::regular(dir, NAME)?;
        let damaged = || io::Error::other("повреждены метки вывода");
        if metadata.len() > LIMIT as u64 {
            return Err(damaged());
        }
        let identity = (metadata.dev(), metadata.ino());
        let size = metadata.len() / SIZE as u64 * SIZE as u64;
        if self.identity != Some(identity) || size < self.offset {
            *self = Self {
                identity: Some(identity),
                ..Default::default()
            };
        }

        let mut bytes = vec![0; (size - self.offset) as usize];
        file.read_exact_at(&mut bytes, self.offset)?;
        let mut marks = Vec::new();
        let mut previous = self.ends;
        for record in bytes.as_chunks::<SIZE>().0 {
            let value = |i: usize| u64::from_le_bytes(record[i..i + 8].try_into().unwrap());
            let ends = [value(8), value(16)];
            let stream = (value(24) & 1) as usize;
            let len = value(24) >> 1;
            let end = ends[stream];
            let start = end.checked_sub(len).ok_or_else(damaged)?;
            if len == 0
                || (self.offset != 0 || !marks.is_empty())
                    && (start != previous[stream] || ends[1 - stream] != previous[1 - stream])
            {
                return Err(damaged());
            }
            marks.push(Mark {
                time: value(0),
                stream,
                start,
                end,
            });
            previous = ends;
        }
        self.ends = previous;
        self.offset = size;
        Ok(marks)
    }
}
