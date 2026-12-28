//! The bytes of a log object, and the strict check of a row of them (`row.rs`, docs/S3.md "An answer after the
//! bucket").
//!
//! A log object is one line of JSON (the head, ended by `\n`), then the records of the engine's write log, byte for byte
//! as its local file holds them: `len u32 | crc32 u32 | number u64 | JSON`, little endian. Nothing here looks into the
//! JSON of a record.

use serde::{Deserialize, Serialize};

use crate::plant;

pub const FORMAT: &str = "magpie-cluster-wal-1";
/// The header of a record: length, checksum, number.
pub const HEADER: usize = 16;
/// The first bytes of an object that hold its head for sure: the line has two numbers of 20 digits, three more numbers,
/// an id of 32 digits and fixed words.
pub(crate) const HEAD_BYTES: u64 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Records,
    /// The first fence of a start: it stops the writer before it. It names no record.
    Close,
    /// The second fence of a start: "the records go on from `next_record`, and a manifest in the bucket holds every
    /// record below it".
    Start,
}

/// The first line of a log object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Head {
    pub format: String,
    pub kind: Kind,
    /// Goes up by one each time a writer takes the store (`Manifest::writer_epoch`).
    pub writer_epoch: u64,
    /// The id of one start of a writer (`Manifest::writer_id`).
    pub writer_id: String,
    /// `records`: the numbers of the first and the last record of the object. A fence: both 0.
    pub first_record: u64,
    pub last_record: u64,
    /// `records`: `last_record + 1`. `start`: the record that the log goes on from. `close`: 0.
    pub next_record: u64,
}

/// The numbers of the first and the last record in `bytes`: whole records only, each with a good checksum, their
/// numbers going up by one. Anything else is an error with the place: a log object is made from whole records.
pub fn records(bytes: &[u8]) -> Result<(u64, u64), String> {
    let mut run: Option<(u64, u64)> = None;
    let mut at = 0usize;
    while at < bytes.len() {
        let head = bytes.get(at..at + HEADER).ok_or_else(|| format!("a record header is cut at byte {at}"))?;
        let len = u32::from_le_bytes(head[0..4].try_into().expect("4 bytes")) as usize;
        let crc = u32::from_le_bytes(head[4..8].try_into().expect("4 bytes"));
        let seq = u64::from_le_bytes(head[8..16].try_into().expect("8 bytes"));
        let body = bytes.get(at + HEADER..at + HEADER + len).ok_or_else(|| format!("record {seq} at byte {at} is cut"))?;
        if crc32fast::hash(body) != crc {
            return Err(format!("record {seq} at byte {at} has a wrong checksum"));
        }
        run = match run {
            None => Some((seq, seq)),
            Some((first, last)) if last.checked_add(1) == Some(seq) => Some((first, seq)),
            Some((_, last)) => return Err(format!("record {seq} at byte {at} follows record {last}")),
        };
        at += HEADER + len;
    }
    run.ok_or_else(|| "no record".into())
}

/// The bytes of a log object with records.
pub fn encode_records(writer_epoch: u64, writer_id: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (first_record, last_record) = records(bytes)?;
    Ok(join(&Head { format: FORMAT.into(), kind: Kind::Records, writer_epoch, writer_id: writer_id.into(), first_record, last_record, next_record: last_record + 1 }, bytes))
}

/// The bytes of a close fence.
pub fn encode_close(writer_epoch: u64, writer_id: &str) -> Vec<u8> {
    join(&Head { format: FORMAT.into(), kind: Kind::Close, writer_epoch, writer_id: writer_id.into(), first_record: 0, last_record: 0, next_record: 0 }, &[])
}

/// The bytes of a start fence. `next_record`: the number that the log goes on from.
pub fn encode_start(writer_epoch: u64, writer_id: &str, next_record: u64) -> Vec<u8> {
    join(&Head { format: FORMAT.into(), kind: Kind::Start, writer_epoch, writer_id: writer_id.into(), first_record: 0, last_record: 0, next_record }, &[])
}

