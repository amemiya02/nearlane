//! Multi-Path Chunk Scheduler (§5.6):
//! - EMA throughput-weighted path selection
//! - Bounded out-of-order window (64 chunks = 256 MiB ahead of lowest unacked chunk)
//! - Immediate re-queue of in-flight chunks on `PathDown`
//! - Tail redundancy when <= 4 unacked chunks remain

use std::collections::{BTreeSet, HashMap, VecDeque};

/// Maximum chunks in flight ahead of the lowest unacked chunk (64 * 4 MiB = 256 MiB, §5.6).
pub const MAX_OOO_WINDOW_CHUNKS: u32 = 64;
/// Tail redundancy threshold: when <= 4 unacked chunks remain, duplicate on fastest path (§5.6).
pub const TAIL_REDUNDANCY_THRESHOLD: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkKey {
    pub file_index: u32,
    pub chunk_index: u32,
}

#[derive(Debug, Clone)]
pub struct PathScheduleInfo {
    pub path_id: u32,
    pub ema_bytes_per_sec: f64,
    pub in_flight: usize,
    pub alive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledAssignment {
    pub key: ChunkKey,
    pub path_id: u32,
    pub is_tail_duplicate: bool,
}

/// Deterministic, unit-testable multi-path chunk scheduler (§5.6).
pub struct ChunkScheduler {
    /// Ordered pending queue of chunks waiting to be dispatched.
    pending: VecDeque<ChunkKey>,
    /// All unacknowledged chunks per file (used to enforce the 64-chunk bounded OOO window).
    unacked_per_file: HashMap<u32, BTreeSet<u32>>,
    /// In-flight assignments: `chunk -> set of path_ids currently carrying it`.
    in_flight: HashMap<ChunkKey, Vec<u32>>,
    /// Total remaining unacknowledged chunks across the entire session.
    total_unacked: usize,
    /// Path EMA & liveness state.
    paths: HashMap<u32, PathScheduleInfo>,
    /// Bounded OOO window size.
    ooo_window: u32,
    /// Chunks already duplicated for tail redundancy so we don't spam infinitely.
    tail_duplicated: BTreeSet<ChunkKey>,
}

impl ChunkScheduler {
    pub fn new(chunks: Vec<ChunkKey>, paths: Vec<(u32, f64)>) -> Self {
        Self::with_window(chunks, paths, MAX_OOO_WINDOW_CHUNKS)
    }

    pub fn with_window(chunks: Vec<ChunkKey>, paths: Vec<(u32, f64)>, ooo_window: u32) -> Self {
        let mut unacked_per_file: HashMap<u32, BTreeSet<u32>> = HashMap::new();
        let mut pending = VecDeque::with_capacity(chunks.len());
        for c in chunks {
            unacked_per_file
                .entry(c.file_index)
                .or_default()
                .insert(c.chunk_index);
            pending.push_back(c);
        }
        let total_unacked = pending.len();
        let path_map = paths
            .into_iter()
            .map(|(id, ema)| {
                (
                    id,
                    PathScheduleInfo {
                        path_id: id,
                        ema_bytes_per_sec: ema.max(1.0),
                        in_flight: 0,
                        alive: true,
                    },
                )
            })
            .collect();

        Self {
            pending,
            unacked_per_file,
            in_flight: HashMap::new(),
            total_unacked,
            paths: path_map,
            ooo_window,
            tail_duplicated: BTreeSet::new(),
        }
    }

    pub fn is_complete(&self) -> bool {
        self.total_unacked == 0
    }

    pub fn remaining_unacked(&self) -> usize {
        self.total_unacked
    }

    pub fn update_path_ema(&mut self, path_id: u32, ema_bytes_per_sec: f64) {
        if let Some(p) = self.paths.get_mut(&path_id) {
            p.ema_bytes_per_sec = ema_bytes_per_sec.max(1.0);
        }
    }

    /// Handle path failure: mark path dead and immediately re-queue its in-flight chunks at the front (§5.6).
    pub fn mark_path_down(&mut self, path_id: u32) {
        if let Some(p) = self.paths.get_mut(&path_id) {
            p.alive = false;
            p.in_flight = 0;
        }
        let mut to_requeue = Vec::new();
        for (key, assigned_paths) in &mut self.in_flight {
            if let Some(pos) = assigned_paths.iter().position(|&id| id == path_id) {
                assigned_paths.remove(pos);
                if assigned_paths.is_empty() {
                    to_requeue.push(*key);
                }
            }
        }
        for key in to_requeue {
            self.in_flight.remove(&key);
            self.tail_duplicated.remove(&key);
            self.pending.push_front(key);
        }
    }

    /// Acknowledge a chunk as verified and received on any path (deduplicates tail-redundant copies).
    pub fn ack_chunk(&mut self, key: ChunkKey) {
        if let Some(set) = self.unacked_per_file.get_mut(&key.file_index) {
            if set.remove(&key.chunk_index) {
                self.total_unacked = self.total_unacked.saturating_sub(1);
            }
            if set.is_empty() {
                self.unacked_per_file.remove(&key.file_index);
            }
        }
        if let Some(assigned) = self.in_flight.remove(&key) {
            for pid in assigned {
                if let Some(p) = self.paths.get_mut(&pid) {
                    p.in_flight = p.in_flight.saturating_sub(1);
                }
            }
        }
        self.tail_duplicated.remove(&key);
    }

