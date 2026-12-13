//! The table of a trace that shares (docs/DESIGN-PIECES.md 3.4): which pieces the trace has, by their identity and by
//! their number. It is in the writer's memory only, and what is in it is exact (the module doc of `plan`).
//!
//! A company with many agents has very many small traces open at once, and each one that shares has a table: what a SMALL
//! table costs decides how many traces the writer can know (D-C-1). So the pieces of a trace and hour are one list of 28
//! bytes each, in the order of their numbers, and a table with few of them has no index: a look reads the list. (Three
//! hash maps took about 2,500 bytes for a trace of the data set `small`, where this takes about 610 (F-C-1): 90,000 open
//! traces did not fit in the account.)

use std::cell::Cell;
use std::sync::Arc;

use crate::cut::PieceId;
use crate::piece_memory::{self as pm, Account, BMap, BTable, BVec, Budgeted, Lease, Refused, Why};

/// A list of at most so many places has no index: a look reads the list (448 bytes).
const LINEAR: usize = 16;

/// What a place holds is in the top byte of its number (a number is under `plan::MAX_PIECE`, 56 bits).
const FLAGS: u32 = 56;
/// The hash of a text that the table learned whole: its place is before the first piece of the text, with its number.
const TEXT: u64 = 1 << FLAGS;
/// A pointer of another span was made to the piece. Never cleared: it only ever says "dirty".
const POINTED: u64 = 2 << FLAGS;
/// The piece and the next number are a glued pair: next to each other in the own text of one span.
const GLUED: u64 = 4 << FLAGS;
/// The piece is found by its identity. Not so for a copy, and for a piece whose hash hit other bytes.
const TARGET: u64 = 8 << FLAGS;
/// The piece is lost. Its place goes when half of the places are gone.
const GONE: u64 = 16 << FLAGS;

/// A place of the list: a piece (its identity), or the hash of a text. 28 bytes: numbers of 32 bits, so that no byte is
/// lost between two places.
#[derive(Clone, Copy)]
struct Slot {
    hash: [u32; 4],
    len: u32,
    n: [u32; 2],
}

impl Slot {
    fn new(hash: u128, len: u32, n: u64) -> Slot {
        Slot { hash: [0, 32, 64, 96].map(|b| (hash >> b) as u32), len, n: [n as u32, (n >> 32) as u32] }
    }
    fn hash(&self) -> u128 {
        self.hash.iter().rev().fold(0, |h, x| h << 32 | *x as u128)
    }
    fn n(&self) -> u64 {
        (self.n[1] as u64) << 32 | self.n[0] as u64
    }
    fn number(&self) -> u64 {
        self.n() & (TEXT - 1)
    }
    fn is(&self, flag: u64) -> bool {
        self.n() & flag != 0
    }
    fn set(&mut self, n: u64) {
        self.n = [n as u32, (n >> 32) as u32];
    }
    fn id(&self) -> PieceId {
        PieceId { hash: self.hash(), len: self.len }
    }
    fn has(&self, id: &PieceId) -> bool {
        self.n() & (TARGET | GONE) == TARGET && self.len == id.len && self.hash() == id.hash
    }
    /// The order of the list: by number, the text before the piece.
    fn key(&self) -> u64 {
        self.number() << 1 | !self.is(TEXT) as u64
    }
}

