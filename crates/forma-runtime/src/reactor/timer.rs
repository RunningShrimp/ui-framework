//! 代际最小堆定时器(`TimerHeap`):O(1) 懒惰取消、暂停/恢复与零漂移周期触发。

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// 代际定时器句柄(`Copy` + 零 ABA 复用缺陷)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TimerId {
    /// 槽位索引。
    pub index: u32,
    /// 代际号(从 1 开始,取消/完成后递增)。
    pub generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimerState {
    Free,
    Active,
    Paused { remaining_ns: u64 },
}

#[derive(Clone, Copy, Debug)]
struct TimerSlot {
    generation: u32,
    state: TimerState,
    deadline_ns: u64,
    interval_ns: Option<u64>,
    tag: u64,
    seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeapEntry {
    deadline_ns: u64,
    seq: u64,
    id: TimerId,
}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.deadline_ns, self.seq).cmp(&(other.deadline_ns, other.seq))
    }
}

impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// 基于二叉最小堆的单线程定时器调度器。
///
/// 维护堆顶恒为有效活跃条目的不变式,使 [`Self::next_deadline_ns`] 为严格 O(1)。
#[derive(Debug, Default)]
pub struct TimerHeap {
    slots: Vec<TimerSlot>,
    free_list: Vec<u32>,
    heap: BinaryHeap<Reverse<HeapEntry>>,
    next_seq: u64,
    active_count: usize,
}

impl TimerHeap {
    /// 创建空定时器堆。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 调度一次性定时器。
    pub fn schedule_once(&mut self, deadline_ns: u64, tag: u64) -> TimerId {
        self.insert_timer(deadline_ns, None, tag)
    }

    /// 调度周期性定时器(零间隔自动钳制为 `1` ns 以防无限触发)。
    pub fn schedule_repeat(
        &mut self,
        first_deadline_ns: u64,
        interval_ns: u64,
        tag: u64,
    ) -> TimerId {
        self.insert_timer(first_deadline_ns, Some(interval_ns.max(1)), tag)
    }

    /// 取消定时器;过期或已取消句柄返回 `false`。
    pub fn cancel(&mut self, id: TimerId) -> bool {
        let next_seq = self.alloc_seq();
        let Some(slot) = self.slots.get_mut(id.index as usize) else {
            return false;
        };
        if slot.generation != id.generation || matches!(slot.state, TimerState::Free) {
            return false;
        }
        if matches!(slot.state, TimerState::Active) {
            self.active_count = self.active_count.saturating_sub(1);
        }
        slot.state = TimerState::Free;
        slot.generation = next_generation(slot.generation);
        slot.seq = next_seq;
        self.free_list.push(id.index);
        self.prune_top();
        true
    }

    /// 暂停活跃定时器并记录剩余时长;仅活跃态可暂停。
    pub fn pause(&mut self, id: TimerId, now_ns: u64) -> bool {
        let next_seq = self.alloc_seq();
        let Some(slot) = self.slots.get_mut(id.index as usize) else {
            return false;
        };
        if slot.generation != id.generation || !matches!(slot.state, TimerState::Active) {
            return false;
        }
        let remaining_ns = slot.deadline_ns.saturating_sub(now_ns);
        slot.state = TimerState::Paused { remaining_ns };
        slot.seq = next_seq;
        self.active_count = self.active_count.saturating_sub(1);
        self.prune_top();
        true
    }

    /// 恢复已暂停的定时器并按 `now_ns + remaining_ns` 重新入堆。
    pub fn resume(&mut self, id: TimerId, now_ns: u64) -> bool {
        let next_seq = self.alloc_seq();
        let Some(slot) = self.slots.get_mut(id.index as usize) else {
            return false;
        };
        let TimerState::Paused { remaining_ns } = slot.state else {
            return false;
        };
        if slot.generation != id.generation {
            return false;
        }
        let deadline_ns = now_ns.saturating_add(remaining_ns);
        slot.state = TimerState::Active;
        slot.deadline_ns = deadline_ns;
        slot.seq = next_seq;
        self.active_count += 1;
        self.heap.push(Reverse(HeapEntry {
            deadline_ns,
            seq: next_seq,
            id,
        }));
        true
    }

    /// 返回最近一次活跃到期时刻(严格 O(1))。
    #[must_use]
    pub fn next_deadline_ns(&self) -> Option<u64> {
        self.heap.peek().map(|entry| entry.0.deadline_ns)
    }

