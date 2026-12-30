//! The whole compare as one diff (NEX-347): Enter on a file in the
//! compare view opens every file the PR changed between the two
//! versions, in the compare's order, at the chosen file. Reviewable,
//! Gerrit and `git range-diff` show an interdiff this way.
//!
//! Each file keeps its own rules (`version_diff::read_file`): GitHub's
//! patch and counts after a plain push, a line diff of the two blobs
//! after an amend, the PR's own change at each version as a patch of
//! patches after a new base (NEX-247), and a note that says why when it
//! has no lines. The own changes are read once for all files.
//!
//! The files are read in order: the chosen file first, alone, then the
//! files after it, then those before it. When the user moves to a file
//! not read yet, the files left are read in the same order from that
//! file (NEX-370, `Job::prefer`): the step in flight and the blobs it
//! read ahead finish first. After the first, the blobs of
//! the next files are read ahead in one request, up to `AHEAD_BLOBS`
//! (NEX-365: with one query per file, the 157 files of cli/cli#14356
//! v8..v9 took 204 to 262 s; read ahead, 55 to 61 s). Blobs the cache
//! holds are not read again.
//! A read ahead that fails reads the rest file by file, as each file
//! reads alone: what was read stays, and each file left says why it has
//! no lines by its own rules. Each step sends the whole diff:
//! the files read so far with their rows, every other file with one note
//! row. The first step ends after the chosen file, so it shows at once;
//! a later step ends after `STEP_MS`, so the view does not take a new
//! diff for each small file. Blob text read from the host stops at
//! `COUNT_BUDGET_BYTES`, as counting does: no read starts past it, and
//! the files it did not reach say so.
//!
//! Nothing here runs on the UI loop, and nothing is stored.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::diff::rows::{DiffRows, Row};
use crate::diff::{FileDiff, FileText, PrDiff};
use crate::xray::compare::{COUNT_BUDGET_BYTES, Compare, CompareFile};
use crate::xray::version_diff::{
    Ahead, BlobAt, ColourJob, Colours, Kind, Owns, VersionDiff, blobs_of, read_file, stored,
};
use crate::{Error, Result};

/// A step after the first ends once it ran this long.
pub const STEP_MS: i64 = 200;

/// Blobs read ahead in one request (NEX-365): the files' blobs up to
/// this many, at least one file's. GitHub reads 20 in one query in
/// about 1.2 s (`blobs::AT_BATCH`).
pub const AHEAD_BLOBS: usize = 20;

/// The note of a file not read yet. The view says it its own way.
pub const WAITING: &str = "not read yet";

/// The note of a file past the budget.
pub fn past_budget() -> String {
    format!(
        "not read: this diff read its {} MB of file text · r reads on from the file in view",
        COUNT_BUDGET_BYTES / (1024 * 1024)
    )
}

/// One file of the whole diff, as read so far.
#[derive(Debug, Clone)]
enum Part {
    Waiting,
    Read(Arc<VersionDiff>),
    /// Why it shows no lines: its own reason, the budget, or a read that
    /// stopped.
    NotRead(String),
}

/// What the view shows of one file, beside its rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileState {
    /// Not read yet: its one row is a note.
    pub waiting: bool,
    /// What its rows compare, once read.
    pub kind: Option<Kind>,
    /// The file at the newer version, for the lines around its hunks.
    pub text: Option<Arc<FileText>>,
    /// Why its lines stay plain.
    pub colour_error: Option<String>,
}

/// The whole compare as one diff, as one step left it.
#[derive(Debug, Clone)]
pub struct WholeDiff {
    /// Every file, in the compare's order.
    pub rows: Arc<DiffRows>,
    /// By file index.
    pub files: Vec<FileState>,
    /// More steps come.
    pub reading: bool,
    /// Files were left out at the budget.
    pub budget_reached: bool,
    /// Why reading stopped before the end; the files left say "not read".
    pub error: Option<String>,
}

/// The colours of one file, by its rows' place after its header (and
/// its folded row): the whole diff's rows move as files come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileColours {
    pub path: String,
    pub colours: Colours,
}

/// A whole-compare read between its steps.
#[derive(Debug)]
pub struct Job {
    pub id: gic_proto::PrId,
    pub a: String,
    pub b: String,
    /// The files, in the compare's order. Host text.
    pub paths: Vec<String>,
    /// File indexes in the order they are read.
    order: Vec<usize>,
    next: usize,
    parts: Vec<Part>,
    compare: Option<Arc<Compare>>,
    owns: Option<Owns>,
    /// Blob text read from the host.
    spent: u64,
    /// Blobs read ahead for the files up to `ahead_to` (an index into
    /// `order`), by where they are.
    ahead: Ahead,
    ahead_to: usize,
    /// A read ahead failed: the rest is read file by file.
    file_by_file: bool,
    budget_reached: bool,
    error: Option<String>,
    /// Each read file's colour job, in read order, with where its rows
    /// start in the job's rows.
    colours: VecDeque<(String, ColourJob, usize)>,
}

