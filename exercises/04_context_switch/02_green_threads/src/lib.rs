//! # Green Thread Scheduler (riscv64)
//!
//! In this exercise, you build a simple cooperative (green) thread scheduler on top of context switching.
//! This crate is **riscv64 only**; run with the repo's normal flow (`./check.sh` / `oscamp`) or natively on riscv64.
//!
//! ## Key Concepts
//! - Cooperative vs preemptive scheduling
//! - Thread state: `Ready`, `Running`, `Finished`
//! - `yield_now()`: current thread voluntarily gives up the CPU
//! - Scheduler loop: pick next ready thread and switch to it
//!
//! ## Design
//! Each green thread has its own stack and `TaskContext`. Threads call `yield_now()` to yield.
//! The scheduler round-robins among ready threads. User entry is wrapped by `thread_wrapper`, which
//! calls the entry then marks the thread `Finished` and switches back.

#![cfg(target_arch = "riscv64")]

use core::cell::Cell;
use core::ptr::null_mut;
use stack_coroutine::switch_context;

pub use stack_coroutine::TaskContext;

/// Per-thread stack size. Slightly larger to avoid overflow under QEMU / test harness.
const STACK_SIZE: usize = 1024 * 128;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ThreadState {
    Ready,
    Running,
    Finished,
}

struct GreenThread {
    ctx: TaskContext,
    state: ThreadState,
    _stack: Option<Vec<u8>>,
    /// User entry; taken once when the thread is first scheduled and passed to `thread_wrapper`.
    entry: Option<extern "C" fn()>,
}

// 首次 ret 到包装函数。包装函数负责在线程入口返回后转交 CPU，因为新栈没有调用者。
extern "C" fn thread_wrapper() {
    let scheduler = SCHEDULER.with(Cell::get);
    let entry = unsafe {
        let running = &mut *scheduler;
        running.threads[running.current]
            .entry
            .take()
            .expect("a new thread must have an entry")
    };
    // 拿到函数指针后就结束上面的借用。入口可以调用 yield_now 重新访问调度器。
    entry();
    unsafe {
        let running = &mut *scheduler;
        running.threads[running.current].state = ThreadState::Finished;
    }
    unsafe { Scheduler::schedule_next(scheduler) };
    unreachable!("a finished green thread must never be scheduled again");
}

pub struct Scheduler {
    threads: Vec<GreenThread>,
    current: usize,
}

impl Scheduler {
    pub fn new() -> Self {
        let main_thread = GreenThread {
            ctx: TaskContext::default(),
            state: ThreadState::Running,
            _stack: None,
            entry: None,
        };

        Self {
            threads: vec![main_thread],
            current: 0,
        }
    }

    /// Register a new green thread that will run `entry` when first scheduled.
    ///
    /// 1. Allocate a stack of `STACK_SIZE` bytes; compute `stack_top` (high address).
    /// 2. Set up the context: `ra = thread_wrapper` so the first switch jumps to the wrapper;
    ///    `sp` must be 16-byte aligned (e.g. `(stack_top - 16) & !15` to leave headroom).
    /// 3. Push a `GreenThread` with this context, state `Ready`, and `entry` stored for the wrapper to call.
    pub fn spawn(&mut self, entry: extern "C" fn()) {
        let stack = vec![0; STACK_SIZE];
        let top = stack.as_ptr() as usize + stack.len();
        // 复用栈式协程的 ABI 与切换指令，保存 Vec 以维持栈内存的生命周期。
        let mut ctx = TaskContext::empty();
        ctx.init(top, thread_wrapper as *const () as usize);
        self.threads.push(GreenThread {
            ctx,
            state: ThreadState::Ready,
            _stack: Some(stack),
            entry: Some(entry),
        });
    }

