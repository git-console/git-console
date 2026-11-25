//! Where a list cuts each of its repos at one width (#643): no other repo
//! has the same two ends, where a place allows it. A frame asks for it
//! at each new width, so the work is one pass over the repos for each
//! place: hashes of their ends, and no text.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use super::super::text::{cut_at, fit_at, prefix, suffix, width};

/// Where a text is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// In the org, after this many of its cells.
    Org(usize),
    /// The whole name, the mark in place of the org.
    NoOrg,
    /// In the name, after this many cells of it, with no org.
    Name(usize),
    /// In `org/repo`, after this many cells.
    Whole(usize),
}

impl Place {
    /// Of `shown` (`org/repo`, or a repo alone) in `w` cells: `o~/repo`,
    /// then `~repo`, then the repo with both ends: a text without the org
    /// always has the mark. A repo of the one org is cut at its end.
    pub fn first(shown: &str, w: usize, mark: usize) -> Self {
        let room = w.saturating_sub(mark);
        let Some((_, name)) = shown.split_once('/') else {
            return Self::Whole(room);
        };
        match w.checked_sub(width(name) + mark) {
            Some(0) => Self::NoOrg,
            Some(spare) => Self::Org(spare - 1),
            None => Self::Name(room.div_ceil(2)),
        }
    }

    /// `shown`, wider than `w` cells, cut here.
    pub fn cut(self, shown: &str, w: usize, ell: &str) -> String {
        match (self, shown.split_once('/')) {
            (Self::Org(head), Some((org, name))) => {
                let room = w.saturating_sub(width(name) + "/".len());
                format!("{}/{name}", fit_at(org, head, room, ell))
            }
            (Self::NoOrg, Some((_, name))) => format!("{ell}{name}"),
            (Self::Name(head), Some((_, name))) => cut_at(name, head, w, ell),
            (Self::Name(head) | Self::Whole(head) | Self::Org(head), _) => {
                fit_at(shown, head, w, ell)
            }
            (Self::NoOrg, None) => fit_at(shown, 0, w, ell),
        }
    }
}

/// A hash that is already one.
#[derive(Default)]
struct Hashed(u64);

impl Hasher for Hashed {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {
        unreachable!("only u64 keys");
    }
    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }
}

type Keys<V> = HashMap<u64, V, BuildHasherDefault<Hashed>>;
type KeySet = HashSet<u64, BuildHasherDefault<Hashed>>;

/// Two hashes as one, each bit of both in its high and low bits.
fn both(a: u64, b: u64) -> u64 {
    let x = (a.rotate_left(29) ^ b).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^ (x >> 32)
}

/// Hashes of a text's first and of its last 0 to `most` cells.
#[derive(Default)]
struct Ends {
    stride: usize,
    heads: Vec<u64>,
    tails: Vec<u64>,
}

impl Ends {
    fn with(texts: usize, most: usize) -> Self {
        let cells = texts * (most + 1);
        Self {
            stride: most + 1,
            heads: Vec::with_capacity(cells),
            tails: Vec::with_capacity(cells),
        }
    }

    fn push(&mut self, s: &str) {
        fn step(h: u64, b: u8) -> u64 {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        }
        const START: u64 = 0xcbf2_9ce4_8422_2325;
        let most = self.stride - 1;
        if s.is_ascii() {
            let (mut head, mut tail) = (START, START);
            let mut bytes = s.bytes().zip(s.bytes().rev());
            for _ in 0..=most {
                self.heads.push(head);
                self.tails.push(tail);
                if let Some((first, last)) = bytes.next() {
                    (head, tail) = (step(head, first), step(tail, last));
                }
            }
            return;
        }
        for cells in 0..=most {
            let hash = |s: &mut dyn Iterator<Item = u8>| s.fold(START, step);
            self.heads.push(hash(&mut prefix(s, cells).0.bytes()));
            // A tail's bytes go last first.
            self.tails.push(hash(&mut suffix(s, cells).0.bytes().rev()));
        }
    }

    fn head(&self, i: usize, cells: usize) -> u64 {
        self.heads[i * self.stride + cells]
    }

    fn tail(&self, i: usize, cells: usize) -> u64 {
        self.tails[i * self.stride + cells]
    }
}

/// The text a key belongs to, or that several have it.
const MANY: u32 = u32::MAX;

/// What a search knows of the texts.
struct Search<'a> {
    texts: &'a [String],
    w: usize,
    mark: usize,
    /// The cells of a cut text beside its mark.
    room: usize,
    /// The cells of each text, and of its name (a repo alone: 0).
    len: Vec<usize>,
    name: Vec<usize>,
    whole_ends: Ends,
    /// The names' ends; a repo alone has those of its whole text.
    name_ends: Ends,
}