    /// 当前活跃(未取消、未暂停)的定时器数量。
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.active_count
    }

    /// 弹出所有 `deadline_ns <= now_ns` 的到期定时器并写入 `out`,返回本次触发数。
    ///
    /// 周期定时器采用 `deadline.saturating_add(interval)` 零漂移重入堆,
    /// 并延后到本轮弹出结束后统一入堆,确保单轮每个周期定时器最多触发一次。
    pub fn pop_expired(&mut self, now_ns: u64, out: &mut Vec<(TimerId, u64)>) -> usize {
        let mut fired = 0usize;
        let mut reschedule = Vec::new();

        while let Some(Reverse(entry)) = self.heap.peek().copied() {
            if !self.is_entry_live(entry) {
                let _ = self.heap.pop();
                continue;
            }
            if entry.deadline_ns > now_ns {
                break;
            }
            let _ = self.heap.pop();
            let seq = self.alloc_seq();
            let Some(slot) = self.slots.get_mut(entry.id.index as usize) else {
                continue;
            };
            let tag = slot.tag;
            if let Some(interval_ns) = slot.interval_ns {
                let next_deadline = entry.deadline_ns.saturating_add(interval_ns);
                slot.deadline_ns = next_deadline;
                slot.seq = seq;
                reschedule.push(HeapEntry {
                    deadline_ns: next_deadline,
                    seq,
                    id: entry.id,
                });
            } else {
                slot.state = TimerState::Free;
                slot.generation = next_generation(slot.generation);
                slot.seq = seq;
                self.active_count = self.active_count.saturating_sub(1);
                self.free_list.push(entry.id.index);
            }
            out.push((entry.id, tag));
            fired += 1;
        }

        for entry in reschedule {
            self.heap.push(Reverse(entry));
        }
        self.prune_top();
        fired
    }

    fn insert_timer(&mut self, deadline_ns: u64, interval_ns: Option<u64>, tag: u64) -> TimerId {
        let seq = self.alloc_seq();
        let id = if let Some(index) = self.free_list.pop() {
            let slot = &mut self.slots[index as usize];
            slot.state = TimerState::Active;
            slot.deadline_ns = deadline_ns;
            slot.interval_ns = interval_ns;
            slot.tag = tag;
            slot.seq = seq;
            TimerId {
                index,
                generation: slot.generation,
            }
        } else {
            let index = self.slots.len() as u32;
            let generation = 1;
            self.slots.push(TimerSlot {
                generation,
                state: TimerState::Active,
                deadline_ns,
                interval_ns,
                tag,
                seq,
            });
            TimerId { index, generation }
        };
        self.active_count += 1;
        self.heap.push(Reverse(HeapEntry {
            deadline_ns,
            seq,
            id,
        }));
        id
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        seq
    }

    fn is_entry_live(&self, entry: HeapEntry) -> bool {
        self.slots.get(entry.id.index as usize).is_some_and(|slot| {
            slot.generation == entry.id.generation
                && matches!(slot.state, TimerState::Active)
                && slot.seq == entry.seq
        })
    }

    fn prune_top(&mut self) {
        while let Some(Reverse(entry)) = self.heap.peek().copied() {
            if self.is_entry_live(entry) {
                break;
            }
            let _ = self.heap.pop();
        }
    }
}

fn next_generation(current: u32) -> u32 {
    let next = current.wrapping_add(1);
    if next == 0 { 1 } else { next }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn orders_by_deadline_and_breaks_ties_by_sequence() {
        let mut heap = TimerHeap::new();
        let a = heap.schedule_once(200, 1);
        let b = heap.schedule_once(100, 2);
        let c = heap.schedule_once(100, 3);
        let d = heap.schedule_once(150, 4);

        assert_eq!(heap.next_deadline_ns(), Some(100));
        assert_eq!(heap.active_count(), 4);

        let mut fired = Vec::new();
        assert_eq!(heap.pop_expired(200, &mut fired), 4);
        assert_eq!(fired, vec![(b, 2), (c, 3), (d, 4), (a, 1)]);
        assert_eq!(heap.active_count(), 0);
        assert_eq!(heap.next_deadline_ns(), None);
    }

    #[test]
    fn repeat_timer_reschedules_without_drift() {
        let mut heap = TimerHeap::new();
        let id = heap.schedule_repeat(100, 50, 42);
        let mut fired = Vec::new();

        // 即使当前时刻已大幅落后,本轮仍只触发一次并从 100+50=150 计算下次截止。
        assert_eq!(heap.pop_expired(120, &mut fired), 1);
        assert_eq!(fired, vec![(id, 42)]);
        assert_eq!(heap.next_deadline_ns(), Some(150));

        fired.clear();
        assert_eq!(heap.pop_expired(150, &mut fired), 1);
        assert_eq!(heap.next_deadline_ns(), Some(200));
    }

    #[test]
    fn cancel_prevents_firing_and_prevents_aba_reuse() {
        let mut heap = TimerHeap::new();
        let first = heap.schedule_once(50, 1);
        assert!(heap.cancel(first));
        assert!(!heap.cancel(first));
        assert_eq!(heap.next_deadline_ns(), None);

        let reused = heap.schedule_once(80, 2);
        assert_eq!(reused.index, first.index);
        assert_ne!(reused.generation, first.generation);
        assert!(!heap.cancel(first));
        assert_eq!(heap.active_count(), 1);
    }

    #[test]
    fn pause_and_resume_preserve_remaining_duration() {
        let mut heap = TimerHeap::new();
        let id = heap.schedule_once(100, 7);
        assert!(heap.pause(id, 40));
        assert_eq!(heap.active_count(), 0);
        assert_eq!(heap.next_deadline_ns(), None);

        let mut fired = Vec::new();
        assert_eq!(heap.pop_expired(200, &mut fired), 0);

        assert!(heap.resume(id, 200));
        assert_eq!(heap.active_count(), 1);
        assert_eq!(heap.next_deadline_ns(), Some(260));
        assert_eq!(heap.pop_expired(259, &mut fired), 0);
        assert_eq!(heap.pop_expired(260, &mut fired), 1);
        assert_eq!(fired, vec![(id, 7)]);
    }

    #[test]
    fn handles_ten_thousand_timers_in_order() {
        let mut heap = TimerHeap::new();
        let count = 10_000u64;
        for i in (0..count).rev() {
            let _ = heap.schedule_once(i * 10, i);
        }
        assert_eq!(heap.active_count(), count as usize);

        let mut fired = Vec::with_capacity(count as usize);
        assert_eq!(heap.pop_expired(count * 10, &mut fired), count as usize);
        assert!(
            fired
                .iter()
                .enumerate()
                .all(|(idx, (_, tag))| *tag == idx as u64)
        );
        assert_eq!(heap.active_count(), 0);
    }
}