/// The place of an identity in the index. Its 128 bits are a keyed hash already: the product only spreads the ones of a
/// test.
fn spread(hash: u128) -> u64 {
    let x = (hash as u64 ^ (hash >> 64) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^ (x >> 32)
}

/// The table of one trace and hour. Each buffer pays for itself (`piece_memory`), and the box of the table is paid next to
/// it (`Hour::Table`).
pub(crate) struct Table {
    slots: BVec<Slot>,
    /// The places of the pieces that are found by their identity, once the list has more than `LINEAR` places.
    index: BTable<u32>,
    /// So many places from the first one on are in their order. All of them, but while a load learns (`Tables::learn`).
    sorted: u32,
    /// The places that are `GONE`.
    gone: u32,
    /// The place of the last look by number: most looks are for the next number.
    last: Cell<u32>,
}

impl Table {
    fn new(account: &Arc<Account>) -> Table {
        Table { slots: BVec::new(account), index: BTable::new(account), sorted: 0, gone: 0, last: Cell::new(0) }
    }

    /// The number of the piece with this identity.
    pub fn find(&self, id: &PieceId) -> Option<u64> {
        match self.index.made() {
            0 => self.slots.iter().find(|s| s.has(id)),
            _ => self.index.find(spread(id.hash), |i| self.slots[*i as usize].has(id)).map(|i| &self.slots[*i as usize]),
        }
        .map(Slot::number)
    }

    /// The place of the piece with this number.
    fn place(&self, number: u64) -> Option<usize> {
        let (key, slots) = (number << 1 | 1, &self.slots[..self.sorted as usize]);
        let from = self.last.get() as usize + 1;
        // The next number is the next place, or the one after the hash of a text.
        let near = (from..slots.len().min(from + 2)).find(|i| slots[*i].key() == key);
        let at = near.unwrap_or_else(|| slots.partition_point(|s| s.key() < key));
        let found = slots.get(at).is_some_and(|s| s.key() == key && !s.is(GONE));
        found.then(|| {
            self.last.set(at as u32);
            at
        })
    }

    fn get(&self, number: u64, flag: u64) -> Option<bool> {
        self.place(number).map(|i| self.slots[i].is(flag))
    }

    /// False: no piece with this number.
    fn mark(&mut self, number: u64, flag: u64) -> bool {
        let at = self.place(number);
        if let Some(i) = at {
            let n = self.slots[i].n();
            self.slots.as_mut_slice()[i].set(n | flag);
        }
        at.is_some()
    }

    pub fn contains(&self, number: u64) -> bool {
        self.place(number).is_some()
    }
    pub fn id(&self, number: u64) -> Option<PieceId> {
        self.place(number).map(|i| self.slots[i].id())
    }
    pub fn glued(&self, number: u64) -> bool {
        self.get(number, GLUED) == Some(true)
    }
    /// The piece and the next number are next to each other in the own text of one span.
    pub fn glue(&mut self, number: u64) {
        self.mark(number, GLUED);
    }
    /// Another span points to the piece. False: no such piece.
    pub fn point(&mut self, number: u64) -> bool {
        self.mark(number, POINTED)
    }
    /// The hash of the text whose own run starts at `first`, when the table learned it whole (3.6).
    pub fn text(&self, first: u64) -> Option<u128> {
        let at = self.slots.partition_point(|s| s.key() < first << 1);
        self.slots.get(at).filter(|s| s.key() == first << 1 && !s.is(GONE)).map(Slot::hash)
    }

    /// Room for the pieces of a text, `new` of them with an identity that the table does not have, and for the hash of the
    /// text: everything that `add` and `add_text` need. Refused: nothing of the table changed.
    pub fn room(&mut self, pieces: usize, new: usize, text: bool) -> Result<(), Refused> {
        let more = pieces + text as usize;
        self.slots.room(more, Why::Table)?;
        if self.index.made() > 0 {
            let slots = &self.slots;
            return self.index.room(new, Why::Table, |i| spread(slots[*i as usize].hash()));
        }
        if self.slots.len() + more > LINEAR {
            let had = self.slots.iter().filter(|s| s.is(TARGET)).count();
            // At least one place: an index with no room is no index.
            self.index.room((had + new).max(1), Why::Table, |_| unreachable!("an index with nothing in it"))?;
            self.fill();
        }
        Ok(())
    }

    /// Every piece that is found by its identity goes into the index, which is empty and has the room.
    fn fill(&mut self) {
        for (i, s) in self.slots.iter().enumerate().filter(|(_, s)| s.n() & (TARGET | GONE) == TARGET) {
            self.index.insert(spread(s.hash()), i as u32);
        }
    }

    /// A new own piece, with a number over all others, in the room that was made. `target`: it is found by its identity.
    pub fn add(&mut self, id: &PieceId, number: u64, target: bool) {
        debug_assert!(self.slots.last().is_none_or(|s| s.number() <= number));
        if target {
            let at = self.slots.len() as u32;
            // Two new pieces of one text with one identity and other bytes: the last one is found.
            let had = self.find(id).and_then(|n| self.place(n));
            if let Some(i) = had {
                let n = self.slots[i].n();
                self.slots.as_mut_slice()[i].set(n & !TARGET);
            }
            if self.index.made() > 0 {
                let h = spread(id.hash);
                match had.and_then(|i| self.index.find_mut(h, |x| *x == i as u32)) {
                    Some(x) => *x = at,
                    None => self.index.insert(h, at),
                }
            }
        }
        self.slots.push(Slot::new(id.hash, id.len, number | if target { TARGET } else { 0 }));
        self.sorted += 1;
    }

    /// The hash of a text that the table learns whole, before its first own piece `first` is added.
    pub fn add_text(&mut self, first: u64, hash: u128) {
        self.slots.push(Slot::new(hash, 0, first | TEXT));
        self.sorted += 1;
    }

    /// Row 1 of 3.7 for the own pieces `first .. first + count`: true when nothing points to them, and then they are gone.
    /// `stop`: the numbers from there on have no place. False: one has a pointer, or one under `stop` has no place; nothing
    /// changed.
    fn lose(&mut self, first: u64, count: u32, stop: u64) -> Option<usize> {
        let end = first + count as u64;
        let from = self.slots.partition_point(|s| s.key() < first << 1);
        let to = from + self.slots[from..].partition_point(|s| s.number() < end);
        let pieces = self.slots[from..to].iter().filter(|s| !s.is(TEXT | GONE));
        let (found, pointed) = pieces.fold((0, false), |(n, p), s| (n + 1, p || s.is(POINTED)));
        if pointed || found < stop.clamp(first, end) - first {
            return None;
        }
        for i in from..to {
            let s = self.slots[i];
            if s.is(GONE) {
                continue;
            }
            if s.is(TARGET) && self.index.made() > 0 {
                self.index.remove(spread(s.hash()), |x| *x == i as u32);
            }
            self.slots.as_mut_slice()[i].set(s.n() | GONE);
            self.gone += 1;
        }
        if self.gone as usize * 2 > self.slots.len() {
            // In place: no room is asked for.
            self.slots.retain(|s| !s.is(GONE));
            (self.sorted, self.gone) = (self.slots.len() as u32, 0);
            self.last.set(0);
            if self.index.made() > 0 {
                self.index.clear();
                self.fill();
            }
        }
        Some(found as usize)
    }

    /// The pieces of a load came in the order of the index: now in the order of their numbers. False: two have one number.
    fn sort(&mut self) -> bool {
        self.slots.as_mut_slice().sort_unstable_by_key(Slot::key);
        self.sorted = self.slots.len() as u32;
        self.last.set(0);
        self.slots.windows(2).all(|w| w[0].key() != w[1].key())
    }

    /// The end of a load: an identity is found at its lowest number.
    fn loaded(&mut self) {
        self.sort();
        for i in 0..self.slots.len() {
            let s = self.slots[i];
            if s.is(TEXT) {
                continue;
            }
            let had = if self.index.made() > 0 { self.find(&s.id()).is_some() } else { self.slots[..i].iter().any(|x| x.has(&s.id())) };
            if !had {
                self.slots.as_mut_slice()[i].set(s.n() | TARGET);
                if self.index.made() > 0 {
                    self.index.insert(spread(s.hash()), i as u32);
                }
            }
        }
    }

    fn charged(&self) -> usize {
        self.slots.bytes() + self.index.bytes()
    }

    /// Every piece: its number, its identity, POINTED, GLUED, and: it is found by its identity.
    #[cfg(test)]
    pub fn pieces(&self) -> impl Iterator<Item = (u64, PieceId, bool, bool, bool)> + '_ {
        self.slots.iter().filter(|s| !s.is(TEXT | GONE)).map(|s| (s.number(), s.id(), s.is(POINTED), s.is(GLUED), s.is(TARGET)))
    }
}

