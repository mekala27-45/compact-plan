//! Build a dry-run compaction plan from the active file set of one table.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod input;
pub use input::{read_manifest, Format};

/// Keys and values are compared exactly. Null and the empty string stay distinct.
pub type Partition = BTreeMap<String, Option<String>>;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    pub size_bytes: u64,
    #[serde(deserialize_with = "input::partition")]
    pub partition: Partition,
    #[serde(default)]
    pub has_deletion_vector: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub target_bytes: u64,
    pub max_input_bytes: u64,
    pub max_rewrite_bytes: Option<u64>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            target_bytes: 256 * 1024 * 1024,
            max_input_bytes: 128 * 1024 * 1024,
            max_rewrite_bytes: None,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Input {
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Group {
    pub partition: Partition,
    pub files: Vec<Input>,
    pub bytes: u64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    DeletionVector,
    Empty,
    AtOrAboveTarget,
    AboveInputLimit,
    BudgetTooSmall,
    Singleton,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Skipped {
    pub file: File,
    pub reason: Reason,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Summary {
    pub files_before: usize,
    pub files_after: usize,
    pub partitions: usize,
    pub total_bytes: u64,
    pub files_removed: usize,
    pub read_bytes: u64,
    pub estimated_write_bytes: u64,
    pub estimated_io_bytes: u128,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Plan {
    pub config: Config,
    pub summary: Summary,
    pub selected: Vec<Group>,
    pub deferred: Vec<Group>,
    pub skipped: Vec<Skipped>,
}

fn exclusion(file: &File, config: Config, capacity: u64) -> Option<Reason> {
    if file.has_deletion_vector {
        Some(Reason::DeletionVector)
    } else if file.size_bytes == 0 {
        Some(Reason::Empty)
    } else if file.size_bytes >= config.target_bytes {
        Some(Reason::AtOrAboveTarget)
    } else if file.size_bytes > config.max_input_bytes {
        Some(Reason::AboveInputLimit)
    } else if file.size_bytes >= capacity {
        // At least one other positive-size file is needed for a rewrite.
        Some(Reason::BudgetTooSmall)
    } else {
        None
    }
}

fn pack(key: Partition, mut inputs: Vec<Input>, capacity: u64) -> Vec<Group> {
    inputs.sort_unstable_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut groups: Vec<Group> = Vec::new();
    // Remaining capacity selects the tightest fit. Creation order breaks ties.
    let mut open = BTreeSet::<(u64, usize)>::new();
    for input in inputs {
        let best = open.range((input.size_bytes, 0)..).next().copied();
        let id = match best {
            Some(entry) => {
                open.remove(&entry);
                entry.1
            }
            None => {
                groups.push(Group {
                    partition: key.clone(),
                    files: Vec::new(),
                    bytes: 0,
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[id];
        group.bytes += input.size_bytes;
        group.files.push(input);
        if group.bytes < capacity {
            open.insert((capacity - group.bytes, id));
        }
    }
    groups
}

/// Pack a complete snapshot. No file paths are opened or rewritten.
///
/// Fails on ambiguous identities, inconsistent partition keys, invalid limits
/// or a snapshot whose total size cannot be represented as a u64.
pub fn plan(files: Vec<File>, config: Config) -> Result<Plan, String> {
    if config.max_input_bytes == 0 || config.max_input_bytes > config.target_bytes {
        return Err("require 0 < max_input_bytes <= target_bytes".into());
    }
    let files_before = files.len();
    let mut total_bytes = 0u64;
    let mut paths = BTreeSet::new();
    for file in &files {
        if file.path.trim().is_empty() || file.path.contains('\0') {
            return Err("empty path or embedded NUL".into());
        }
        if !paths.insert(&file.path) {
            return Err(format!("duplicate path: {:?}", file.path));
        }
        if file.partition.keys().any(|k| k.trim().is_empty())
            || file.partition.keys().ne(files[0].partition.keys())
        {
            return Err(format!(
                "invalid or inconsistent partition keys at {:?}",
                file.path
            ));
        }
        total_bytes = total_bytes
            .checked_add(file.size_bytes)
            .ok_or("snapshot byte total exceeds u64")?;
    }
    drop(paths);
    let budget = config.max_rewrite_bytes.unwrap_or(u64::MAX);
    let capacity = config.target_bytes.min(budget);
    let mut by_key = BTreeMap::<Partition, Vec<Input>>::new();
    let mut skipped = Vec::new();
    for file in files {
        let bucket = by_key.entry(file.partition.clone()).or_default();
        if let Some(reason) = exclusion(&file, config, capacity) {
            skipped.push(Skipped { file, reason });
        } else {
            bucket.push(Input {
                path: file.path,
                size_bytes: file.size_bytes,
            });
        }
    }
    let partitions = by_key.len();
    let mut candidates = Vec::new();
    for (key, files) in by_key {
        for mut group in pack(key, files, capacity) {
            if group.files.len() == 1 {
                let input = group.files.pop().expect("one file");
                skipped.push(Skipped {
                    file: File {
                        path: input.path,
                        size_bytes: input.size_bytes,
                        partition: group.partition,
                        has_deletion_vector: false,
                    },
                    reason: Reason::Singleton,
                });
            } else {
                candidates.push(group);
            }
        }
    }

    // Compare eliminated files per byte without floating-point rounding.
    // Stable ties retain canonical partition and bin creation order.
    candidates.sort_by(|a, b| {
        let left = (a.files.len() - 1) as u128 * u128::from(b.bytes);
        let right = (b.files.len() - 1) as u128 * u128::from(a.bytes);
        right.cmp(&left)
    });
    let mut read_bytes = 0;
    let mut files_removed = 0;
    let mut selected = Vec::new();
    let mut deferred = Vec::new();
    for group in candidates {
        if group.bytes <= budget - read_bytes {
            read_bytes += group.bytes;
            files_removed += group.files.len() - 1;
            selected.push(group);
        } else {
            deferred.push(group);
        }
    }
    skipped.sort_unstable_by(|a, b| a.file.path.cmp(&b.file.path));
    Ok(Plan {
        config,
        summary: Summary {
            files_before,
            files_after: files_before - files_removed,
            partitions,
            total_bytes,
            files_removed,
            read_bytes,
            estimated_write_bytes: read_bytes,
            estimated_io_bytes: 2 * u128::from(read_bytes),
        },
        selected,
        deferred,
        skipped,
    })
}

#[cfg(test)]
mod tests;
