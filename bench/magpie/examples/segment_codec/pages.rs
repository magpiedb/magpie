//! Private scratch format. Each page holds whole records, addressed by ordinal.
//! No persistent writes. The test reader consumes only bytes produced by this run.
use ring::digest::{digest, SHA256};

pub fn put(mut i: u64, out: &mut Vec<u8>) {
    while i >= 128 {
        out.push(i as u8 | 128);
        i >>= 7
    }
    out.push(i as u8);
}
pub fn get(b: &mut &[u8]) -> u64 {
    let mut x = 0;
    for shift in (0..64).step_by(7) {
        let a = b[0];
        *b = &b[1..];
        assert!(shift != 63 || a <= 1);
        x |= u64::from(a & 127) << shift;
        if a < 128 {
            return x;
        }
    }
    unreachable!()
}

pub struct Pages {
    // first ordinal (4), byte offset (8), logical length (4), SHA256 (32).
    index: Vec<u8>,
    bytes: Vec<u8>,
    count: u32,
}
const ROW: usize = 48;
impl Pages {
    pub fn pack<'a>(rows: impl IntoIterator<Item = &'a [u8]>, target: usize) -> Self {
        let mut r = Self {
            index: vec![],
            bytes: vec![],
            count: 0,
        };
        let mut page = Vec::new();
        let mut first = 0;
        for row in rows {
            put(row.len() as u64, &mut page);
            page.extend_from_slice(row);
            r.count = r.count.checked_add(1).unwrap();
            if page.len() >= target {
                r.push(first, &page);
                first = r.count;
                page.clear();
            }
        }
        if !page.is_empty() {
            r.push(first, &page)
        }
        r.reopen()
    }
    // Exercise a real write/read boundary. An anonymous scratch file per table,
    // no persistent data and no access to the original buffers on decode.
    fn reopen(self) -> Self {
        use std::io::{Read, Seek, Write};
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"MPT1").unwrap();
        file.write_all(&self.count.to_le_bytes()).unwrap();
        file.write_all(&(self.index.len() as u64).to_le_bytes())
            .unwrap();
        file.write_all(&self.index).unwrap();
        file.write_all(&self.bytes).unwrap();
        assert_eq!(file.metadata().unwrap().len(), self.size() as u64);
        let mut hash = ring::digest::Context::new(&SHA256);
        hash.update(&self.index);
        hash.update(&self.bytes);
        let wanted = hash.finish();
        drop(self);
        file.rewind().unwrap();
        let mut header = [0; 16];
        file.read_exact(&mut header).unwrap();
        assert_eq!(&header[..4], b"MPT1");
        let count = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let len = u64::from_le_bytes(header[8..].try_into().unwrap());
        assert!(len <= file.metadata().unwrap().len() - 16 && len % ROW as u64 == 0);
        let mut index = vec![0; len as usize];
        file.read_exact(&mut index).unwrap();
        let mut bytes = vec![];
        file.read_to_end(&mut bytes).unwrap();
        let mut hash = ring::digest::Context::new(&SHA256);
        hash.update(&index);
        hash.update(&bytes);
        assert!(hash.finish().as_ref() == wanted.as_ref());
        Self {
            index,
            bytes,
            count,
        }
    }
    fn push(&mut self, first: u32, data: &[u8]) {
        self.index.extend(first.to_le_bytes());
        self.index.extend((self.bytes.len() as u64).to_le_bytes());
        self.index
            .extend(u32::try_from(data.len()).unwrap().to_le_bytes());
        self.index.extend(digest(&SHA256, data).as_ref());
        self.bytes.extend(zstd::bulk::compress(data, 9).unwrap());
    }
    pub fn size(&self) -> usize {
        self.index.len() + self.bytes.len() + 16
    }
    fn first(&self, n: usize) -> usize {
        if n == self.index.len() / ROW {
            return self.count as usize;
        }
        u32::from_le_bytes(self.index[n * ROW..n * ROW + 4].try_into().unwrap()) as usize
    }
    fn offset(&self, n: usize) -> usize {
        if n == self.index.len() / ROW {
            return self.bytes.len();
        }
        u64::from_le_bytes(self.index[n * ROW + 4..n * ROW + 12].try_into().unwrap()) as usize
    }
    pub fn page(&self, ordinal: usize) -> usize {
        assert!(ordinal < self.count as usize);
        let (mut lo, mut hi) = (0, self.index.len() / ROW);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if self.first(mid) <= ordinal {
                lo = mid
            } else {
                hi = mid
            }
        }
        lo
    }
    pub fn bytes(&self, n: usize) -> usize {
        self.offset(n + 1) - self.offset(n)
    }
    fn visit(&self, n: usize, mut f: impl FnMut(usize, &[u8])) {
        let row = &self.index[n * ROW..][..ROW];
        let len = u32::from_le_bytes(row[12..16].try_into().unwrap()) as usize;
        let page =
            zstd::bulk::decompress(&self.bytes[self.offset(n)..self.offset(n + 1)], len).unwrap();
        assert!(page.len() == len && digest(&SHA256, &page).as_ref() == &row[16..]);
        let mut b = &page[..];
        for i in self.first(n)..self.first(n + 1) {
            let len = get(&mut b) as usize;
            f(i, &b[..len]);
            b = &b[len..];
        }
        assert!(b.is_empty())
    }
    pub fn read(&self, i: usize) -> Vec<u8> {
        let mut out = None;
        self.visit(self.page(i), |j, b| {
            if j == i {
                out = Some(b.to_vec())
            }
        });
        out.unwrap()
    }
    pub fn records(&self, n: usize) -> (usize, Vec<Vec<u8>>) {
        let mut records = vec![];
        self.visit(n, |_, b| records.push(b.to_vec()));
        (self.first(n), records)
    }
    pub fn decode(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::with_capacity(self.count as usize);
        for n in 0..self.index.len() / ROW {
            self.visit(n, |i, b| {
                assert_eq!(i, out.len());
                out.push(b.to_vec())
            });
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinal_access() {
        let input = [&b""[..], b"abc", b"0123456789", b"x", b""];
        let p = Pages::pack(input, 4);
        for (i, s) in input.iter().enumerate() {
            assert_eq!(p.read(i), *s)
        }
    }
    #[test]
    #[should_panic]
    fn damaged_payload() {
        let mut p = Pages::pack([&b"sample"[..]], 32);
        p.bytes[0] ^= 1;
        p.read(0);
    }
}
