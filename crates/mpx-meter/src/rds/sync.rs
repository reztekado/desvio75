//! Block synchronization and error correction.

use crate::window::Window;
use mpx_dsp::rds::{BLOCK_BITS, OFFSET_C2, OFFSETS, syndrome};

const BLOCK_MASK: u32 = (1 << BLOCK_BITS) - 1;
const GROUP_BITS: u64 = 4 * BLOCK_BITS as u64;
/// Correct blocks at the same position that are necessary for synchronization.
const BLOCKS_FOR_SYNC: u8 = 3;
/// Blocks for the calculation of the error rate: approximately 5 seconds.
const RATE_BLOCKS: usize = 228;
/// The synchronization stops after this number of wrong blocks in series.
const MAX_WRONG_BLOCKS: u32 = 40;

/// The data of four blocks. A block with errors that cannot be corrected is `None`.
pub type Group = [Option<u16>; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockResult {
    Correct,
    Corrected,
    Wrong,
}

/// Correct blocks that were found for one position of the group in the bit stream.
#[derive(Clone, Copy, Debug, Default)]
struct Candidate {
    count: u8,
    last: u64,
}

#[derive(Clone, Debug)]
struct Position {
    /// Number of the next block, from 0 to 3.
    block: usize,
    /// Bits until the end of the next block.
    remaining: u32,
    group: Group,
    wrong: u32,
}

/// Finds the blocks in the bit stream.
#[derive(Clone, Debug)]
pub struct Synchronizer {
    bits: u32,
    count: u64,
    candidates: Vec<Candidate>,
    position: Option<Position>,
    results: Window<BlockResult>,
}

impl Default for Synchronizer {
    fn default() -> Self {
        Self {
            bits: 0,
            count: 0,
            candidates: vec![Candidate::default(); GROUP_BITS as usize],
            position: None,
            results: Window::new(RATE_BLOCKS),
        }
    }
}

impl Synchronizer {
    /// Adds one bit. Gives a group when its last block is complete.
    pub fn push(&mut self, bit: bool) -> Option<Group> {
        self.bits = ((self.bits << 1) | u32::from(bit)) & BLOCK_MASK;
        self.count += 1;
        let Some(position) = &mut self.position else {
            self.search();
            return None;
        };

        position.remaining -= 1;
        if position.remaining > 0 {
            return None;
        }
        position.remaining = BLOCK_BITS;
        let offset = match (position.block, position.group[1]) {
            // Block B shows the version of the group.
            (2, Some(b)) if (b >> 11) & 1 == 1 => OFFSET_C2,
            (2, None) if syndrome(self.bits) == OFFSET_C2 => OFFSET_C2,
            (block, _) => OFFSETS[block],
        };
        let (data, result) = decode_block(self.bits, offset);
        self.results.push(result);
        position.group[position.block] = data;
        position.block = (position.block + 1) % 4;
        position.wrong = if data.is_some() {
            0
        } else {
            position.wrong + 1
        };
        let group = (position.block == 0).then(|| std::mem::take(&mut position.group));
        if position.wrong > MAX_WRONG_BLOCKS {
            self.position = None;
            self.results.clear();
        }
        group
    }

    /// Looks for correct blocks at the current bit.
    fn search(&mut self) {
        if self.count < u64::from(BLOCK_BITS) {
            return;
        }
        let found = syndrome(self.bits);
        let Some(block) = (0..4).find(|&n| found == OFFSETS[n] || (n == 2 && found == OFFSET_C2))
        else {
            return;
        };
        // Position of the group in the bit stream that this block shows.
        let start = self.count + GROUP_BITS - u64::from(BLOCK_BITS) * block as u64;
        let candidate = &mut self.candidates[(start % GROUP_BITS) as usize];
        if self.count - candidate.last > 2 * GROUP_BITS {
            candidate.count = 0;
        }
        candidate.count += 1;
        candidate.last = self.count;
        if candidate.count >= BLOCKS_FOR_SYNC {
            self.candidates.fill(Candidate::default());
            self.position = Some(Position {
                block: (block + 1) % 4,
                remaining: BLOCK_BITS,
                group: Group::default(),
                wrong: 0,
            });
        }
    }

    pub fn is_synchronized(&self) -> bool {
        self.position.is_some()
    }

    /// Part of the blocks with errors before the correction, from 0 to 1.
    pub fn block_error_rate(&self) -> Option<f64> {
        self.results
            .mean_of(|result| f64::from(u8::from(result != BlockResult::Correct)))
    }

    /// Part of the blocks that cannot be corrected, from 0 to 1.
    pub fn lost_block_rate(&self) -> Option<f64> {
        self.results
            .mean_of(|result| f64::from(u8::from(result == BlockResult::Wrong)))
    }
}

/// Checks a block and corrects one wrong bit or two adjacent wrong bits. The code can correct
/// longer errors, but then it also accepts more wrong data.
fn decode_block(block: u32, offset: u32) -> (Option<u16>, BlockResult) {
    let data = |block: u32| Some((block >> 10) as u16);
    let error = syndrome(block) ^ offset;
    if error == 0 {
        return (data(block), BlockResult::Correct);
    }
    let correction = [0b1, 0b11].into_iter().find_map(|pattern: u32| {
        (0..BLOCK_BITS)
            .map(|shift| pattern << shift)
            .find(|&pattern| pattern <= BLOCK_MASK && syndrome(pattern) == error)
    });
    match correction {
        Some(pattern) => (data(block ^ pattern), BlockResult::Corrected),
        None => (None, BlockResult::Wrong),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::rds::encode_block;

    fn bits(block: u32) -> impl Iterator<Item = bool> {
        (0..BLOCK_BITS).rev().map(move |n| (block >> n) & 1 == 1)
    }

    fn stream(group: [u16; 4], count: usize) -> Vec<bool> {
        let blocks = group.into_iter().zip(OFFSETS);
        let one: Vec<bool> = blocks
            .flat_map(|(data, offset)| bits(encode_block(data, offset)))
            .collect();
        one.repeat(count)
    }

    #[test]
    fn corrects_short_errors_only() {
        for offset in OFFSETS.into_iter().chain([OFFSET_C2]) {
            let block = encode_block(0x54A8, offset);
            for shift in 0..BLOCK_BITS - 1 {
                for pattern in [0b1, 0b11] {
                    let (data, result) = decode_block(block ^ (pattern << shift), offset);
                    assert_eq!((data, result), (Some(0x54A8), BlockResult::Corrected));
                }
            }
            let result = decode_block(block ^ 0b1000_0100_0010_0001, offset);
            assert_eq!(result, (None, BlockResult::Wrong));
        }
    }

    #[test]
    fn finds_groups_after_a_wrong_start() {
        let group = [0x8FFF, 0x0540, 0xE0CD, 0x4D50];
        let mut sync = Synchronizer::default();
        let input = stream(group, 6);
        let groups: Vec<Group> = input[37..]
            .iter()
            .filter_map(|&bit| sync.push(bit))
            .collect();
        assert!(sync.is_synchronized());
        assert!(groups.len() >= 4);
        assert_eq!(groups.last(), Some(&group.map(Some)));
        assert_eq!(sync.block_error_rate(), Some(0.0));
    }

    #[test]
    fn stops_after_the_signal_stops() {
        let mut sync = Synchronizer::default();
        for bit in stream([1, 2, 3, 4], 4) {
            sync.push(bit);
        }
        assert!(sync.is_synchronized());
        for _ in 0..26 * 45 {
            sync.push(false);
        }
        assert!(!sync.is_synchronized());
    }
}
