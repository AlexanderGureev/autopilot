use std::io::{self, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer},
};

use crate::app::protocol;

// Serde accepts positional arrays for structs. Session metadata and
// individual messages must instead carry named fields on the wire.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Fields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = T;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map))
            }
        }
        input
            .deserialize_map(Fields(std::marker::PhantomData))
            .map(Self)
    }
}

#[derive(Deserialize)]
struct Export {
    info: Object<Info>,
    #[serde(deserialize_with = "last_turn")]
    messages: Turn,
}

#[derive(Deserialize)]
struct Info {
    id: String,
    location: Object<Location>,
}

#[derive(Deserialize)]
struct Location {
    directory: String,
}

#[derive(Deserialize)]
struct Message {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    outcome: Option<String>,
    error: Option<IgnoredAny>,
}

enum Turn {
    Empty,
    User(String),
    Answered(String),
    Complete(String),
    Rejected(&'static str),
}

fn last_turn<'de, D: Deserializer<'de>>(input: D) -> Result<Turn, D::Error> {
    struct Messages;
    impl<'de> Visitor<'de> for Messages {
        type Value = Turn;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("session messages")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Turn, A::Error> {
            let mut turn = Turn::Empty;
            while let Some(Object(message)) = seq.next_element::<Object<Message>>()? {
                turn = match (message.kind.as_str(), turn) {
                    ("user", _) => Turn::User(message.text.unwrap_or_default()),
                    ("assistant", Turn::User(text)) => Turn::Answered(text),
                    ("idle", Turn::User(_)) => Turn::Rejected("missing assistant response"),
                    ("idle", Turn::Answered(text)) => {
                        if message.outcome.as_deref() == Some("succeeded")
                            && message.error.is_none()
                        {
                            Turn::Complete(text)
                        } else {
                            Turn::Rejected("previous turn did not succeed")
                        }
                    }
                    // An idle closes exactly one turn. Later events cannot repair it.
                    (_, turn) => turn,
                };
            }
            Ok(turn)
        }
    }
    input.deserialize_seq(Messages)
}

impl Export {
    fn verify(self, id: &str, expected: &protocol::TurnAddress) -> io::Result<()> {
        let Object(Info {
            id: actual,
            location: Object(location),
        }) = self.info;
        if actual != id {
            return Err(io::Error::other("different exported session"));
        }
        let dir = Path::new(&location.directory);
        let here = std::fs::metadata(".")?;
        if !dir.is_absolute()
            || !dir
                .metadata()
                .is_ok_and(|d| d.dev() == here.dev() && d.ino() == here.ino())
        {
            return Err(io::Error::other("different session directory"));
        }
        let text = match self.messages {
            Turn::Empty => return Err(io::Error::other("missing user request")),
            Turn::User(_) => return Err(io::Error::other("missing assistant response")),
            Turn::Answered(_) => return Err(io::Error::other("missing idle after response")),
            Turn::Rejected(reason) => return Err(io::Error::other(reason)),
            Turn::Complete(text) => text,
        };
        let invalid = || io::Error::other("invalid previous request");
        let mut task = protocol::object_with_envelope(&text, 6).map_err(|_| invalid())?;
        let request = task
            .get_mut("request")
            .filter(|v| v.is_object())
            .ok_or_else(invalid)?;
        let previous: protocol::TurnAddress =
            serde_json::from_value(request.take()).map_err(|_| invalid())?;
        if &previous != expected {
            return Err(io::Error::other(
                "last request belongs to a different attempt",
            ));
        }
        Ok(())
    }
}

// Bound the JSON reader's scratch space even for one unterminated string.
// A transcript may contain arbitrarily many messages. Between unescaped
// quotes allow a full reply, including JSON's six-byte Unicode escapes.
struct Bounded<R> {
    reader: R,
    size: usize,
    escaped: bool,
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        for &byte in &buf[..n] {
            if byte == b'"' && !self.escaped {
                self.size = 0;
            } else {
                self.size += 1;
                if self.size > protocol::RESPONSE * 6 {
                    return Err(io::Error::other("oversized export field"));
                }
            }
            self.escaped = byte == b'\\' && !self.escaped;
        }
        Ok(n)
    }
}

pub(super) fn verify(
    program: &str,
    url: &str,
    id: &str,
    expected: &protocol::TurnAddress,
) -> io::Result<()> {
    let mut child = Command::new(program)
        .args(["session", "export", id, "--server", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| io::Error::other("session export unavailable"))?;
    let stream = Bounded {
        reader: child.stdout.take().unwrap(),
        size: 0,
        escaped: false,
    };
    let export = serde_json::from_reader::<_, Object<Export>>(BufReader::new(stream));
    // Nobody reads the rest of a refused export. Its writer may ignore the
    // closed pipe, so do not wait for it to finish by itself.
    if export.as_ref().is_err_and(|e| !e.is_eof()) {
        child.kill()?;
    }
    let status = child.wait()?;
    let invalid = |_| io::Error::other("invalid session export");
    if !status.success() {
        return Err(match export {
            Err(e) if !e.is_eof() => invalid(e),
            _ => io::Error::other("session export failed"),
        });
    }
    let Object(export) = export.map_err(invalid)?;
    export.verify(id, expected)
}
