//! Shared by the integration tests: the `HISTORIAN_IT` switch and the Ignition cases.

#![allow(dead_code, unused_macros)]

pub mod ignition;
pub mod real;

pub fn enabled() -> bool {
    std::env::var("HISTORIAN_IT").is_ok_and(|v| v == "1")
}

macro_rules! require_db {
    () => {
        if !crate::common::enabled() {
            eprintln!("skipped: set HISTORIAN_IT=1 and start tests/historian/docker-compose.yml");
            return;
        }
    };
}

/// The Ignition cases as tests, for a backend: `ignition_cases!(connect, "PostgreSQL 16")`, where
/// `connect` is a [`ignition::Connect`] and the string starts the server's version.
macro_rules! ignition_cases {
    ($connect:expr, $server:expr) => {
        #[tokio::test]
        async fn info_finds_the_schema() {
            require_db!();
            crate::common::ignition::info_finds_the_schema($connect, $server).await;
        }

        #[tokio::test]
        async fn search_and_browse() {
            require_db!();
            crate::common::ignition::search_and_browse($connect).await;
        }

        #[tokio::test]
        async fn raw_read_with_gap_quality_and_seed() {
            require_db!();
            crate::common::ignition::raw_read_with_gap_quality_and_seed($connect).await;
        }

        #[tokio::test]
        async fn raw_read_across_partitions_ids_and_chunks() {
            require_db!();
            crate::common::ignition::raw_read_across_partitions_ids_and_chunks($connect).await;
        }

        #[tokio::test]
        async fn row_cap_and_stopping_truncate() {
            require_db!();
            crate::common::ignition::row_cap_and_stopping_truncate($connect).await;
        }

        #[tokio::test]
        async fn bucket_read_matches_the_raw_rows() {
            require_db!();
            crate::common::ignition::bucket_read_matches_the_raw_rows($connect).await;
        }

        #[tokio::test]
        async fn latest_values() {
            require_db!();
            crate::common::ignition::latest_values($connect).await;
        }
    };
}