/// The state of an hour of a trace that shares. An hour that is not there shares, and the table has nothing of it yet.
pub(crate) enum Hour {
    /// The box, with what it takes next to what the table pays for itself.
    Table(Budgeted<Box<Table>>),
    /// It was rebuilt, or it is dirty and will be: its texts are written whole.
    Plain,
}

impl Hour {
    fn table(w: &Arc<Account>, why: Why) -> Result<Hour, Refused> {
        let lease = w.lease(pm::block(size_of::<Table>()), why)?;
        Ok(Hour::Table(Budgeted::new(Box::new(Table::new(w)), lease)))
    }
    fn charged(&self) -> usize {
        match self {
            Hour::Table(t) => t.lease().bytes() + t.charged(),
            Hour::Plain => 0,
        }
    }
}

type HourMap = BMap<i64, Hour>;

/// Nearly every trace is in one hour: only the second one makes a map. (The hours come from clients: a keyed hash.)
enum Hours {
    None,
    One(i64, Hour),
    Many(Budgeted<Box<HourMap>>),
}

/// The bytes of the table of an hour with `entries` pieces and `texts` texts, as a load makes it (`Tables::of_load`): its
/// box, its list, its index. ONE rule for the size of a table (D351): the projection of a load (D249) and the charge of
/// its buffers in W are this number, so the lease a load hands over is exactly what its tables are charged.
pub(crate) fn hour_bytes(entries: usize, texts: usize) -> usize {
    match entries + texts {
        0 => 0,
        n => pm::block(size_of::<Table>()) + pm::vec_bytes::<Slot>(n) + pm::index_bytes::<u32>(index_of(entries, texts)),
    }
}