/// The place of each of `texts` in `w` cells.
pub(super) fn places(texts: &[String], w: usize, mark: usize) -> Vec<Place> {
    let mut out: Vec<Place> = texts.iter().map(|t| Place::first(t, w, mark)).collect();
    let s = Search::new(texts, w, mark);
    let mut left: Vec<usize> = (0..texts.len()).filter(|&i| s.len[i] > w).collect();
    s.keep_first(&out, &mut left);
    s.in_orgs(&mut out, &mut left);
    s.in_names(&mut out, &mut left);
    s.most_apart(&mut out, &left);
    out
}

impl<'a> Search<'a> {
    fn new(texts: &'a [String], w: usize, mark: usize) -> Self {
        let room = w.saturating_sub(mark);
        let mut whole_ends = Ends::with(texts.len(), room);
        let mut name_ends = Ends::with(texts.len(), room);
        let (mut len, mut name) = (Vec::new(), Vec::new());
        for t in texts {
            let own = t.split_once('/').map(|(_, n)| n);
            len.push(width(t));
            name.push(own.map_or(0, width));
            whole_ends.push(t);
            name_ends.push(own.unwrap_or(t));
        }
        Self {
            texts,
            w,
            mark,
            room,
            len,
            name,
            whole_ends,
            name_ends,
        }
    }

    /// The key of `i`'s whole text cut after `head` cells.
    fn whole(&self, i: usize, head: usize) -> u64 {
        both(
            self.whole_ends.head(i, head),
            self.whole_ends.tail(i, self.room - head),
        )
    }

    /// The key of `i`'s name.
    fn named(&self, i: usize, head: usize) -> u64 {
        both(
            self.name_ends.head(i, head),
            self.name_ends.tail(i, self.room - head),
        )
    }

    /// Who has which two ends, whole or by name, cut after `head` cells.
    fn table(&self, head: usize, keys: &mut Keys<u32>) {
        fn add(keys: &mut Keys<u32>, key: u64, i: u32) {
            let who = keys.entry(key).or_insert(i);
            if *who != i {
                *who = MANY;
            }
        }
        keys.clear();
        for i in 0..self.texts.len() {
            let id = i as u32;
            if self.len[i] >= self.room {
                add(keys, self.whole(i, head), id);
            }
            if self.name[i] >= self.room && self.name[i] > 0 {
                add(keys, self.named(i, head), id);
            }
        }
    }

    /// Drops those that are clear at their first place.
    fn keep_first(&self, out: &[Place], left: &mut Vec<usize>) {
        let mut keys = Keys::default();
        let mut heads: Vec<usize> = Vec::new();
        for &i in left.iter() {
            heads.extend(match out[i] {
                Place::Org(_) => None,
                Place::NoOrg => Some(0),
                Place::Name(h) | Place::Whole(h) => Some(h),
            });
        }
        heads.sort_unstable();
        heads.dedup();
        for head in heads {
            self.table(head, &mut keys);
            left.retain(|&i| {
                let key = match out[i] {
                    Place::NoOrg if head == 0 => self.named(i, 0),
                    Place::Name(h) if h == head => self.named(i, h),
                    Place::Whole(h) if h == head => self.whole(i, h),
                    _ => return true,
                };
                keys.get(&key) != Some(&(i as u32))
            });
        }
    }

    /// The cells of `i`'s org beside its whole name, when a cut org fits.
    fn org_room(&self, i: usize) -> Option<usize> {
        let own = self.name[i] + "/".len() + self.mark;
        self.w.checked_sub(own).filter(|_| self.name[i] > 0)
    }