    /// Re-queue a specific chunk (e.g. failed hash check or FileHashList mismatch).
    pub fn requeue_chunk(&mut self, key: ChunkKey) {
        if let Some(assigned) = self.in_flight.remove(&key) {
            for pid in assigned {
                if let Some(p) = self.paths.get_mut(&pid) {
                    p.in_flight = p.in_flight.saturating_sub(1);
                }
            }
        }
        let inserted = self
            .unacked_per_file
            .entry(key.file_index)
            .or_default()
            .insert(key.chunk_index);
        if inserted {
            self.total_unacked += 1;
        }
        if !self.pending.contains(&key) {
            self.pending.push_front(key);
        }
    }

    fn within_ooo_window(&self, key: ChunkKey) -> bool {
        let Some(set) = self.unacked_per_file.get(&key.file_index) else {
            return true;
        };
        let Some(&lowest_unacked) = set.first() else {
            return true;
        };
        key.chunk_index < lowest_unacked.saturating_add(self.ooo_window)
    }

    /// Pick the best live path based on EMA throughput divided by `(in_flight + 1)`.
    fn pick_best_path(&self, exclude_path: Option<u32>) -> Option<u32> {
        self.paths
            .values()
            .filter(|p| p.alive && Some(p.path_id) != exclude_path)
            .max_by(|a, b| {
                let score_a = a.ema_bytes_per_sec / ((a.in_flight + 1) as f64);
                let score_b = b.ema_bytes_per_sec / ((b.in_flight + 1) as f64);
                score_a.total_cmp(&score_b)
            })
            .map(|p| p.path_id)
    }

    fn fastest_live_path(&self) -> Option<u32> {
        self.paths
            .values()
            .filter(|p| p.alive)
            .max_by(|a, b| a.ema_bytes_per_sec.total_cmp(&b.ema_bytes_per_sec))
            .map(|p| p.path_id)
    }

    /// Obtain the next chunk assignment honoring the 64-chunk bounded OOO window and tail redundancy.
    pub fn next_assignment(&mut self) -> Option<ScheduledAssignment> {
        // 1. Dispatch a normal pending chunk within the bounded OOO window
        let mut scanned = 0;
        let len = self.pending.len();
        while scanned < len {
            let key = self.pending.pop_front()?;
            if !self
                .unacked_per_file
                .get(&key.file_index)
                .map(|s| s.contains(&key.chunk_index))
                .unwrap_or(false)
            {
                // Already acked
                scanned += 1;
                continue;
            }
            if self.within_ooo_window(key) {
                let Some(pid) = self.pick_best_path(None) else {
                    self.pending.push_front(key);
                    return None;
                };
                self.paths.get_mut(&pid).unwrap().in_flight += 1;
                self.in_flight.entry(key).or_default().push(pid);
                return Some(ScheduledAssignment {
                    key,
                    path_id: pid,
                    is_tail_duplicate: false,
                });
            } else {
                self.pending.push_back(key);
                scanned += 1;
            }
        }

        // 2. Tail redundancy (§5.6): <= 4 unacked chunks left -> duplicate on fastest live path
        if self.total_unacked > 0 && self.total_unacked <= TAIL_REDUNDANCY_THRESHOLD {
            let fastest = self.fastest_live_path()?;
            let candidate = self
                .in_flight
                .keys()
                .find(|k| !self.tail_duplicated.contains(*k))
                .copied();
            if let Some(key) = candidate {
                self.tail_duplicated.insert(key);
                self.paths.get_mut(&fastest).unwrap().in_flight += 1;
                self.in_flight.entry(key).or_default().push(fastest);
                return Some(ScheduledAssignment {
                    key,
                    path_id: fastest,
                    is_tail_duplicate: true,
                });
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_ooo_window_path_down_and_tail_redundancy() {
        let chunks: Vec<ChunkKey> = (0..70)
            .map(|i| ChunkKey {
                file_index: 0,
                chunk_index: i,
            })
            .collect();
        let mut sched = ChunkScheduler::new(
            chunks,
            vec![(0, 100_000_000.0), (1, 20_000_000.0)],
        );

        // Dispatch up to 64 chunks; chunk 64 MUST be blocked by bounded OOO window while chunk 0 is unacked
        let mut dispatched = Vec::new();
        while let Some(a) = sched.next_assignment() {
            dispatched.push(a);
        }
        assert_eq!(dispatched.len(), 64);
        assert!(dispatched.iter().all(|a| a.key.chunk_index < 64));

        // Fail path 1 -> its chunks immediately become dispatchable onto surviving path 0
        sched.mark_path_down(1);
        let mut recovered = 0;
        while let Some(a) = sched.next_assignment() {
            assert_eq!(a.path_id, 0);
            recovered += 1;
        }
        assert!(recovered > 0);

        // Ack chunks 0..66 -> 4 chunks remain -> tail redundancy activates!
        for i in 0..66 {
            sched.ack_chunk(ChunkKey {
                file_index: 0,
                chunk_index: i,
            });
        }
        let mut normal_tail = 0;
        let mut dup_tail = 0;
        while let Some(a) = sched.next_assignment() {
            if a.is_tail_duplicate {
                dup_tail += 1;
            } else {
                normal_tail += 1;
            }
        }
        assert_eq!(normal_tail, 4);
        assert_eq!(dup_tail, 4);
    }
}