/// The room of the index of such a table.
fn index_of(entries: usize, texts: usize) -> usize {
    if entries + texts > LINEAR { entries } else { 0 }
}

/// The bytes of the hours of the tables of a load with `hours` hours (as `hour_bytes`).
pub(crate) fn hours_bytes(hours: usize) -> usize {
    match hours {
        0 | 1 => 0,
        n => pm::block(size_of::<HourMap>()) + pm::map_bytes::<i64, Hour>(n),
    }
}

/// The tables of a trace that shares (3.4).
pub(crate) struct Tables {
    hours: Hours,
    /// The writer's account W.
    w: Arc<Account>,
    /// Pieces in all hours: at `limit` the table stops learning.
    entries: u32,
    limit: u32,
    /// The number of the first own piece that the table did not learn. An own number at or above it has no
    /// entry, and no pointer was made to it. (`u64::MAX`: none.)
    stop: u64,
}

impl std::fmt::Debug for Tables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tables({} pieces, {} bytes)", self.entries, self.charged())
    }
}

impl Tables {
    /// `limit`: `TABLE_LIMIT`, or what a test set (`testing::TABLE_LIMIT`). Its buffers are charged to `w` (the writer's
    /// account W) when they are made; it holds nothing yet.
    pub fn new(limit: usize, w: &Arc<Account>) -> Tables {
        Tables { hours: Hours::None, w: w.clone(), entries: 0, limit: limit.min(u32::MAX as usize) as u32, stop: u64::MAX }
    }

    /// The pieces of all hours (an eighth of a span each in the count of the cache).
    pub fn entries(&self) -> usize {
        self.entries as usize
    }
    /// The pieces that the table can still learn.
    pub fn room_left(&self) -> usize {
        if self.stopped() { 0 } else { self.limit.saturating_sub(self.entries) as usize }
    }
    pub fn stopped(&self) -> bool {
        self.stop != u64::MAX
    }
    /// The table learns nothing from the own piece `number` on.
    pub fn stop_at(&mut self, number: u64) {
        if !self.stopped() {
            self.stop = number;
        }
    }

    fn get(&self, hour: i64) -> Option<&Hour> {
        match &self.hours {
            Hours::None => None,
            Hours::One(h, x) => (*h == hour).then_some(x),
            Hours::Many(m) => m.get(&hour),
        }
    }
    fn get_mut(&mut self, hour: i64) -> Option<&mut Hour> {
        match &mut self.hours {
            Hours::None => None,
            Hours::One(h, x) => (*h == hour).then_some(x),
            Hours::Many(m) => m.get_mut(&hour),
        }
    }
    pub fn plain(&self, hour: i64) -> bool {
        matches!(self.get(hour), Some(Hour::Plain))
    }
    pub fn table(&self, hour: i64) -> Option<&Table> {
        match self.get(hour) {
            Some(Hour::Table(t)) => Some(t),
            _ => None,
        }
    }
    pub fn table_mut(&mut self, hour: i64) -> Option<&mut Table> {
        match self.get_mut(hour) {
            Some(Hour::Table(t)) => Some(t),
            _ => None,
        }
    }

    /// The hour has a table (or is PLAIN). Refused: no room, and nothing changed.
    pub fn make(&mut self, hour: i64, why: Why) -> Result<(), Refused> {
        if self.get(hour).is_some() {
            return Ok(());
        }
        let new = Hour::table(&self.w, why)?;
        match &mut self.hours {
            Hours::None => self.hours = Hours::One(hour, new),
            Hours::One(..) => {
                let lease = self.w.lease(pm::block(size_of::<HourMap>()), why)?;
                let map = HourMap::with_room(&self.w, 2, why)?;
                self.many(Budgeted::new(Box::new(map), lease)).insert_forced(hour, new); // into the room made for it
            }
            Hours::Many(m) => drop(m.insert(hour, new, why)?),
        }
        Ok(())
    }

