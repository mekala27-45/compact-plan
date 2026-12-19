//! Reproducible in-memory planning workload. Excludes parsing, cloning and serialization.
use compact_plan::{plan, Config, File, Partition};
use std::time::Instant;

fn main() {
    let files: Vec<_> = (0..50_000u64)
        .map(|i| File {
            path: format!("part-{i:05}.parquet"),
            size_bytes: (1 + (i * 37 % 61)) * 1024 * 1024,
            partition: Partition::from([("shard".into(), Some((i % 128).to_string()))]),
            has_deletion_vector: false,
        })
        .collect();
    let mut times = Vec::new();
    let mut count = None;
    for _ in 0..5 {
        let data = files.clone();
        let start = Instant::now();
        let result = plan(data, Config::default()).unwrap();
        times.push(start.elapsed());
        assert_eq!(result.summary.partitions, 128);
        let after = result.summary.files_after;
        assert_eq!(*count.get_or_insert(after), after);
    }
    times.sort_unstable();
    let seconds = times[2].as_secs_f64();
    println!(
        "BENCH files={} partitions=128 files_after={} median_ms={:.2} files_per_s={:.0}",
        files.len(),
        count.unwrap(),
        seconds * 1000.0,
        files.len() as f64 / seconds
    );
}
