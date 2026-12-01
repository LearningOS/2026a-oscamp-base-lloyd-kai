//! # Free-List Allocator
//!
//! Building on the bump allocator, implement a Free-List Allocator that supports memory reclamation.
//!
//! ## How It Works
//!
//! A Free-List Allocator uses a linked list to track all freed memory blocks.
//! On allocation, it first searches the list for a suitable block (first-fit strategy);
//! if none is found, it falls back to allocating from the unused region.
//! On deallocation, the block is inserted at the head of the list.
//!
//! ```text
//! free_list -> [block A: 64B] -> [block B: 128B] -> [block C: 32B] -> null
//! ```
//!
//! Each free block stores a `FreeBlock` struct at its head (containing block size and next pointer).
//!
//! ## Task
//!
//! Implement `FreeListAllocator`'s `alloc` and `dealloc` methods:
//!
//! ### alloc
//! 1. Traverse the free_list, find the first block with `size >= layout.size()` and proper alignment (first-fit)
//! 2. If found, remove it from the list and return it
//! 3. If not found, allocate from the `bump` region (same as bump allocator)
//!
//! ### dealloc
//! 1. Write `FreeBlock` header info at the freed block
//! 2. Insert it at the head of free_list
//!
//! ## Key Concepts
//!
//! - Intrusive linked list
//! - `*mut T` read/write: `ptr.write(val)` / `ptr.read()`
//! - Memory alignment checks

#![cfg_attr(not(test), no_std)]

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::mem::{align_of, size_of};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Free block header, stored at the beginning of each free memory block
struct FreeBlock {
    size: usize,
    next: *mut FreeBlock,
}

pub struct FreeListAllocator {
    heap_end: usize,
    /// Bump pointer: unallocated region starts here
    bump_next: AtomicUsize,
    free_list: UnsafeCell<*mut FreeBlock>,
    free_list_locked: AtomicBool,
}

// 安全性：allocator 独占堆区，链表只在持锁时访问，游标使用原子操作。
unsafe impl Send for FreeListAllocator {}
unsafe impl Sync for FreeListAllocator {}

impl FreeListAllocator {
    /// # Safety
    /// `heap_start..heap_end` must remain valid and exclusively owned by this
    /// allocator for its entire lifetime.
    pub unsafe fn new(heap_start: usize, heap_end: usize) -> Self {
        Self {
            heap_end,
            bump_next: AtomicUsize::new(heap_start),
            free_list: UnsafeCell::new(null_mut()),
            free_list_locked: AtomicBool::new(false),
        }
    }

    fn with_free_list<R>(&self, update: impl FnOnce(&mut *mut FreeBlock) -> R) -> R {
        // 扫描和摘链必须共用一把锁。否则两个线程可能取走同一个空闲块。
        while self
            .free_list_locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
        }
        // 持有自旋锁期间独占链表。两个内部操作只处理节点和地址，无需再分配内存。
        let result = update(unsafe { &mut *self.free_list.get() });
        self.free_list_locked.store(false, Ordering::Release);
        result
    }

    fn block_size(layout: Layout) -> usize {
        // 每块释放后都要能容纳链表节点。舍入大小使分割后的尾块也对齐。
        layout.size().max(size_of::<FreeBlock>()).next_multiple_of(align_of::<FreeBlock>())
    }
}