    /// Cuts in the org tell apart the repos of one name.
    fn in_orgs(&self, out: &mut [Place], left: &mut Vec<usize>) {
        if !left.iter().any(|&i| self.org_room(i).is_some()) {
            return;
        }
        let mut same: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, t) in self.texts.iter().enumerate() {
            if let (Some(_), Some((_, name))) = (self.org_room(i), t.split_once('/')) {
                same.entry(name).or_default().push(i);
            }
        }
        let mut done = KeySet::default();
        for all in same.into_values() {
            let mut open: Vec<usize> = (0..all.len())
                .filter(|&k| left.binary_search(&all[k]).is_ok())
                .collect();
            let Some(room) = open.first().and_then(|&k| self.org_room(all[k])) else {
                continue;
            };
            let orgs = self.orgs(&all, room);
            let mut keys: Keys<u32> = Keys::default();
            // From the org's end, where its first place is too.
            for head in (0..=room).rev() {
                keys.clear();
                for (k, (_, len)) in orgs.1.iter().enumerate() {
                    if *len >= room {
                        let key = both(orgs.0.head(k, head), orgs.0.tail(k, room - head));
                        let who = keys.entry(key).or_insert(k as u32);
                        if *who != k as u32 {
                            *who = MANY;
                        }
                    }
                }
                open.retain(|&k| {
                    let key = both(orgs.0.head(k, head), orgs.0.tail(k, room - head));
                    let clear = keys.get(&key) == Some(&(k as u32));
                    if clear {
                        out[all[k]] = Place::Org(head);
                        done.insert(all[k] as u64);
                    }
                    !clear
                });
                if open.is_empty() {
                    break;
                }
            }
        }
        left.retain(|&i| !done.contains(&(i as u64)));
    }

    /// The ends of the orgs of `of`, and each one's repo and cells.
    fn orgs(&self, of: &[usize], room: usize) -> (Ends, Vec<(usize, usize)>) {
        let mut ends = Ends::with(of.len(), room);
        let cells = of
            .iter()
            .map(|&i| {
                let org = self.texts[i].split_once('/').map_or("", |(org, _)| org);
                ends.push(org);
                (i, width(org))
            })
            .collect();
        (ends, cells)
    }

    /// The heads to try, from the middle out.
    fn heads(&self) -> impl Iterator<Item = usize> + use<> {
        let (room, middle) = (self.room, self.room / 2);
        (0..=room)
            .flat_map(move |d| {
                let before = (d > 0).then(|| middle.checked_sub(d)).flatten();
                [Some(middle + d), before]
            })
            .flatten()
            .filter(move |h| *h <= room)
    }

    /// The name is cut to its place (a repo alone: its text).
    fn cuts_name(&self, i: usize) -> bool {
        self.name[i] == 0 || self.name[i] >= self.w
    }

    /// Cuts in the name, then anywhere.
    fn in_names(&self, out: &mut [Place], left: &mut Vec<usize>) {
        let mut keys = Keys::default();
        let mut whole: Vec<Option<usize>> = vec![None; self.texts.len()];
        for head in self.heads() {
            if left.is_empty() {
                return;
            }
            self.table(head, &mut keys);
            left.retain(|&i| {
                let me = Some(&(i as u32));
                if self.cuts_name(i) && keys.get(&self.named(i, head)) == me {
                    out[i] = Place::Name(head);
                    return false;
                }
                if whole[i].is_none() && keys.get(&self.whole(i, head)) == me {
                    whole[i] = Some(head);
                }
                true
            });
        }
        left.retain(|&i| match whole[i] {
            Some(head) => {
                out[i] = Place::Whole(head);
                false
            }
            None => true,
        });
    }

    /// The text of `i` at `place`, as a key; `None`: not a place for it.
    fn text_key(&self, i: usize, place: Place, orgs: &(Ends, Vec<(usize, usize)>)) -> Option<u64> {
        match place {
            Place::Whole(h) => Some(self.whole(i, h)),
            Place::Name(h) => self.cuts_name(i).then(|| self.named(i, h)),
            Place::NoOrg => Some(self.named(i, 0)),
            Place::Org(h) => {
                let room = self.org_room(i).filter(|room| h <= *room)?;
                let k = orgs.1.binary_search_by_key(&i, |(i, _)| *i).ok()?;
                let org = both(orgs.0.head(k, h), orgs.0.tail(k, room - h));
                Some(both(org, self.name_ends.tail(i, self.name[i])))
            }
        }
    }

    /// No place is clear for `left`: those of one first text take the
    /// place that tells the most of them apart.
    fn most_apart(&self, out: &mut [Place], left: &[usize]) {
        let most_room = left.iter().filter_map(|&i| self.org_room(i)).max();
        let orgs = match most_room {
            Some(room) => self.orgs(left, room),
            None => (Ends::with(0, 0), Vec::new()),
        };
        let mut alike: HashMap<(u8, u64), Vec<usize>> = HashMap::new();
        for &i in left {
            let kind = match out[i] {
                Place::Org(_) => 0,
                Place::NoOrg => 1,
                Place::Name(_) => 2,
                Place::Whole(_) => 3,
            };
            if let Some(key) = self.text_key(i, out[i], &orgs) {
                alike.entry((kind, key)).or_default().push(i);
            }
        }
        let places = || {
            let org = (0..self.room).rev().map(Place::Org);
            org.chain(self.heads().map(Place::Name))
                .chain(self.heads().map(Place::Whole))
        };
        let mut texts = KeySet::default();
        for group in alike.into_values().filter(|g| g.len() > 1) {
            let mut most = (1, None);
            for place in places() {
                texts.clear();
                let fits = group.iter().all(|&i| {
                    let key = self.text_key(i, place, &orgs);
                    key.is_some_and(|key| {
                        texts.insert(key);
                        true
                    })
                });
                if fits && texts.len() > most.0 {
                    most = (texts.len(), Some(place));
                    if most.0 == group.len() {
                        break;
                    }
                }
            }
            if let (_, Some(place)) = most {
                for &i in &group {
                    out[i] = place;
                }
            }
        }
    }
}
