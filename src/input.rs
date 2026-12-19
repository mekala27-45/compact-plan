use crate::{File, Partition};
use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;
use std::io::{BufRead, Read};

#[derive(Clone, Copy, Debug)]
pub enum Format {
    Manifest,
    DeltaAdds,
}

pub(crate) fn partition<'de, D: Deserializer<'de>>(d: D) -> Result<Partition, D::Error> {
    struct UniqueKeys;
    impl<'de> Visitor<'de> for UniqueKeys {
        type Value = Partition;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a map of unique partition keys to strings or null")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Partition, A::Error> {
            let mut keys = Partition::new();
            while let Some((key, value)) = map.next_entry()? {
                if keys.insert(key, value).is_some() {
                    return Err(A::Error::custom("duplicate partition key"));
                }
            }
            Ok(keys)
        }
    }
    d.deserialize_map(UniqueKeys)
}

// Only accept exported active add actions. A transaction log needs replay.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    add: Add,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Add {
    path: String,
    size: u64,
    #[serde(deserialize_with = "partition")]
    partition_values: Partition,
    deletion_vector: Option<serde::de::IgnoredAny>,
}

fn parse(bytes: &[u8], format: Format) -> serde_json::Result<File> {
    match format {
        Format::Manifest => serde_json::from_slice(bytes),
        Format::DeltaAdds => {
            let Action { add } = serde_json::from_slice(bytes)?;
            Ok(File {
                path: add.path,
                size_bytes: add.size,
                partition: add.partition_values,
                has_deletion_vector: add.deletion_vector.is_some(),
            })
        }
    }
}

/// Parse UTF-8 JSON Lines. Each line including the terminator is capped at 1 MiB.
pub fn read_manifest(mut source: impl BufRead, format: Format) -> Result<Vec<File>, String> {
    const LIMIT: usize = 1 << 20;
    let mut rows = Vec::new();
    let mut bytes = Vec::new();
    for line in 1usize.. {
        bytes.clear();
        let n = source
            .by_ref()
            .take((LIMIT + 1) as u64)
            .read_until(b'\n', &mut bytes)
            .map_err(|error| format!("line {line}: {error}"))?;
        if n == 0 {
            break;
        }
        if n > LIMIT {
            return Err(format!("line {line} exceeds 1 MiB"));
        }
        let mut row = bytes.as_slice();
        if line == 1 {
            while let Some(rest) = row.strip_prefix(b"\xef\xbb\xbf") {
                row = rest;
            }
        }
        if !row.iter().all(u8::is_ascii_whitespace) {
            rows.push(parse(row, format).map_err(|error| format!("line {line}: {error}"))?);
        }
    }
    Ok(rows)
}