    /// The one hour goes into `map`, which has room for it.
    fn many(&mut self, mut map: Budgeted<Box<HourMap>>) -> &mut HourMap {
        if let Hours::One(h, x) = std::mem::replace(&mut self.hours, Hours::None) {
            map.insert_forced(h, x);
        }
        self.hours = Hours::Many(map);
        match &mut self.hours {
            Hours::Many(m) => m,
            _ => unreachable!("set above"),
        }
    }

    /// The hour is dirty, or rebuilt: no table, its texts are written whole from now on. Its table is freed and its
    /// bytes go back. Never refused: a second hour that no table knew makes the map, past W if it must (`forced`).
    pub fn make_plain(&mut self, hour: i64) {
        self.entries -= self.table(hour).map_or(0, |t| (t.slots.iter().filter(|s| !s.is(TEXT | GONE)).count()) as u32);
        if let Some(x) = self.get_mut(hour) {
            *x = Hour::Plain;
            return;
        }
        match &mut self.hours {
            Hours::None => self.hours = Hours::One(hour, Hour::Plain),
            Hours::One(..) => {
                let mut lease = self.w.empty();
                let box_bytes = pm::block(size_of::<HourMap>());
                if lease.grow(box_bytes, Why::Hours).is_err() {
                    lease.force(box_bytes);
                }
                let map = Budgeted::new(Box::new(HourMap::new(&self.w)), lease);
                self.many(map).insert_forced(hour, Hour::Plain);
            }
            Hours::Many(m) => drop(m.insert_forced(hour, Hour::Plain)),
        }
    }

    /// Row 1 of 3.7: the own pieces `first .. first + count` of a text in `hour` are lost (the span is replaced).
    /// True: proved that nothing points to them (every one has an entry that is not POINTED, or is at or above the
    /// stop place); their entries are taken out. False: not proved (a POINTED entry, a missing entry below the stop
    /// place, an hour with no table): a hard case, and nothing is taken out.
    pub fn lose(&mut self, hour: i64, first: u64, count: u32) -> bool {
        if count == 0 {
            return true;
        }
        let stop = self.stop;
        let gone = match self.get_mut(hour) {
            Some(Hour::Plain) => return true, // a rebuilt hour has no piece: an old fact of it holds none either
            Some(Hour::Table(t)) => t.lose(first, count, stop),
            None => return false,
        };
        self.entries -= gone.unwrap_or(0) as u32;
        gone.is_some()
    }

    /// A new own piece in the room that was made (`Table::room`), and the hash of a text before its first one.
    pub fn add(&mut self, hour: i64, id: &PieceId, number: u64, target: bool) {
        self.table_mut(hour).expect("an hour with a table").add(id, number, target);
        self.entries += 1;
    }

    /// Gate 3d, gate 6 (D348): the bytes of the tables of a load whose hours have these (entries, texts): the map
    /// of the hours, and the buffers of each (`hours_bytes`, `hour_bytes`). Every hour has an entry.
    pub fn load_bytes(hours: impl ExactSizeIterator<Item = (usize, usize)>) -> usize {
        hours_bytes(hours.len()) + hours.map(|(e, t)| hour_bytes(e, t)).sum::<usize>()
    }

    /// Gate 3d, gate 6 (D348): the tables of a load, with room for exactly the hours, entries and texts that its
    /// first pass counted, so no table grows while the load learns. An hour whose texts are all whole has no table:
    /// it shares (D280). `own`: a lease of exactly `load_bytes` of these hours, on the account that holds the tables (W, or
    /// the account of a test): each buffer takes its part BEFORE it is made, and pays for itself from then on, as the
    /// tables a writer makes. Call it in the writer's phase: the blocks are W's.
    pub fn of_load(limit: usize, counts: impl ExactSizeIterator<Item = (i64, usize, usize)>, mut own: Lease) -> Tables {
        let mut tables = Tables::new(limit, own.account());
        if counts.len() > 1 {
            let lease = own.split(pm::block(size_of::<HourMap>()));
            let map = HourMap::with_room_paid(counts.len(), own.split(pm::map_bytes::<i64, Hour>(counts.len())));
            tables.hours = Hours::Many(Budgeted::new(Box::new(map), lease));
        }
        for (hour, entries, texts) in counts {
            let lease = own.split(pm::block(size_of::<Table>()));
            let index = index_of(entries, texts);
            let t = Table {
                slots: BVec::with_room_paid(entries + texts, own.split(pm::vec_bytes::<Slot>(entries + texts))),
                index: BTable::with_room_paid(index, own.split(pm::index_bytes::<u32>(index))),
                sorted: 0,
                gone: 0,
                last: Cell::new(0),
            };
            let x = Hour::Table(Budgeted::new(Box::new(t), lease));
            match &mut tables.hours {
                Hours::Many(m) => drop(m.insert_forced(hour, x)), // into room made above: no growth, nothing forced
                one => *one = Hours::One(hour, x),
            }
        }
        debug_assert_eq!(own.bytes(), 0, "the lease of the tables of a load is exactly their bytes");
        tables
    }