impl Job {
    /// Read `paths` of the compare of `a` and `b`, from file `first` on.
    pub fn new(
        id: gic_proto::PrId,
        a: String,
        b: String,
        paths: Vec<String>,
        first: usize,
    ) -> Self {
        let n = paths.len();
        let first = first.min(n.saturating_sub(1));
        Self {
            id,
            a,
            b,
            order: (first..n).chain(0..first).collect(),
            next: 0,
            parts: vec![Part::Waiting; n],
            paths,
            compare: None,
            owns: None,
            spent: 0,
            ahead: Ahead::new(),
            ahead_to: 0,
            file_by_file: false,
            budget_reached: false,
            error: None,
            colours: VecDeque::new(),
        }
    }

    /// Every file is read, or said why not.
    pub fn done(&self) -> bool {
        self.next >= self.order.len()
    }

    /// Read file `i` next, then the files left after it, then those
    /// before it (NEX-370): the user moved to it. Files whose blobs were
    /// read ahead stay first, so no blob is read twice. A file read
    /// already, or read ahead, keeps its place. True when the order
    /// changed.
    pub fn prefer(&mut self, i: usize) -> bool {
        let from = self.next.max(self.ahead_to).min(self.order.len());
        let left = &mut self.order[from..];
        if left.first().is_none_or(|&k| k == i) || !left.contains(&i) {
            return false;
        }
        left.sort_unstable_by_key(|&k| (k < i, k));
        true
    }

    /// The next file's colours, in read order: its path and job.
    pub fn next_colour(&mut self) -> Option<(String, ColourJob, usize)> {
        self.colours.pop_front()
    }

    /// Stop: the files left say `why`.
    fn stop(&mut self, why: &str) {
        for &i in &self.order[self.next..] {
            self.parts[i] = Part::NotRead(format!("not read: {why} · r tries again"));
        }
        self.next = self.order.len();
        self.error = Some(why.to_owned());
    }
}

/// Where a file's own rows start in `d`: after its header and its
/// folded row.
pub fn rows_start(d: &DiffRows, i: usize) -> Option<usize> {
    let header = *d.file_rows.get(i)?;
    Some(header + 1 + usize::from(d.generated.get(i).copied().unwrap_or(false)))
}

/// `colours` of a file whose rows start at `start`, by place from there.
pub fn relative(path: String, mut colours: Colours, start: usize) -> FileColours {
    if let Some(painted) = colours.painted.as_mut() {
        painted.retain(|(at, _)| *at >= start);
        for (at, _) in painted.iter_mut() {
            *at -= start;
        }
    }
    FileColours { path, colours }
}