fn join(head: &Head, records: &[u8]) -> Vec<u8> {
    let mut out = serde_json::to_vec(head).expect("a head is plain JSON");
    out.push(b'\n');
    out.extend_from_slice(records);
    out
}

/// The head of a log object, and the place of its first record byte. `bytes`: the object, or its first `HEAD_BYTES`. It
/// checks the head alone.
pub fn head(bytes: &[u8]) -> Result<(Head, usize), String> {
    let end = bytes.iter().position(|b| *b == b'\n').ok_or("no head line")?;
    let head: Head = serde_json::from_slice(&bytes[..end]).map_err(|e| format!("the head cannot be read: {e}"))?;
    if head.format != FORMAT {
        return Err(format!("format {:?}; this build reads {FORMAT:?}", head.format));
    }
    let (first, last, next) = (head.first_record, head.last_record, head.next_record);
    let fits = match head.kind {
        Kind::Close => (first, last, next) == (0, 0, 0),
        Kind::Start => (first, last) == (0, 0) && next > 0,
        Kind::Records => first > 0 && first <= last && last.checked_add(1) == Some(next),
    };
    if !fits {
        return Err(format!("the head of a {:?} object names the records {first}, {last} and {next}", head.kind));
    }
    Ok((head, end + 1))
}

/// `head`, and the whole object is checked: the records are whole, with good checksums, and the ones that the head names.
pub fn decode(bytes: &[u8]) -> Result<(Head, usize), String> {
    let (head, at) = head(bytes)?;
    match head.kind {
        Kind::Records => {
            let (first, last) = records(&bytes[at..])?;
            if (first, last) != (head.first_record, head.last_record) {
                return Err(format!("the head says records {}..{}, the bytes hold {first}..{last}", head.first_record, head.last_record));
            }
        }
        _ if at != bytes.len() => return Err("a fence with records".into()),
        _ => {}
    }
    Ok((head, at))
}

/// True: with this object, a reader that starts from a manifest with record `manifest_record` needs no object below it. A
/// records object that starts at or below the next record, or a start fence that names a record at or below it (a manifest
/// holds every record below the number of a start fence).
pub fn covers(head: &Head, manifest_record: u64) -> bool {
    match head.kind {
        Kind::Records => head.first_record <= manifest_record + 1,
        Kind::Start => head.next_record <= manifest_record + 1,
        Kind::Close => false,
    }
}

/// What the strict check refused: the object and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    pub n: u64,
    pub why: String,
    /// A start fence that names a record above the reader's manifest: only a writer with a newer manifest makes that.
    pub newer: bool,
}