    /// The bytes charged for these tables: the map of the hours and every buffer, by the room it was made with.
    pub fn charged(&self) -> usize {
        match &self.hours {
            Hours::None => 0,
            Hours::One(_, x) => x.charged(),
            Hours::Many(m) => m.lease().bytes() + m.bytes() + m.values().map(Hour::charged).sum::<usize>(),
        }
    }

    /// Gate 3d: the entry of an own piece of a committed document, learned from the index (the hash is trusted, 3.3). False:
    /// more pieces than the first pass of the load counted for the hour (a doubt). After the last one: `sort`.
    pub fn learn(&mut self, hour: i64, number: u64, id: PieceId, glued: bool) -> bool {
        let Some(t) = self.table_mut(hour) else { return false };
        if t.slots.len() == t.slots.capacity() {
            return false;
        }
        t.slots.push(Slot::new(id.hash, id.len, number | if glued { GLUED } else { 0 }));
        self.entries += 1;
        true
    }

    /// The hours in order, each with its table (`None`: PLAIN).
    #[cfg(test)]
    pub fn in_order(&self) -> Vec<(i64, Option<&Table>)> {
        let mut v: Vec<i64> = match &self.hours {
            Hours::None => vec![],
            Hours::One(h, _) => vec![*h],
            Hours::Many(m) => m.iter().map(|(h, _)| *h).collect(),
        };
        v.sort_unstable();
        v.into_iter().map(|h| (h, self.table(h))).collect()
    }

    fn each(&mut self, mut f: impl FnMut(&mut Table)) {
        let mut one = |x: &mut Hour| if let Hour::Table(t) = x { f(t) };
        match &mut self.hours {
            Hours::None => {}
            Hours::One(_, x) => one(x),
            Hours::Many(m) => m.values_mut().for_each(one),
        }
    }

    /// Gate 3d: every own piece was learned: from here on the table is asked by number (`id`, `point`). False: two
    /// live owners of one number (a doubt).
    pub fn sort(&mut self) -> bool {
        let mut ok = true;
        self.each(|t| ok &= t.sort());
        ok
    }

    /// Gate 3d: the end of a load: every text was learned too.
    pub fn loaded(&mut self) {
        self.each(Table::loaded);
    }

    /// Gate 3d: the identity of the entry `number` of `hour`, when it has one.
    pub fn id(&self, hour: i64, number: u64) -> Option<PieceId> {
        self.table(hour)?.id(number)
    }

    /// Gate 3d: another document points to the entry `number` of `hour` (POINTED). False: no such entry.
    pub fn point(&mut self, hour: i64, number: u64) -> bool {
        self.table_mut(hour).is_some_and(|t| t.point(number))
    }

    /// Gate 3d: the hash of a text with own pieces (3.6), by its first own number. False: a text that the first pass of the
    /// load did not count (a doubt).
    pub fn learn_text(&mut self, hour: i64, first: u64, hash: u128) -> bool {
        let Some(t) = self.table_mut(hour) else { return false };
        let room = t.slots.len() < t.slots.capacity();
        if room {
            t.slots.push(Slot::new(hash, 0, first | TEXT));
        }
        room
    }

