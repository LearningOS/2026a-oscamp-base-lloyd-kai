//! # Mutex Shared State
//!
//! In this exercise, you will use `Arc<Mutex<T>>` to safely share and modify data between multiple threads.
//!
//! ## Concepts
//! - `Mutex<T>` mutex protects shared data
//! - `Arc<T>` atomic reference counting enables cross-thread sharing
//! - `lock()` acquires the lock and accesses data

use std::sync::{Arc, Mutex};
use std::thread;

/// Increment a counter concurrently using `n_threads` threads.
/// Each thread increments the counter `count_per_thread` times.
/// Returns the final counter value.
///
/// Hint: Use `Arc<Mutex<usize>>` as the shared counter.
pub fn concurrent_counter(n_threads: usize, count_per_thread: usize) -> usize {
    // Arc 让所有线程持有同一个计数器，Mutex 让读、加一、写回形成一个临界区。
    let counter = Arc::new(Mutex::new(0));
    let mut workers = Vec::with_capacity(n_threads);
    for _ in 0..n_threads {
        let counter = Arc::clone(&counter);
        workers.push(thread::spawn(move || {
            for _ in 0..count_per_thread {
                *counter.lock().unwrap() += 1; // 临时守卫在这条语句结束时释放锁。
            }
        }));
    }
    for worker in workers {
        worker.join().unwrap(); // 确保取到的是所有增量都完成后的值。
    }
    let total = *counter.lock().unwrap();
    total
}

/// Add elements to a shared vector concurrently using multiple threads.
/// Each thread pushes its own id (0..n_threads) to the vector.
/// Returns the sorted vector.
///
/// Hint: Use `Arc<Mutex<Vec<usize>>>`.
pub fn concurrent_collect(n_threads: usize) -> Vec<usize> {
    let items = Arc::new(Mutex::new(Vec::with_capacity(n_threads)));
    let mut workers = Vec::with_capacity(n_threads);
    for id in 0..n_threads {
        let items = Arc::clone(&items);
        workers.push(thread::spawn(move || {
            items.lock().unwrap().push(id); // 锁也保护 Vec 的长度和底层存储。
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    // 工作线程的 Arc 都已释放。取回原向量，按 ID 排序以消除调度顺序的影响。
    let mut result = Arc::try_unwrap(items).unwrap().into_inner().unwrap();
    result.sort_unstable();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_counter_single_thread() {
        assert_eq!(concurrent_counter(1, 100), 100);
    }

    #[test]
    fn test_counter_multi_thread() {
        assert_eq!(concurrent_counter(10, 100), 1000);
    }

    #[test]
    fn test_counter_zero() {
        assert_eq!(concurrent_counter(5, 0), 0);
    }

    #[test]
    fn test_collect() {
        let result = concurrent_collect(5);
        assert_eq!(result, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn test_collect_single() {
        assert_eq!(concurrent_collect(1), vec![0]);
    }
}
