use super::*;

fn config(target: u64, budget: Option<u64>) -> Config {
    Config {
        target_bytes: target,
        max_input_bytes: target,
        max_rewrite_bytes: budget,
    }
}

fn batch(key: &str, sizes: &[u64]) -> Vec<File> {
    sizes
        .iter()
        .enumerate()
        .map(|(i, &size_bytes)| File {
            path: format!("{key}/{i}.parquet"),
            partition: Partition::from([("key".into(), Some(key.into()))]),
            size_bytes,
            has_deletion_vector: false,
        })
        .collect()
}

fn run(sizes: &[u64]) -> Plan {
    plan(batch("a", sizes), config(100, None)).unwrap()
}

#[test]
fn exact_fit_and_io() {
    let p = run(&[10, 60, 30]);
    assert_eq!(p.selected[0].bytes, 100);
    assert_eq!(p.summary.files_after, 1);
    assert_eq!(p.summary.read_bytes, 100);
    assert_eq!(p.summary.estimated_io_bytes, 200);
}

#[test]
fn tightest_bin_wins_even_when_created_later() {
    let p = run(&[70, 60, 35, 5]);
    let full = p.selected.iter().find(|g| g.bytes == 100).unwrap();
    assert_eq!(full.files[0].size_bytes, 60);
    assert_eq!(p.skipped[0].file.size_bytes, 70);
}

#[test]
fn ties_use_path_and_creation_order() {
    let mut files = batch("a", &[60, 60, 40, 40]);
    let p = run(&[60, 60, 40, 40]);
    assert_eq!(p.selected[0].files[1].path, "a/2.parquet");
    files.reverse();
    assert_eq!(p, plan(files, config(100, None)).unwrap());
}

#[test]
fn greedy_packing_is_not_optimal() {
    // Two 45+30+25 groups are feasible. Best fit first pairs the two 45s.
    let p = run(&[45, 45, 30, 30, 25, 25]);
    assert_eq!(p.summary.files_after, 3);
    assert_eq!(p.skipped[0].file.size_bytes, 25);
}

#[test]
fn smaller_budget_caps_bins_before_packing() {
    let p = plan(batch("a", &[60, 35, 10, 10, 10]), config(128, Some(100))).unwrap();
    assert_eq!(p.summary.read_bytes, 30);
    assert_eq!(p.summary.files_removed, 2);
    assert_eq!(p.deferred[0].bytes, 95);
}

#[test]
fn keep_looking_after_an_expensive_group() {
    let mut files = batch("a", &[10, 10, 10]);
    files.extend(batch("b", &[25, 25, 25]));
    files.extend(batch("c", &[30, 30]));
    let p = plan(files, config(100, Some(90))).unwrap();
    assert_eq!(p.summary.read_bytes, 90);
    assert_eq!(p.deferred[0].bytes, 75);
    assert_eq!(p.summary.files_after, 5);
}

#[test]
fn zero_budget_means_no_rewrites() {
    let p = plan(batch("a", &[1, 1]), config(10, Some(0))).unwrap();
    assert_eq!(p.summary.files_removed, 0);
    assert_eq!(p.skipped[0].reason, Reason::BudgetTooSmall);
}

#[test]
fn all_exclusions_preserve_the_snapshot() {
    let mut files = batch("a", &[0, 70, 100, 101, 50, 1]);
    files[5].has_deletion_vector = true;
    let mut cfg = config(100, None);
    cfg.max_input_bytes = 50;
    let p = plan(files, cfg).unwrap();
    assert_eq!(p.summary.files_after, 6);
    assert_eq!(p.summary.estimated_io_bytes, 0);
    assert_eq!(p.skipped[0].reason, Reason::Empty);
    assert_eq!(p.skipped[1].reason, Reason::AboveInputLimit);
    assert_eq!(p.skipped[2].reason, Reason::AtOrAboveTarget);
    assert_eq!(p.skipped[3].reason, Reason::AtOrAboveTarget);
    assert_eq!(p.skipped[4].reason, Reason::Singleton);
    assert_eq!(p.skipped[5].reason, Reason::DeletionVector);
}

#[test]
fn empty_and_null_partition_values_never_mix() {
    let mut files = batch("", &[1, 1]);
    files[1].partition.insert("key".into(), None);
    let p = plan(files, Config::default()).unwrap();
    assert_eq!(p.summary.partitions, 2);
    assert!(p.selected.is_empty());
}

#[test]
fn reject_bad_identities_even_for_skipped_files() {
    let mut files = batch("a", &[0, 0]);
    files[1].path = files[0].path.clone();
    assert!(plan(files.clone(), Config::default()).is_err());
    files[1].path = "  ".into();
    assert!(plan(files.clone(), Config::default()).is_err());
    files[1].path = "x".into();
    files[1].partition.clear();
    assert!(plan(files, Config::default()).is_err());
}

#[test]
fn empty_snapshot_and_bad_limits() {
    assert_eq!(run(&[]).summary.files_after, 0);
    assert!(plan(vec![], config(0, None)).is_err());
    let mut cfg = config(10, None);
    cfg.max_input_bytes = 11;
    assert!(plan(vec![], cfg).is_err());
}

#[test]
fn full_width_byte_totals() {
    let cfg = config(u64::MAX, None);
    let p = plan(batch("a", &[u64::MAX - 1, 1]), cfg).unwrap();
    assert_eq!(p.summary.estimated_io_bytes, u128::from(u64::MAX) * 2);
    assert!(serde_json::to_string(&p)
        .unwrap()
        .contains("36893488147419103230"));
    assert!(plan(batch("a", &[u64::MAX, 1]), cfg).is_err());
}

#[test]
fn delta_ignores_stats_but_excludes_deletion_vectors() {
    let data =
        br#"{"add":{"path":"a","size":12,"partitionValues":{},"stats":"{}","deletionVector":{}}}
{"add":{"path":"b","size":13,"partitionValues":{},"deletionVector":null}}"#;
    let files = read_manifest(&data[..], Format::DeltaAdds).unwrap();
    assert!(files[0].has_deletion_vector);
    assert!(!files[1].has_deletion_vector);
}

#[test]
fn reject_log_actions_and_ambiguous_partitions() {
    for row in [
        r#"{"remove":{"path":"a"}}"#,
        r#"{"add":{"path":"a","size":1,"partitionValues":{}},"txn":{}}"#,
        r#"{"add":{"path":"a","size":1,"partitionValues":{"p":null,"p":"x"}}}"#,
        r#"{"add":{"path":"a","size":-1,"partitionValues":{}}}"#,
    ] {
        assert!(read_manifest(row.as_bytes(), Format::DeltaAdds).is_err());
    }
}

#[test]
fn physical_line_numbers_and_bounded_rows() {
    let err = read_manifest(b"\r\n  \n{}" as &[u8], Format::Manifest).unwrap_err();
    assert!(err.starts_with("line 3:"));
    let big = vec![b' '; (1 << 20) + 1];
    assert!(read_manifest(&big[..], Format::Manifest)
        .unwrap_err()
        .contains("1 MiB"));
}
