//! Campaign script execution must also fit unoptimized development worker stacks.
pub(crate) fn initialize() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use bevy::{
            app::TaskPoolOptions,
            tasks::{ComputeTaskPool, TaskPoolBuilder},
        };
        let options = TaskPoolOptions::default();
        let total = bevy::tasks::available_parallelism()
            .clamp(options.min_total_threads, options.max_total_threads);
        let (_, _, count) = pool_counts(&options, total);
        ComputeTaskPool::get_or_init(|| {
            TaskPoolBuilder::default()
                .num_threads(count)
                // Local memory policy, not an authored game value; reservation is committed on demand.
                .stack_size(32 << 20)
                .thread_name("Compute Task Pool".into())
                .build()
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn assigned(
    policy: &bevy::app::TaskPoolThreadAssignmentPolicy,
    remaining: usize,
    total: usize,
) -> usize {
    ((total as f32 * policy.percent).round() as usize)
        .min(remaining)
        .clamp(policy.min_threads, policy.max_threads)
}

/// `(io, async_compute, compute)` pool thread counts.
///
/// Bevy's pool sizing, in Bevy's order: each pool claims its share of the
/// total (clamped to its min/max), later pools sizing from what remains.
/// Minima may sum past `total` on tiny machines; that is Bevy's documented
/// behaviour, preserved here rather than corrected.
#[cfg(not(target_arch = "wasm32"))]
fn pool_counts(options: &bevy::app::TaskPoolOptions, total: usize) -> (usize, usize, usize) {
    let io = assigned(&options.io, total, total);
    let remaining = total.saturating_sub(io);
    let async_compute = assigned(&options.async_compute, remaining, total);
    let remaining = remaining.saturating_sub(async_compute);
    (
        io,
        async_compute,
        assigned(&options.compute, remaining, total),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    #[test]
    fn worker_counts_keep_bevys_policy_including_small_machine_minima() {
        let policy = bevy::app::TaskPoolThreadAssignmentPolicy {
            min_threads: 2,
            max_threads: 6,
            percent: 0.3,
            on_thread_spawn: None,
            on_thread_destroy: None,
        };
        assert_eq!(assigned(&policy, 8, 20), 6);
        assert_eq!(assigned(&policy, 1, 20), 2);
        assert_eq!(assigned(&policy, 8, 11), 3);
    }

    #[test]
    fn default_pool_counts_match_bevy_for_tiny_and_large_machines() {
        let options = bevy::app::TaskPoolOptions::default();
        // (total, io, async_compute, compute): defaults are io 25% in 1..=4,
        // async 25% in 1..=4, compute takes the remainder, at least 1.
        // Minima sum past the total below 3 cores; documented Bevy behaviour.
        for (total, io, async_compute, compute) in [
            (1, 1, 1, 1),
            (2, 1, 1, 1),
            (3, 1, 1, 1),
            (4, 1, 1, 2),
            (8, 2, 2, 4),
            (16, 4, 4, 8),
            (32, 4, 4, 24),
            (64, 4, 4, 56),
        ] {
            assert_eq!(
                pool_counts(&options, total),
                (io, async_compute, compute),
                "total {total}"
            );
        }
        // Affinity-pinned runs size from available_parallelism, not the
        // host CPU count: a requested budget of 2 stays inside it, compute
        // included, apart from the documented minima above.
        assert_eq!(pool_counts(&options, 2).2, 1);
    }
}