unsafe impl GlobalAlloc for FreeListAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = Self::block_size(layout);
        let mask = layout.align().max(align_of::<FreeBlock>()) - 1;
        let reused = self.with_free_list(|head| unsafe {
            // link 指向存放当前节点地址的槽位，写它即可摘除表头或中间节点。
            let mut link: *mut *mut FreeBlock = head;
            while !(*link).is_null() {
                let node = *link;
                if node.addr() & mask == 0 && (*node).size >= size {
                    let remainder = (*node).size - size;
                    *link = (*node).next;
                    if remainder >= size_of::<FreeBlock>() {
                        // 保留能独立存放头部的尾块，后续小分配仍能使用这段内存。
                        let tail = node.cast::<u8>().add(size).cast::<FreeBlock>();
                        tail.write(FreeBlock { size: remainder, next: *link });
                        *link = tail;
                    }
                    return node.cast::<u8>();
                }
                link = core::ptr::addr_of_mut!((*node).next);
            }
            null_mut()
        });
        if !reused.is_null() {
            return reused;
        }

        // 空闲链表没有匹配的块，再从从未分配过的区域用 CAS 预留新空间。
        let mut current = self.bump_next.load(Ordering::Relaxed);
        loop {
            let Some(aligned) = current.checked_add(mask).map(|addr| addr & !mask) else {
                return null_mut();
            };
            let Some(end) = aligned.checked_add(size) else {
                return null_mut();
            };
            if end > self.heap_end {
                return null_mut();
            }
            match self.bump_next.compare_exchange_weak(current, end, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return aligned as *mut u8,
                Err(observed) => current = observed,
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let size = Self::block_size(layout);
        self.with_free_list(|head| unsafe {
            // 调用者已经交回此块。把元数据写进原空间，无需为释放再请求内存。
            let node = ptr.cast::<FreeBlock>();
            node.write(FreeBlock { size, next: *head });
            *head = node;
        });
    }
}

// ============================================================
// Tests
// ============================================================
#[cfg(test)]
mod tests {
    use super::*;

    const HEAP_SIZE: usize = 4096;

    fn make_allocator() -> (FreeListAllocator, Vec<u8>) {
        let mut heap = vec![0u8; HEAP_SIZE];
        let start = heap.as_mut_ptr() as usize;
        let alloc = unsafe { FreeListAllocator::new(start, start + HEAP_SIZE) };
        (alloc, heap)
    }

    #[test]
    fn test_alloc_basic() {
        let (alloc, _heap) = make_allocator();
        let layout = Layout::from_size_align(32, 8).unwrap();
        let ptr = unsafe { alloc.alloc(layout) };
        assert!(!ptr.is_null());
    }

    #[test]
    fn test_alloc_alignment() {
        let (alloc, _heap) = make_allocator();
        for align in [1, 2, 4, 8, 16] {
            let layout = Layout::from_size_align(8, align).unwrap();
            let ptr = unsafe { alloc.alloc(layout) };
            assert!(!ptr.is_null());
            assert_eq!(ptr as usize % align, 0, "align={align}");
        }
    }

    #[test]
    fn test_dealloc_and_reuse() {
        let (alloc, _heap) = make_allocator();
        let layout = Layout::from_size_align(64, 8).unwrap();

        let p1 = unsafe { alloc.alloc(layout) };
        assert!(!p1.is_null());

        // After freeing, the next allocation should reuse the same block
        unsafe { alloc.dealloc(p1, layout) };
        let p2 = unsafe { alloc.alloc(layout) };
        assert!(!p2.is_null());
        assert_eq!(p1, p2, "should reuse the freed block");
    }

    #[test]
    fn test_multiple_alloc_dealloc() {
        let (alloc, _heap) = make_allocator();
        let layout = Layout::from_size_align(128, 8).unwrap();

        let p1 = unsafe { alloc.alloc(layout) };
        let p2 = unsafe { alloc.alloc(layout) };
        let p3 = unsafe { alloc.alloc(layout) };
        assert!(!p1.is_null() && !p2.is_null() && !p3.is_null());

        unsafe { alloc.dealloc(p2, layout) };
        unsafe { alloc.dealloc(p1, layout) };

        let q1 = unsafe { alloc.alloc(layout) };
        let q2 = unsafe { alloc.alloc(layout) };
        assert!(!q1.is_null() && !q2.is_null());
    }

    #[test]
    fn test_oom() {
        let (alloc, _heap) = make_allocator();
        let layout = Layout::from_size_align(HEAP_SIZE + 1, 1).unwrap();
        let ptr = unsafe { alloc.alloc(layout) };
        assert!(ptr.is_null(), "should return null when exceeding heap");
    }
}
