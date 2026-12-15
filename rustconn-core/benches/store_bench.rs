//! Benchmarks for the connection store: batch import, updates on a large
//! store, and configuration load and save.
//!
//! Run with: `cargo bench -p rustconn-core --bench store_bench`
//!
//! These exist to measure before optimising: a change to import, update or
//! persistence needs a number from here, not a guess.

#![allow(clippy::unwrap_used, reason = "benchmarks use unwrap for brevity")]
#![allow(
    clippy::semicolon_if_nothing_returned,
    reason = "module-wide override for legacy code; refactored case by case"
)]

use std::hint::black_box;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use rustconn_core::config::ConfigManager;
use rustconn_core::connection::ConnectionManager;
use rustconn_core::import::{BatchImporter, ImportResult};
use rustconn_core::models::{Connection, ProtocolConfig, SshConfig};

fn make_connections(count: usize) -> Vec<Connection> {
    (0..count)
        .map(|i| {
            Connection::new(
                format!("server-{i:05}"),
                format!("host-{i}.example.com"),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
        })
        .collect()
}

fn import_batch(c: &mut Criterion) {
    let mut group = c.benchmark_group("import_batch");
    for count in [100_usize, 1000, 5000] {
        let connections = make_connections(count);
        group.bench_with_input(
            BenchmarkId::from_parameter(count),
            &connections,
            |b, connections| {
                let importer = BatchImporter::with_default_batch_size();
                b.iter_batched(
                    || {
                        let mut result = ImportResult::new();
                        result.connections = connections.clone();
                        result
                    },
                    |result| black_box(importer.process_import_result(result, None)),
                    BatchSize::LargeInput,
                )
            },
        );
    }
    group.finish();
}

fn config_load_save(c: &mut Criterion) {
    let mut group = c.benchmark_group("config_load_save");
    for count in [1000_usize, 5000] {
        let connections = make_connections(count);
        let dir = tempfile::tempdir().unwrap();
        let manager = ConfigManager::with_config_dir(dir.path().to_path_buf());
        manager.save_connections(&connections).unwrap();
        group.bench_with_input(BenchmarkId::new("save", count), &connections, |b, list| {
            b.iter(|| manager.save_connections(black_box(list)).unwrap())
        });
        group.bench_function(BenchmarkId::new("load", count), |b| {
            b.iter(|| black_box(manager.load_connections().unwrap()))
        });
    }
    group.finish();
}

fn manager_update(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();

    let mut group = c.benchmark_group("manager_update");
    group.sample_size(10);
    let dir = tempfile::tempdir().unwrap();
    let config = ConfigManager::with_config_dir(dir.path().to_path_buf());
    let connections = make_connections(5000);
    config.save_connections(&connections).unwrap();
    let mut manager = ConnectionManager::new(config).unwrap();
    let ids: Vec<_> = connections.iter().take(1000).map(|c| c.id).collect();

    group.bench_function("1000_updates_on_5000", |b| {
        b.iter(|| {
            for id in &ids {
                let mut edited = manager.get_connection(*id).unwrap().clone();
                edited.description = Some("touched".to_string());
                manager.update_connection(*id, edited).unwrap();
            }
        })
    });
    group.finish();
}

criterion_group!(benches, import_batch, config_load_save, manager_update);
criterion_main!(benches);