    /// The hash of the text whose own run starts at `first` in `hour`, when the table learned it whole (3.6).
    pub fn text(&self, hour: i64, first: u64) -> Option<u128> {
        self.table(hour)?.text(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The sizes that decide what a small trace costs (D-C-1): a change of them is a change of what the docs say.
    #[test]
    fn the_layout_of_a_table() {
        assert_eq!([size_of::<Slot>(), size_of::<Table>(), size_of::<Hour>(), size_of::<Tables>()], [28, 112, 24, 64]);
        // A trace with 5 pieces of one text: its box, its list.
        assert_eq!(hour_bytes(5, 1), 320);
    }

    /// The compact table against three maps (the table before D-C-1), step for step: texts of 1 to 30 pieces, identities
    /// that come again as a copy, marks by number, texts that are lost (in any order, some with a pointer), a small and a
    /// large table, a limit. Every question has the same answer, the same texts are lost, and the list never keeps more
    /// than two places for a piece that is there.
    #[test]
    fn the_table_is_the_three_maps() {
        #[derive(Default)]
        struct Maps {
            entries: HashMap<u64, (PieceId, bool, bool)>,
            by_id: HashMap<PieceId, u64>,
            texts: HashMap<u64, u128>,
        }
        // Lost, not lost for a pointer, a list made shorter, an index in use, a copy, an identity that moved to a new piece.
        let mut seen = [0usize; 6];
        for seed in 1..200u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut below = |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % n
            };
            let account = Account::new("t", pm::Phase::Test, usize::MAX);
            let mut tables = Tables::new(usize::MAX, &account);
            let mut m = Maps::default();
            let mut texts: Vec<(u64, u32)> = Vec::new();
            let (mut lost, mut ids) = (Vec::new(), std::collections::HashSet::new());
            let pool = [8, 60, 1 << 40][seed as usize % 3]; // few identities: most pieces are copies
            let mut next = below(1 << 50);
            tables.make(7, Why::Test).unwrap();
            for step in 0..60 {
                match below(6) {
                    0..=2 => {
                        let n = 1 + below(30);
                        let first = next;
                        let pieces: Vec<(PieceId, bool)> = (0..n)
                            .map(|_| {
                                let id = PieceId { hash: (below(4) as u128) << 100 | below(pool) as u128, len: 1_500 };
                                (id, if m.by_id.contains_key(&id) { below(20) == 0 } else { below(5) > 0 })
                            })
                            .collect();
                        let t = tables.table_mut(7).unwrap();
                        t.room(n as usize, pieces.iter().filter(|p| p.1).count(), true).unwrap();
                        t.add_text(first, (first as u128) << 64 | 5);
                        m.texts.insert(first, (first as u128) << 64 | 5);
                        for (id, target) in pieces {
                            ids.insert(id);
                            seen[4] += (!target && m.by_id.contains_key(&id)) as usize;
                            seen[5] += (target && m.by_id.contains_key(&id)) as usize;
                            tables.add(7, &id, next, target);
                            m.entries.insert(next, (id, false, false));
                            if target {
                                m.by_id.insert(id, next);
                            }
                            next += 1;
                        }
                        texts.push((first, n as u32));
                    }
                    3 if !texts.is_empty() => {
                        let (first, n) = texts[below(texts.len() as u64) as usize];
                        let number = first + below(n as u64);
                        let t = tables.table_mut(7).unwrap();
                        if below(3) == 0 {
                            assert!(t.point(number));
                            m.entries.get_mut(&number).unwrap().1 = true;
                        } else {
                            t.glue(number);
                            m.entries.get_mut(&number).unwrap().2 = true;
                        }
                    }
                    _ if !texts.is_empty() => {
                        let i = below(texts.len() as u64) as usize;
                        let (first, n) = texts[i];
                        let run = first..first + n as u64;
                        let free = run.clone().all(|k| !m.entries[&k].1);
                        let places = tables.table(7).unwrap().slots.len();
                        assert_eq!(tables.lose(7, first, n), free, "seed {seed}, step {step}");
                        seen[!free as usize] += 1;
                        if free {
                            texts.swap_remove(i);
                            for k in run {
                                let (id, ..) = m.entries.remove(&k).unwrap();
                                if m.by_id.get(&id) == Some(&k) {
                                    m.by_id.remove(&id);
                                }
                            }
                            m.texts.remove(&first);
                            lost.push((first, n));
                            seen[2] += (tables.table(7).unwrap().slots.len() < places) as usize;
                            assert!(!tables.lose(7, first, n), "a text is lost once");
                        }
                    }
                    _ => {}
                }
                let t = tables.table(7).unwrap();
                seen[3] += (t.index.made() > 0) as usize;
                assert_eq!(tables.entries(), m.entries.len());
                assert!(t.index.made() == 0 || t.index.len() == m.by_id.len(), "a lost piece takes no place in the index");
                assert!(t.slots.len() <= 2 * (m.entries.len() + m.texts.len()) + 1, "{} places for {} pieces", t.slots.len(), m.entries.len());
                for (k, (id, pointed, glued)) in &m.entries {
                    assert_eq!((t.id(*k), t.glued(*k)), (Some(*id), *glued), "seed {seed}, step {step}, piece {k}");
                    assert_eq!(t.get(*k, POINTED), Some(*pointed));
                }
                for id in &ids {
                    assert_eq!(t.find(id), m.by_id.get(id).copied(), "seed {seed}, step {step}, {id:?}");
                }
                for (first, n) in &lost {
                    assert!(t.text(*first).is_none() && (*first..first + *n as u64).all(|k| t.id(k).is_none()), "seed {seed}, step {step}: the lost text {first}");
                }
                for (first, n) in &texts {
                    assert_eq!(t.text(*first), m.texts.get(first).copied());
                    assert!(*n == 1 || t.text(first + 1).is_none(), "a number inside a text has no text");
                }
                assert!(!t.contains(next) && t.text(next).is_none());
                assert_eq!(tables.charged(), account.reserved(), "every byte is in the account");
            }
            drop(tables);
            assert_eq!(account.reserved(), 0);
        }
        assert!(seen.iter().all(|n| *n > 100), "a shape is missing: {seen:?}");
    }