/// Read the next files of `job`: the first file alone, else the files
/// of one read ahead and on until `STEP_MS` passed. Then the whole diff
/// as it stands. An error ends the read before any file: the compare is
/// not stored, or its kind has no line diff.
pub async fn step<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    job: &mut Job,
    clock: crate::session::Clock,
) -> Result<WholeDiff> {
    if job.compare.is_none() {
        open(provider, cache, job, clock).await?;
    }
    let compare = job.compare.clone().expect("opened");
    let started = clock();
    let first = job.next == 0;
    // The step's time runs from its read ahead: the files it read ahead
    // come in one diff. A step reads ahead again only within `STEP_MS`
    // of its start, so each slow read ahead sends its own diff.
    let mut since = started;
    let mut read_ahead_once = false;
    while !job.done() {
        let i = job.order[job.next];
        if !first && !job.file_by_file && job.next >= job.ahead_to && job.spent < COUNT_BUDGET_BYTES
        {
            if read_ahead_once && clock() - started >= STEP_MS {
                break;
            }
            read_ahead(provider, cache, job, &compare, clock).await;
            read_ahead_once = true;
            since = clock();
        }
        // No read from the host starts past the budget; blobs read ahead
        // are at hand.
        if job.spent >= COUNT_BUDGET_BYTES && job.next >= job.ahead_to {
            job.budget_reached = true;
            for &k in &job.order[job.next..] {
                job.parts[k] = Part::NotRead(past_budget());
            }
            job.next = job.order.len();
            break;
        }
        let Some(f) = file_of(&compare, &job.paths[i]) else {
            job.parts[i] = Part::NotRead("not in the stored compare: r compares again".into());
            job.next += 1;
            continue;
        };
        let owns = job.owns.as_ref().expect("opened");
        match read_file(
            provider, cache, &job.id, &compare, f, owns, &job.ahead, clock,
        )
        .await
        {
            Ok(read) => {
                job.spent += read.bytes;
                let diff = Arc::new(read.diff);
                if let Some(c) = read.colour {
                    let start = rows_start(&diff.rows, 0).unwrap_or(0);
                    job.colours.push_back((job.paths[i].clone(), c, start));
                }
                job.parts[i] = Part::Read(diff);
                job.next += 1;
            }
            // This file's own reason: the others still read.
            Err(e @ (Error::Usage(_) | Error::NotFound { .. })) => {
                job.parts[i] = Part::NotRead(e.to_string());
                job.next += 1;
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "reading a file of a whole compare failed: {}",
                    e.log_text()
                );
                job.stop(&e.to_string());
            }
        }
        if first || clock() - since >= STEP_MS {
            break;
        }
    }
    let parts = job.parts.clone();
    let files: Vec<(String, Option<CompareFile>)> = job
        .paths
        .iter()
        .map(|p| (p.clone(), file_of(&compare, p)))
        .collect();
    let (a, b) = (job.a.clone(), job.b.clone());
    let complete = compare.complete;
    let mut whole =
        tokio::task::spawn_blocking(move || assemble(&a, &b, &files, &parts, complete, started))
            .await
            .map_err(|e| Error::stopped("the diff worker", &e))?;
    whole.reading = !job.done();
    whole.budget_reached = job.budget_reached;
    whole.error.clone_from(&job.error);
    Ok(whole)
}

/// Read ahead the blobs of the files from `job.next` on, in order, up to
/// `AHEAD_BLOBS` (at least the first file's), less those the cache
/// holds, in one request. Their text counts against the budget now. A
/// failure leaves the files to read their own blobs, file by file from
/// then on.
async fn read_ahead<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    job: &mut Job,
    compare: &Compare,
    clock: crate::session::Clock,
) {
    job.ahead.clear();
    job.ahead_to = job.next;
    let Some(owns) = job.owns.as_ref() else {
        return;
    };
    let mut wanted: Vec<BlobAt> = Vec::new();
    let mut end = job.next;
    while let Some(&i) = job.order.get(end) {
        let mut more = file_of(compare, &job.paths[i])
            .map(|f| blobs_of(compare, &f, owns))
            .unwrap_or_default();
        more.retain(|at| !wanted.contains(at));
        if !wanted.is_empty() && wanted.len() + more.len() > AHEAD_BLOBS {
            break;
        }
        wanted.extend(more);
        end += 1;
    }
    let got = async {
        let oids: Vec<String> = wanted.iter().filter_map(|at| at.oid.clone()).collect();
        let stored = cache.get_blobs(oids).await?;
        wanted.retain(|at| {
            at.oid
                .as_ref()
                .is_none_or(|o| !stored.iter().any(|(s, _)| s == o))
        });
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let provider =
            provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
        let name = cache
            .get_pr(job.id.clone())
            .await?
            .map(|pr| pr.summary.pr_ref.full_name)
            .ok_or_else(|| Error::NotFound {
                what: "the PR in the cache".into(),
            })?;
        crate::events::not_held(cache, clock).await?;
        let read = provider.blobs_at(&name, &wanted).await?;
        if read.len() != wanted.len() {
            return Err(Error::Internal("the host answered for other blobs".into()));
        }
        Ok(read)
    }
    .await;
    match got {
        Ok(read) => {
            job.spent += read
                .iter()
                .map(crate::xray::compare::fetched_bytes)
                .sum::<u64>();
            job.ahead.extend(wanted.into_iter().zip(read));
            job.ahead_to = end;
        }
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "reading ahead the files of a whole compare failed: {}",
                e.log_text()
            );
            job.file_by_file = true;
        }
    }
}

/// The stored compare and the own changes its kind reads from.
async fn open<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    job: &mut Job,
    clock: crate::session::Clock,
) -> Result<()> {
    let compare = stored(cache, &job.id, &job.a, &job.b).await?;
    job.owns = Some(Owns::read(provider, cache, &compare, job.id.repo_db_id, clock).await?);
    job.compare = Some(Arc::new(compare));
    Ok(())
}