/// The strict check of a part of the row, by the heads of its objects. It returns the number of the first record that is
/// in no object of the part and not in the manifest.
///
/// The engine's own replay ends at a gap with no error and drops what comes after it, so a gap must be found HERE.
///
/// `objects`: the numbers and heads, lowest first, from the object that covers the manifest (`covers`) or from object 1.
/// `manifest_record`: the last record of the manifest that the reader is at. The rules:
///
/// - the object numbers go up by 1;
/// - the record numbers go up by 1 through all records objects;
/// - a jump forward is taken only at a start fence, and only when the record after the jump is at or below
///   `manifest_record + 1`: the records that it passes over are in the manifest;
/// - records never go back.
pub fn check_row(objects: &[(u64, Head)], manifest_record: u64) -> Result<u64, Bad> {
    let bad = |n: u64, why: String| Err(Bad { n, why, newer: false });
    let mut next: Option<u64> = None;
    for (i, (n, head)) in objects.iter().enumerate() {
        if i == 0 {
            if !covers(head, manifest_record) && *n != 1 {
                return bad(*n, format!("the row was not read down to the manifest (record {manifest_record})"));
            }
        } else if *n != objects[i - 1].0 + 1 {
            return bad(objects[i - 1].0 + 1, format!("it is not there, and object {n} above it is"));
        }
        next = match (head.kind, next) {
            (Kind::Close, next) => next,
            (Kind::Start, Some(x)) if head.next_record < x => return bad(*n, format!("a start fence that goes on from record {}, after record {} is in the row", head.next_record, x - 1)),
            (Kind::Start, next) if next != Some(head.next_record) && head.next_record > manifest_record + 1 && !plant("jump-not-below-manifest") => {
                return Err(Bad {
                    n: *n,
                    why: format!("a start fence that jumps to record {}, and the manifest holds the records up to {manifest_record} only", head.next_record),
                    newer: true,
                });
            }
            (Kind::Start, _) => Some(head.next_record),
            (Kind::Records, None) if i > 0 || !covers(head, manifest_record) => return bad(*n, format!("records {}..{} with no start fence before them", head.first_record, head.last_record)),
            (Kind::Records, Some(x)) if head.first_record != x => {
                return bad(*n, format!("it starts at record {}, and the row is at record {x}: {}", head.first_record, if head.first_record > x { "records are missing" } else { "records come twice" }));
            }
            (Kind::Records, _) => Some(head.next_record),
        };
    }
    Ok(next.unwrap_or(0).max(manifest_record + 1))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One record in the form of the engine's log.
    pub(crate) fn record(seq: u64, json: &[u8]) -> Vec<u8> {
        [&(json.len() as u32).to_le_bytes()[..], &crc32fast::hash(json).to_le_bytes(), &seq.to_le_bytes(), json].concat()
    }

    #[test]
    fn an_object_round_trips_and_damage_is_seen() {
        let recs = [record(7, b"{\"a\":1}"), record(8, b"{}"), record(9, b"[1,2,3]")].concat();
        let obj = encode_records(3, "w1", &recs).unwrap();
        let (h, at) = decode(&obj).unwrap();
        assert_eq!((h.kind, h.writer_epoch, h.first_record, h.last_record, h.next_record), (Kind::Records, 3, 7, 9, 10));
        assert_eq!(&obj[at..], &recs[..], "the records are byte for byte what went in");
        assert_eq!(decode(&encode_close(4, "w2")).unwrap().0.kind, Kind::Close);
        assert_eq!(decode(&encode_start(4, "w2", 10)).unwrap().0.next_record, 10);
        // Every single changed bit of the records, and every cut, is an error.
        for i in at..obj.len() {
            let mut bad = obj.clone();
            bad[i] ^= 1;
            assert!(decode(&bad).is_err(), "a changed bit at byte {i} was not seen");
        }
        for cut in 0..obj.len() {
            assert!(decode(&obj[..cut]).is_err(), "a cut at byte {cut} was not seen");
        }
        assert!(encode_records(1, "w", &[record(1, b"1"), record(3, b"3")].concat()).is_err(), "a gap between records");
        assert!(encode_records(1, "w", &[]).is_err());
        assert!(encode_records(1, "w", &record(u64::MAX - 1, b"1")).is_ok());
        assert!(decode(&[encode_close(1, "w"), record(1, b"1")].concat()).is_err(), "a fence with records");
        // The longest head is inside the first bytes that a look at a head reads.
        let longest = Head { format: FORMAT.into(), kind: Kind::Records, writer_epoch: u64::MAX, writer_id: "f".repeat(32), first_record: u64::MAX, last_record: u64::MAX, next_record: u64::MAX };
        assert!((join(&longest, &[]).len() as u64) < HEAD_BYTES);
    }

    /// The bytes in the bucket never change: a build after this one must read them.
    #[test]
    fn the_bytes_of_an_object_are_fixed() {
        let want = "{\"format\":\"magpie-cluster-wal-1\",\"kind\":\"records\",\"writer_epoch\":3,\"writer_id\":\"w1\",\"first_record\":7,\"last_record\":7,\"next_record\":8}\n";
        assert_eq!(encode_records(3, "w1", &record(7, b"{}")).unwrap(), [want.as_bytes(), &[2, 0, 0, 0, 0x43, 0xbf, 0xa6, 0xa3, 7, 0, 0, 0, 0, 0, 0, 0, b'{', b'}']].concat());
        assert_eq!(encode_start(3, "w1", 8), b"{\"format\":\"magpie-cluster-wal-1\",\"kind\":\"start\",\"writer_epoch\":3,\"writer_id\":\"w1\",\"first_record\":0,\"last_record\":0,\"next_record\":8}\n");
        assert_eq!(encode_close(3, "w1"), b"{\"format\":\"magpie-cluster-wal-1\",\"kind\":\"close\",\"writer_epoch\":3,\"writer_id\":\"w1\",\"first_record\":0,\"last_record\":0,\"next_record\":0}\n");
    }

    fn recs(from: u64, to: u64) -> Head {
        head(&encode_records(1, "w", &(from..=to).flat_map(|s| record(s, b"1")).collect::<Vec<u8>>()).unwrap()).unwrap().0
    }

    fn check(objects: &[(u64, Head)], manifest: u64) -> Result<u64, String> {
        check_row(objects, manifest).map_err(|e| format!("{}{}", e.why, if e.newer { " (newer)" } else { "" }))
    }

    #[test]
    fn the_strict_check_takes_a_jump_only_at_a_start_fence_below_a_manifest() {
        let of = |bytes: Vec<u8>| head(&bytes).unwrap().0;
        let (close, start) = (of(encode_close(2, "x")), |r| of(encode_start(2, "x", r)));
        // A whole row from object 1.
        let row = vec![(1, close.clone()), (2, start(1)), (3, recs(1, 2)), (4, recs(3, 3)), (5, close.clone()), (6, start(4)), (7, recs(4, 5))];
        assert_eq!(check(&row, 0), Ok(6));
        assert_eq!(check(&row, 3), Ok(6));
        assert_eq!(check(&row[3..], 2), Ok(6), "from the object that covers the manifest");
        assert_eq!(check(&row, 9), Ok(10), "the manifest holds more than the row");
        // An object of the row is missing: each one in turn.
        for gone in 1..row.len() - 1 {
            let mut part = row.clone();
            part.remove(gone);
            assert!(check(&part, 0).is_err(), "object {} was removed and the check passed", gone + 1);
        }
        // Not read down to the manifest.
        assert!(check(&row[3..], 1).unwrap_err().contains("not read down"));
        assert!(check(&row[4..], 3).unwrap_err().contains("not read down"));
        // A gap in the records, records twice, records with no start fence.
        assert!(check(&[(1, close.clone()), (2, start(1)), (3, recs(1, 2)), (4, recs(4, 4))], 0).unwrap_err().contains("records are missing"));
        assert!(check(&[(1, close.clone()), (2, start(1)), (3, recs(1, 2)), (4, recs(2, 3))], 0).unwrap_err().contains("come twice"));
        assert!(check(&[(1, close.clone()), (2, recs(1, 2))], 0).unwrap_err().contains("no start fence"));
        // A jump: taken at a start fence when the manifest holds the records that it passes over.
        let jump = vec![(1, close.clone()), (2, start(1)), (3, recs(1, 2)), (4, close.clone()), (5, start(5)), (6, recs(5, 5))];
        assert_eq!(check(&jump, 4), Ok(6));
        assert_eq!(check(&jump[4..], 4), Ok(6));
        assert!(check(&jump, 3).unwrap_err().contains("(newer)"), "records 3 and 4 are nowhere");
        assert!(check(&jump, 2).unwrap_err().contains("(newer)"));
        // The same jump with no start fence.
        assert!(check(&[(1, close.clone()), (2, start(1)), (3, recs(1, 2)), (4, close.clone()), (5, recs(5, 5))], 4).is_err());
        // A start fence that goes back.
        assert!(check(&[(1, close.clone()), (2, start(1)), (3, recs(1, 2)), (4, start(2))], 0).unwrap_err().contains("after record 2 is in the row"));
        // A first start fence above the manifest.
        assert!(check(&[(1, close), (2, start(3))], 0).unwrap_err().contains("(newer)"));
    }
}
