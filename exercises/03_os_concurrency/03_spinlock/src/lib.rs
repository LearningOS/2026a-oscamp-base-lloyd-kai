//! # Spin Lock
//!
//! In this exercise, you will implement a basic spin lock.
//! Spin locks are one of the most fundamental synchronization primitives in OS kernels.
//!
//! ## Key Concepts
//! - Spin locks use busy-waiting to acquire the lock
//! - `AtomicBool`'s `compare_exchange` to implement lock acquisition
//! - `core::hint::spin_loop` to reduce CPU power consumption
//! - `UnsafeCell` provides interior mutability

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// Basic spin lock
pub struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// T 的独占访问权会在各线程间移交，所以 T 必须实现 Send。
unsafe impl<T: Send> Sync for SpinLock<T> {}
unsafe impl<T: Send> Send for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }

    /// Acquire lock, returning a mutable reference to inner data.
    ///
    /// The caller releases the lock manually using `unlock` after using the reference.
    pub fn lock(&self) -> &mut T {
        loop {
            if let Some(data) = self.try_lock() {
                return data;
            }
            // 临界区短时可以自旋等待，给 CPU 发出忙等提示。
            std::hint::spin_loop();
        }
    }

    /// Release lock.
    ///
    /// # Safety
    /// The caller must hold this lock and must have finished using the
    /// mutable reference returned by `lock` or `try_lock`.
    pub unsafe fn unlock(&self) {
        // 提前解锁会让下一位持有者和旧引用同时访问数据，所以此入口需要 unsafe。
        self.locked.store(false, Ordering::Release);
    }

    /// Try to acquire lock without spinning.
    /// Returns Some(&mut T) on success, None if lock is busy.
    pub fn try_lock(&self) -> Option<&mut T> {
        // 检查空闲与占用合为一次 CAS。Acquire 接上前一位持有者的 Release。
        self.locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        // 获取成功后只有持锁者能取到可变引用，unlock 的契约保证其独占性。
        Some(unsafe { &mut *self.data.get() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn test_basic_lock_unlock() {
        let lock = SpinLock::new(0u32);
        {
            let data = lock.lock();
            *data = 42;
            unsafe { lock.unlock() }; // 当前线程持锁，且已结束使用 data。
        }
        let data = lock.lock();
        assert_eq!(*data, 42);
        unsafe { lock.unlock() };
    }

    #[test]
    fn test_try_lock() {
        let lock = SpinLock::new(0u32);
        assert!(lock.try_lock().is_some());
        unsafe { lock.unlock() };
    }

    #[test]
    fn test_concurrent_counter() {
        let lock = Arc::new(SpinLock::new(0u64));
        let mut handles = vec![];

        for _ in 0..10 {
            let l = Arc::clone(&lock);
            handles.push(thread::spawn(move || {
                for _ in 0..1000 {
                    let data = l.lock();
                    *data += 1;
                    unsafe { l.unlock() };
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        let data = lock.lock();
        assert_eq!(*data, 10000);
        unsafe { lock.unlock() };
    }

    #[test]
    fn test_lock_protects_data() {
        let lock = Arc::new(SpinLock::new(Vec::new()));
        let mut handles = vec![];

        for i in 0..5 {
            let l = Arc::clone(&lock);
            handles.push(thread::spawn(move || {
                let data = l.lock();
                data.push(i);
                unsafe { l.unlock() };
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        let data = lock.lock();
        let mut sorted = data.clone();
        sorted.sort();
        assert_eq!(sorted, vec![0, 1, 2, 3, 4]);
        unsafe { lock.unlock() };
    }
}
