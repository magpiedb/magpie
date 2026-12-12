use std::io::{self, Write};
use std::sync::atomic::Ordering;

use common::{read_u32_vint, BinarySerializable, CountingWriter, VInt};

use crate::positions::COMPRESSION_BLOCK_SIZE;
use crate::postings::compression::{
    compressed_block_size, BlockDecoder, BlockEncoder, VIntEncoder,
};
use crate::postings::COUNTS;

/// The PositionSerializer is in charge of serializing all of the positions
/// of all of the terms of a given field.
///
/// It is valid to call write_position_delta more than once per term.
pub struct PositionSerializer<W: io::Write> {
    block_encoder: BlockEncoder,
    positions_wrt: CountingWriter<W>,
    positions_buffer: Vec<u8>,
    block: Vec<u32>,
    bit_widths: Vec<u8>,
    /// For `COUNTS`: the positions of `append_packed`, and those whose blocks were copied.
    appended: u64,
    copied: u64,
}

impl<W: io::Write> PositionSerializer<W> {
    /// Creates a new PositionSerializer writing into the given positions_wrt.
    pub fn new(positions_wrt: W) -> PositionSerializer<W> {
        PositionSerializer {
            block_encoder: BlockEncoder::new(),
            positions_wrt: CountingWriter::wrap(positions_wrt),
            positions_buffer: Vec::with_capacity(128_000),
            block: Vec::with_capacity(128),
            bit_widths: Vec::new(),
            appended: 0,
            copied: 0,
        }
    }

    /// Returns the number of bytes written in the positions write object
    /// at this point.
    /// When called before writing the positions of a term, this value is used as
    /// start offset.
    /// When called after writing the positions of a term, this value is used as
    /// end offset.
    pub fn written_bytes(&self) -> u64 {
        self.positions_wrt.written_bytes()
    }

    fn remaining_block_len(&self) -> usize {
        COMPRESSION_BLOCK_SIZE - self.block.len()
    }

    /// Writes all of the given positions delta.
    pub fn write_positions_delta(&mut self, mut positions_delta: &[u32]) {
        while !positions_delta.is_empty() {
            let remaining_block_len = self.remaining_block_len();
            let num_to_write = remaining_block_len.min(positions_delta.len());
            self.block.extend(&positions_delta[..num_to_write]);
            positions_delta = &positions_delta[num_to_write..];
            if self.remaining_block_len() == 0 {
                self.flush_block();
            }
        }
    }