/// The whole diff of `files` in order, each with its own diff once read
/// (`None`: not read yet), as a step sends it: a fixture's way to it.
/// Its time is the first file's read.
pub fn of(
    a: &str,
    b: &str,
    files: Vec<(CompareFile, Option<VersionDiff>)>,
    reading: bool,
) -> WholeDiff {
    let at = files
        .iter()
        .find_map(|(_, d)| d.as_ref())
        .map_or(0, |d| d.rows.diff.fetched_at_ms);
    let (named, parts): (Vec<_>, Vec<_>) = files
        .into_iter()
        .map(|(f, d)| {
            let part = d.map_or(Part::Waiting, |d| Part::Read(Arc::new(d)));
            ((f.path.clone(), Some(f)), part)
        })
        .unzip();
    let mut w = assemble(a, b, &named, &parts, true, at);
    w.reading = reading;
    w
}

fn file_of(c: &Compare, path: &str) -> Option<CompareFile> {
    c.files.iter().find(|f| f.path == path).cloned()
}

/// The whole diff of `parts` (by file, in the compare's order): a read
/// file's header and rows as its own diff has them, any other file with
/// one note. `files`: each file's path, and the file in the compare
/// (`None`: gone from it). Slow for big diffs: never on the UI loop.
fn assemble(
    a: &str,
    b: &str,
    files: &[(String, Option<CompareFile>)],
    parts: &[Part],
    complete: bool,
    fetched_at_ms: i64,
) -> WholeDiff {
    let mut diffs = Vec::with_capacity(parts.len());
    let mut rows = Vec::with_capacity(parts.len());
    let mut states = Vec::with_capacity(parts.len());
    for ((path, f), part) in files.iter().zip(parts) {
        let header = |f: &CompareFile| FileDiff {
            path: f.path.clone(),
            previous_path: f.previous_path.clone(),
            status: f.status.clone(),
            additions: 0,
            deletions: 0,
            patch: None,
            blob_oid: None,
        };
        let noted = |note: &str| vec![Row::Note(note.to_owned())];
        match (part, f) {
            (Part::Read(d), _) => {
                let own = &d.rows;
                diffs.push(own.diff.files[0].clone());
                let start = rows_start(own, 0).unwrap_or(own.rows.len());
                rows.push(own.rows[start..].to_vec());
                states.push(FileState {
                    waiting: false,
                    kind: Some(d.kind),
                    text: d.text.clone(),
                    colour_error: d.colour_error.clone(),
                });
            }
            (part, Some(f)) => {
                diffs.push(header(f));
                let (waiting, note) = match part {
                    Part::NotRead(why) => (false, why.as_str()),
                    _ => (true, WAITING),
                };
                rows.push(noted(note));
                states.push(FileState {
                    waiting,
                    ..FileState::default()
                });
            }
            // Not in the compare: the read said so (`NotRead`).
            (part, None) => {
                diffs.push(FileDiff {
                    path: path.clone(),
                    previous_path: None,
                    status: crate::diff::FileStatus::Unchanged,
                    additions: 0,
                    deletions: 0,
                    patch: None,
                    blob_oid: None,
                });
                rows.push(noted(match part {
                    Part::NotRead(why) => why,
                    _ => WAITING,
                }));
                states.push(FileState::default());
            }
        }
    }
    let listed = diffs.len() as u64;
    let diff = PrDiff {
        head_oid: b.to_owned(),
        base_oid: a.to_owned(),
        base_ref: None,
        files: diffs,
        files_total: if complete { listed } else { listed + 1 },
        fetched_at_ms,
        blob_oids_known: false,
    };
    WholeDiff {
        rows: Arc::new(DiffRows::with_rows(diff, rows)),
        files: states,
        reading: false,
        budget_reached: false,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(n: usize, first: usize) -> Job {
        let paths = (0..n).map(|i| format!("f{i}.rs")).collect();
        let id = gic_proto::PrId {
            host: gic_proto::Host::github_com(),
            repo_db_id: 1,
            number: 1,
        };
        Job::new(id, "a".into(), "b".into(), paths, first)
    }

    /// NEX-370: the file the user moved to is read next, then the files
    /// after it, then those before it. Files read, and files whose blobs
    /// were read ahead, keep their place.
    #[test]
    fn the_file_in_view_is_read_next() {
        let mut j = job(8, 2);
        // f2 and f3 read; f4's blobs read ahead, f4 not read yet.
        j.next = 2;
        j.ahead_to = 3;
        assert!(j.prefer(6));
        assert_eq!(j.order, [2, 3, 4, 6, 7, 0, 1, 5]);
        // Already next, read ahead, or read: no change.
        assert!(!j.prefer(6));
        assert!(!j.prefer(4));
        assert!(!j.prefer(2));
        assert_eq!(j.order, [2, 3, 4, 6, 7, 0, 1, 5]);
        // Out of range: no change.
        assert!(!j.prefer(9));
    }
}