    /// Run the scheduler until all threads (except the main one) are `Finished`.
    pub fn run(&mut self) {
        let scheduler = self as *mut Self;
        // 一套调度器只在当前内核线程中运行，TLS 让不同内核线程的调度器互不干扰。
        let _active = ActiveScheduler(SCHEDULER.with(|slot| slot.replace(scheduler)));
        loop {
            let all_finished = unsafe {
                (&(*scheduler).threads)[1..]
                    .iter()
                    .all(|thread| thread.state == ThreadState::Finished)
            };
            if all_finished {
                return;
            }
            unsafe { Self::schedule_next(scheduler) };
        }
    }

    // scheduler 来自本内核线程仍在运行的 run 调用。
    unsafe fn schedule_next(scheduler: *mut Self) {
        let (old, next) = {
            let scheduler = unsafe { &mut *scheduler };
            let current = scheduler.current;
            let count = scheduler.threads.len();
            // 从下一槽开始环形扫描，跳过已结束的线程和当前线程。
            let Some(selected) = (1..count)
                .map(|step| (current + step) % count)
                .find(|&index| scheduler.threads[index].state == ThreadState::Ready)
            else {
                return;
            };
            if scheduler.threads[current].state == ThreadState::Running {
                scheduler.threads[current].state = ThreadState::Ready;
            }
            scheduler.threads[selected].state = ThreadState::Running;
            scheduler.current = selected;
            let threads = scheduler.threads.as_mut_ptr();
            unsafe {
                (
                    &raw mut (*threads.add(current)).ctx,
                    &raw const (*threads.add(selected)).ctx,
                )
            }
        };
        // 先释放对调度器的 Rust 借用，再切栈。新线程有权重新进入 schedule_next。
        unsafe { switch_context(old, next) };
    }
}

thread_local! {
    static SCHEDULER: Cell<*mut Scheduler> = const { Cell::new(null_mut()) };
}

struct ActiveScheduler(*mut Scheduler);

impl Drop for ActiveScheduler {
    fn drop(&mut self) {
        // run 结束后恢复进入前的 TLS 状态，也允许在一个绿色线程内运行独立调度器。
        SCHEDULER.with(|slot| slot.set(self.0));
    }
}

/// Current thread voluntarily yields; the scheduler will pick the next ready thread.
pub fn yield_now() {
    let scheduler = SCHEDULER.with(Cell::get);
    if !scheduler.is_null() {
        // 取到指针后即退出 TLS 闭包。本次调用将在调度器再次选中当前线程时返回。
        unsafe { Scheduler::schedule_next(scheduler) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;

    /// The tests use global counters for observations.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    static EXEC_ORDER: AtomicU32 = AtomicU32::new(0);

    extern "C" fn task_a() {
        EXEC_ORDER.fetch_add(1, Ordering::SeqCst);
        yield_now();
        EXEC_ORDER.fetch_add(10, Ordering::SeqCst);
        yield_now();
        EXEC_ORDER.fetch_add(100, Ordering::SeqCst);
    }

    extern "C" fn task_b() {
        EXEC_ORDER.fetch_add(1, Ordering::SeqCst);
        yield_now();
        EXEC_ORDER.fetch_add(10, Ordering::SeqCst);
    }

    #[test]
    fn test_scheduler_runs_all() {
        let _guard = TEST_LOCK.lock().unwrap();
        EXEC_ORDER.store(0, Ordering::SeqCst);

        let mut sched = Scheduler::new();
        sched.spawn(task_a);
        sched.spawn(task_b);
        sched.run();

        let got = EXEC_ORDER.load(Ordering::SeqCst);
        if got != 122 {
            panic!(
                "EXEC_ORDER: expected 122, got {} (run with --nocapture to see stderr)",
                got
            );
        }
    }

    static SIMPLE_FLAG: AtomicU32 = AtomicU32::new(0);

    extern "C" fn simple_task() {
        SIMPLE_FLAG.store(42, Ordering::SeqCst);
    }

    #[test]
    fn test_single_thread() {
        let _guard = TEST_LOCK.lock().unwrap();
        SIMPLE_FLAG.store(0, Ordering::SeqCst);

        let mut sched = Scheduler::new();
        sched.spawn(simple_task);
        sched.run();

        assert_eq!(SIMPLE_FLAG.load(Ordering::SeqCst), 42);
    }
}