    /// Adds all the position deltas of a term of another segment, as `PositionReader::packed` gives them. The bytes
    /// are those of `write_positions_delta` with the same values (a change of Magpie, CHANGES-FROM-TANTIVY.md).
    ///
    /// The full blocks are copied as they are when the term stands at the start of a block here, so for the first
    /// segment of each term. Else each block is unpacked and packed again at its new place, with no look at documents.
    /// Returns the number of positions.
    pub(crate) fn append_packed(&mut self, bit_widths: &[u8], packed: &[u8]) -> io::Result<u64> {
        let sizes = bit_widths.iter().map(|&bits| compressed_block_size(bits));
        let full_blocks: usize = sizes.clone().sum();
        if full_blocks > packed.len() || bit_widths.iter().any(|&bits| bits > 32) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the positions of a term are shorter than their header says",
            ));
        }
        let (blocks, mut tail) = packed.split_at(full_blocks);
        let mut num_positions = (bit_widths.len() * COMPRESSION_BLOCK_SIZE) as u64;
        let mut decoder = BlockDecoder::default();
        if self.block.is_empty() {
            self.bit_widths.extend_from_slice(bit_widths);
            self.positions_buffer.extend_from_slice(blocks);
            self.copied += num_positions;
        } else {
            let mut at = 0;
            for (&bits, size) in bit_widths.iter().zip(sizes) {
                decoder.uncompress_block_unsorted(&blocks[at..at + size], bits, false);
                self.write_positions_delta(decoder.output_array());
                at += size;
            }
        }
        // Fewer positions than a block, one byte for each 7 bits.
        while !tail.is_empty() {
            let delta = read_u32_vint(&mut tail);
            self.write_positions_delta(&[delta]);
            num_positions += 1;
        }
        self.appended += num_positions;
        Ok(num_positions)
    }

    fn flush_block(&mut self) {
        // encode the positions in the block
        if self.block.is_empty() {
            return;
        }
        if self.block.len() == COMPRESSION_BLOCK_SIZE {
            let (bit_width, block_encoded): (u8, &[u8]) = self
                .block_encoder
                .compress_block_unsorted(&self.block[..], false);
            self.bit_widths.push(bit_width);
            self.positions_buffer.extend(block_encoded);
        } else {
            debug_assert!(self.block.len() < COMPRESSION_BLOCK_SIZE);
            let block_vint_encoded = self.block_encoder.compress_vint_unsorted(&self.block[..]);
            self.positions_buffer.extend_from_slice(block_vint_encoded);
        }
        self.block.clear();
    }

    /// Close the positions for the current term.
    pub fn close_term(&mut self) -> io::Result<()> {
        self.flush_block();
        VInt(self.bit_widths.len() as u64).serialize(&mut self.positions_wrt)?;
        self.positions_wrt.write_all(&self.bit_widths[..])?;
        self.positions_wrt.write_all(&self.positions_buffer)?;
        self.bit_widths.clear();
        self.positions_buffer.clear();
        Ok(())
    }

    /// Close the positions for this term and flushes the data.
    pub fn close(mut self) -> io::Result<()> {
        COUNTS.merged_positions.fetch_add(self.appended, Ordering::Relaxed);
        COUNTS.copied_positions.fetch_add(self.copied, Ordering::Relaxed);
        self.positions_wrt.flush()
    }
}

/// Tests of `append_packed` (a change of Magpie). `tests/magpie_changes.rs` compares whole merges.
#[cfg(test)]
mod tests {
    use super::PositionSerializer;
    use crate::directory::OwnedBytes;
    use crate::positions::PositionReader;

    /// The bytes of one term that gets these lists, one after the other: each as a term of another segment
    /// (`packed`), or value by value.
    fn term(lists: &[Vec<u32>], packed: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut serializer = PositionSerializer::new(&mut out);
        for list in lists {
            if packed {
                let reader = PositionReader::open(OwnedBytes::new(term(&[list.clone()], false)));
                let reader = reader.unwrap();
                let (bit_widths, blocks) = reader.packed();
                let count = serializer.append_packed(bit_widths, blocks).unwrap();
                assert_eq!(count as usize, list.len());
            } else {
                serializer.write_positions_delta(list);
            }
        }
        serializer.close_term().unwrap();
        serializer.close().unwrap();
        out
    }

    #[test]
    fn packed_lists_give_the_bytes_of_their_values() {
        // Values of every width, 0 bits too, and the largest one.
        let list = |len: usize, seed: usize| -> Vec<u32> {
            (0..len)
                .map(|i| match (i / 128 + seed) % 5 {
                    0 => 0,
                    1 => (i % 2) as u32,
                    2 => (i * 7919 % 300) as u32,
                    3 => (i * 104_729) as u32,
                    _ => u32::MAX - (i % 3) as u32,
                })
                .collect()
        };
        let sizes = [0, 1, 127, 128, 129, 256, 300, 640, 1000];
        for a in sizes {
            for b in sizes {
                for c in [0, 1, 128, 700] {
                    let lists = [list(a, 0), list(b, 1), list(c, 2)];
                    assert!(term(&lists, true) == term(&lists, false), "{a} {b} {c}");
                }
            }
        }
    }

    #[test]
    fn a_damaged_list_is_an_error() {
        let bytes = term(&[vec![5; 300]], false);
        let reader = PositionReader::open(OwnedBytes::new(bytes)).unwrap();
        let (bit_widths, blocks) = reader.packed();
        let mut out = Vec::new();
        let mut serializer = PositionSerializer::new(&mut out);
        assert!(serializer.append_packed(bit_widths, &blocks[..90]).is_err());
        assert!(serializer.append_packed(&[33, 0], blocks).is_err());
    }
}
