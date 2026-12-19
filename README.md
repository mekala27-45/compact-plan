# compact-plan

[![CI](https://github.com/mekala27-45/compact-plan/actions/workflows/ci.yml/badge.svg)](https://github.com/mekala27-45/compact-plan/actions/workflows/ci.yml)

Which small Parquet files would I compact if I could rewrite only 640 MiB tonight?

I built `compact-plan` to answer that question from a file inventory. The Rust CLI groups files by partition, packs them into candidate outputs and ranks the groups by how many files they eliminate per byte read. It writes a JSON plan or a self-contained HTML report. It never opens the listed data files or commits a table transaction.

![Example plan showing six selected groups, two deferred groups and four skipped files](docs/preview.png)

## Try it

Install Rust through rustup. The repository pins Rust 1.90.0 and includes `Cargo.lock`. Run these commands in PowerShell or a POSIX shell.

```sh
git clone https://github.com/mekala27-45/compact-plan.git
cd compact-plan
cargo test --locked --all-targets
cargo run --locked -- examples/events.jsonl --config examples/config.json --out plan.json
cargo run --locked -- examples/events.jsonl --config examples/config.json --html --out plan.html
```

Open `plan.html` locally. Select a group to inspect its inputs, expand a file name for the full path, or filter by path or partition. The report includes every path and partition value, so share it as carefully as the inventory.

For the included 40-file example I get six groups containing 31 inputs. The other nine files stay in place. The plan defers two groups containing five files and skips four individual files. That leaves **15 projected files**, a 62.5% reduction. Here is the `summary` object from the JSON output.

```json
{
  "files_before": 40,
  "files_after": 15,
  "partitions": 9,
  "total_bytes": 1166016512,
  "files_removed": 25,
  "read_bytes": 668991488,
  "estimated_write_bytes": 668991488,
  "estimated_io_bytes": 1337982976
}
```

The plan reads 638 MiB of a 640 MiB budget. I charge the budget once per input byte. With unchanged compression, the estimated write is another 638 MiB. The total I/O estimate excludes metadata, retries and storage request fees.

## Input contract

Use one UTF-8 JSON object per line from a single, consistent table snapshot. For an unpartitioned table, pass `{}` explicitly as the partition.

```json
{"path":"day=01/a.parquet","size_bytes":31457280,"partition":{"day":"01"}}
{"path":"day=01/b.parquet","size_bytes":20971520,"partition":{"day":"01"}}
```

Each path must be unique. Supply canonical paths and the same set of partition keys on every row. Values are strings or null. The planner compares them exactly, including leading zeros, and never infers partitions from path segments. Set `has_deletion_vector` to `true` to exclude a file that requires row-level deletion handling.

### Delta snapshots

Export **active add actions** from a snapshot resolved at one table version. Keep the outer `add` field. The adapter uses `path`, `size` and `partitionValues` and excludes entries with a non-null `deletionVector`.

```sh
cargo run --locked -- examples/active-adds.jsonl --delta
```

A raw transaction log can include stale adds. The adapter rejects other action types, but an add-only file cannot prove snapshot completeness. Resolve removes and checkpoints upstream, preserve the snapshot version alongside the plan and revalidate before scheduling work. The [Delta protocol](https://github.com/delta-io/delta/blob/master/PROTOCOL.md) defines the snapshot semantics.

Use `-` for stdin. Output defaults to stdout. `--out` creates a new file and refuses to overwrite existing files. A valid empty inventory produces an empty plan. Invalid input or an I/O failure exits with code 1 and a diagnostic on stderr. Blank lines are ignored. Each physical line is limited to 1 MiB including its terminator.

## Tuning

| JSON field | Default without a config | Meaning |
| --- | ---: | --- |
| `target_bytes` | 268435456 | Maximum sum of input bytes per output |
| `max_input_bytes` | 134217728 | Largest eligible individual input, inclusive |
| `max_rewrite_bytes` | null | Total bytes the run can read. Zero disables all rewrites. |

When using `--config`, supply the first two fields as positive integers with `max_input_bytes <= target_bytes`. The budget is optional. Unknown settings fail validation.

## How the planner works

1. [Input](src/input.rs) reads the manifest or active Delta actions. [Validation](src/lib.rs) checks file identities, partition keys and byte totals before selecting any work.
2. Within each partition, sort by descending file size and then ascending path. A `BTreeSet` indexed by remaining capacity and creation order finds the tightest bin that fits. The smaller of the target and the run budget caps each bin.
3. Exclude empty files, files at or above target, files over the input limit, files with deletion vectors, files too large to have a partner under budget and singleton bins. The JSON records a reason for each skipped file.
4. Sort candidate groups by `(input_count - 1) / bytes` using integer cross-products. Stable ties retain partition and bin order. If a group would exceed the remaining budget, defer it and keep looking for cheaper groups.

For fixed-width keys the planner takes O(n log n) time and O(n) memory. It holds the snapshot and plan in memory. The file count assumes one output per selected group. Writer settings, compression and row groups can change the actual output sizes.

**Where greedy packing loses.** With a target of 100 and sizes 45, 45, 30, 30, 25, 25, best fit pairs the two 45s and leaves a singleton. Two groups of 45 + 30 + 25 would fit. The [regression test](src/tests.rs) documents that limit. Budget ranking is also a heuristic.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo run --locked --release --example throughput
```

The benchmark reports the median of five in-memory planning runs over 50,000 synthetic files in 128 partitions. It excludes cloning, JSON parsing, serialization and storage I/O.

CI also runs three independent checks on Linux. Python and Chrome are only needed to reproduce these checks.

- [Reference planner](verification/oracle.py) scans every open bin and uses exact fractions. It checks 100 generated snapshots, then shuffles each input and compares the output bytes.
- [Parquet round trip](verification/parquet.py) creates 24 temporary Parquet files, executes the proposed groups in memory with PyArrow and compares all 2,400 event IDs by partition.
- [Report check](verification/report.py) compares embedded data with the JSON output and tests the controls at two viewport sizes in headless Chrome.

In [one CI run](https://github.com/mekala27-45/compact-plan/actions/runs/50507940426) the Parquet test wrote 14,194 bytes for 24,410 input bytes. The difference is why I keep the measured read size separate from the write estimate. The same runner planned 50,000 files down to 6,144 in a median 52.35 ms. Timing varies with the runner.

The Windows job runs the Rust tests and compares file input with both UTF-8 stream variants in Windows PowerShell. Download the `compact-example` artifact from a successful [CI run](https://github.com/mekala27-45/compact-plan/actions/workflows/ci.yml) for the example JSON, HTML and screenshot.