    /// The tables of a load (`of_load`, `learn` in any order, `sort`, `learn_text`, `loaded`) are the ones that the writer
    /// made, and take exactly the bytes that were counted for them. Two pieces with one number: a doubt.
    #[test]
    fn a_loaded_table_is_the_one_that_was_made() {
        for texts in [vec![3], vec![5, 9], vec![8, 1, 30, 4], vec![400, 2]] {
            let pieces: usize = texts.iter().sum();
            let account = Account::new("t", pm::Phase::Test, usize::MAX);
            let id = |n: u64| PieceId { hash: (n as u128 % 37) << 90 | 3, len: 1_000 }; // each 37th one is a copy
            let counts = [(1i64, pieces, texts.len()), (2, 1, 1)];
            for hours in [1, 2] {
                let bytes = Tables::load_bytes(counts[..hours].iter().map(|c| (c.1, c.2)));
                let mut t = Tables::of_load(1_000, counts[..hours].iter().copied(), account.lease(bytes, Why::Test).unwrap());
                assert_eq!((t.charged(), account.reserved()), (bytes, bytes));
                let (mut first, mut firsts) = (100u64, Vec::new());
                let mut numbers = Vec::new();
                for n in &texts {
                    firsts.push(first);
                    numbers.extend(first..first + *n as u64);
                    first += *n as u64 + 2;
                }
                numbers.reverse();
                numbers.iter().for_each(|n| assert!(t.learn(1, *n, id(*n), n % 2 == 0)));
                if hours == 2 {
                    assert!(t.learn(2, 9, id(9), false));
                }
                assert!(t.sort());
                assert!(t.point(1, firsts[0]) && !t.point(1, first) && t.id(1, firsts[0]) == Some(id(firsts[0])));
                for f in firsts.iter().rev() {
                    assert!(t.learn_text(1, *f, *f as u128 + 7));
                    assert_eq!(t.id(1, *f), Some(id(*f)), "the pieces are asked while the texts are learned");
                }
                assert!(!t.learn_text(1, 5, 5), "a text that was not counted");
                t.loaded();
                for n in &numbers {
                    let lowest = numbers.iter().copied().filter(|x| id(*x) == id(*n)).min();
                    assert_eq!((t.table(1).unwrap().find(&id(*n)), t.id(1, *n)), (lowest, Some(id(*n))));
                    assert_eq!(t.table(1).unwrap().glued(*n), n % 2 == 0);
                }
                let (found, ids) = (t.table(1).unwrap().pieces().filter(|p| p.4).count(), numbers.iter().map(|n| id(*n)).collect::<std::collections::HashSet<_>>());
                assert_eq!(found, ids.len(), "one piece of each identity is found by it");
                assert_eq!(t.table(1).unwrap().index.len(), if pieces + texts.len() > LINEAR { ids.len() } else { 0 }, "a long list has its index");
                assert!(firsts.iter().all(|f| t.text(1, *f) == Some(*f as u128 + 7)));
                assert_eq!((t.charged(), t.entries()), (bytes, pieces + hours - 1), "no buffer grew");
            }
            assert_eq!(account.reserved(), 0);
            let mut t = Tables::of_load(1_000, [(1, 2, 0)].into_iter(), account.lease(hour_bytes(2, 0), Why::Test).unwrap());
            assert!(t.learn(1, 4, id(1), false) && t.learn(1, 4, id(2), false) && !t.sort(), "two owners of one number");
            assert!(!t.learn(1, 5, id(1), false), "a piece that was not counted");
        }
    }
}
