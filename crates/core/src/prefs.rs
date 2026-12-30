//! How the user set up the views, one file per account (NEX-159):
//! whether the PR list hides drafts, each section's sort order, whether
//! the diff wraps long lines (NEX-177), the header's size (NEX-253),
//! whether the PR list shows its preview (NEX-254), and the order of the
//! diff's files (NEX-258), and the scope (NEX-321).
//!
//! It lives in the state directory, next to the command-bar history: the
//! cache can be rebuilt from the host, these choices cannot. The file is
//! keyed by the account's stable ID, never its login, and is private
//! (0600). Unknown keys are ignored and missing keys take their default,
//! so an older or newer gic reads the file it finds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gic_proto::AccountId;
use serde::{Deserialize, Serialize};

use crate::sort::{Order, Saved};
use crate::{Result, paths};

/// One account's view choices. The default is how gic starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// The PR list hides drafts (Ctrl-D). Default: drafts show.
    pub hide_drafts: bool,
    /// Each section's order (`s`), by the section's key (its normalized
    /// query). A section with no entry is newest update first.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sorts: BTreeMap<String, Saved>,
    /// The diff cuts long lines instead of wrapping them (`w`, NEX-177).
    /// Default: lines wrap.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub diff_no_wrap: bool,
    /// The TUI shows the grid of keys on large terminals (Ctrl-E,
    /// NEX-253). Default: one line of keys at every size (NEX-450).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub large_header: bool,
    /// The PR list hides its preview pane on wide terminals (`p`,
    /// NEX-254). Default: the preview shows from 120x30.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_preview: bool,
    /// The diff hides its files pane on wide terminals (`t`, NEX-258).
    /// Default: the pane shows from 140 columns.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_diff_files: bool,
    /// The diff folds hunks whose changes only touch whitespace and draws
    /// such lines faint (`W`, NEX-258). Default: shown as changes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub diff_hide_space: bool,
    /// The order of the diff's files (`O`, NEX-258), by its name
    /// (`diff::order::Order::name`). Empty: path, the host's order.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub diff_order: String,
    /// The scope every view applies (`S`, `:scope`, NEX-321). `None`:
    /// no scope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<crate::scope::Saved>,
    /// The scopes the user typed last, the newest first
    /// (`scope::RECENT` at most): `S` lists them, so one turned off
    /// comes back with one key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_scopes: Vec<String>,
    /// How many starts showed the line that says where to begin
    /// (NEX-452); `FIRST_STARTS` once the user found the queue or the
    /// help. Default: a new account.
    #[serde(skip_serializing_if = "is_zero")]
    pub first_starts: u8,
}

/// The starts that show the line that says where to begin (NEX-452).
pub const FIRST_STARTS: u8 = 3;

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl Prefs {
    /// The choices of a file that cannot be read: the defaults, but for an
    /// account that has started before. A start then writes nothing
    /// (NEX-452).
    fn not_read() -> Self {
        Self {
            first_starts: FIRST_STARTS,
            ..Self::default()
        }
    }

    /// This start shows the line that says where to begin (NEX-452).
    pub fn start_line(&self) -> bool {
        self.first_starts < FIRST_STARTS
    }

    /// One start showed that line, or (`found`) the user needs it no more.
    pub fn count_start(&mut self, found: bool) {
        self.first_starts = if found {
            FIRST_STARTS
        } else {
            self.first_starts.saturating_add(1).min(FIRST_STARTS)
        };
    }

    /// The order of the section with this key.
    pub fn sort(&self, section: &str) -> Order {
        self.sorts.get(section).map(Order::from).unwrap_or_default()
    }

    /// The order of the diff's files.
    pub fn diff_order(&self) -> crate::diff::order::Order {
        crate::diff::order::Order::parse(&self.diff_order)
    }

    /// Keep the order of the diff's files; path needs no entry.
    pub fn set_diff_order(&mut self, order: crate::diff::order::Order) {
        self.diff_order = match order {
            crate::diff::order::Order::Path => String::new(),
            o => o.name().to_owned(),
        };
    }

    /// Keep `order` for the section; the default order needs no entry.
    pub fn set_sort(&mut self, section: &str, order: Order) {
        if order == Order::default() {
            self.sorts.remove(section);
        } else {
            self.sorts.insert(section.to_owned(), order.into());
        }
    }
}

/// The file of `account` under `state_dir` (`Dirs::state`).
pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
    state_dir
        .join("prefs")
        .join(format!("{}.json", paths::account_name(account)))
}

/// The saved choices. A missing file gives the defaults; a file that
/// cannot be read or parsed is logged and gives the defaults too: a view
/// choice must never stop the TUI. Blocks on disk I/O.
pub fn load(path: &Path) -> Prefs {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("cannot read the view choices {}: {e}", path.display());
            Prefs::not_read()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Prefs::default(),
        Err(e) => {
            tracing::warn!("cannot read the view choices {}: {e}", path.display());
            Prefs::not_read()
        }
    }
}

/// Save the choices. Blocks on disk I/O: call it from a worker, and await
/// one save before the next.
pub fn save(path: &Path, prefs: &Prefs) -> Result<()> {
    if let Some(dir) = path.parent() {
        paths::ensure_private_dir(dir)?;
    }
    let text = serde_json::to_string(prefs).expect("bools and strings serialize");
    paths::write_private(path, &format!("{text}\n"))
}

/// Change the saved choices: read, `change`, save, under the file's
/// lock (`paths::locked`). Each change sets one choice, so a choice
/// another gic saved in between is kept; for one choice, the last change
/// wins. A file that cannot be read is not written over: it may hold
/// every other choice (`paths::read_to_change`). Blocks on disk I/O:
/// call it from a worker, and await one change before the next.
pub fn update(path: &Path, change: impl FnOnce(&mut Prefs)) -> Result<()> {
    paths::locked(path, || {
        let mut prefs = paths::read_to_change(path, "view choices")?;
        change(&mut prefs);
        save(path, &prefs)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sort::By;
    use gic_proto::Host;

    /// Two windows on one account sort sections at once: every order
    /// stays.
    #[test]
    fn windows_at_once_keep_each_others_choices() {
        let d = std::env::temp_dir().join(format!("gic-prefs-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("prefs").join("github.com-1.json");
        let order = Order {
            by: By::Created,
            reverse: false,
        };
        crate::paths::tests::writers_at_once(4, 10, |w, r| {
            update(&path, |p| p.set_sort(&format!("section {w}-{r}"), order)).unwrap();
        });
        assert_eq!(load(&path).sorts.len(), 40);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A choice never writes over a file it could not read: the other
    /// choices in it stay, aside or in place.
    #[test]
    fn a_choice_keeps_a_file_it_could_not_read() {
        let d = std::env::temp_dir().join(format!("gic-prefs-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("prefs").join("github.com-1.json");
        std::fs::create_dir_all(&path).unwrap();
        assert!(update(&path, |p| p.hide_drafts = true).is_err());
        assert!(path.is_dir(), "left as it was");
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "[1]").unwrap();
        update(&path, |p| p.hide_drafts = true).unwrap();
        assert!(load(&path).hide_drafts);
        let aside = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter(|e| {
                let e = e.as_ref().unwrap();
                e.file_name().to_string_lossy().contains(".json.bad-")
                    && std::fs::read_to_string(e.path()).unwrap() == "[1]"
            })
            .count();
        assert_eq!(aside, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn choices_survive_a_restart_and_bad_files_give_defaults() {
        let d = std::env::temp_dir().join(format!("gic-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let account = AccountId {
            host: Host::parse("ghe.corp:8443").unwrap(),
            user_db_id: 7,
        };
        let path = file(&d, &account);
        assert!(path.ends_with("prefs/ghe.corp_8443-7.json"), "{path:?}");
        assert_eq!(load(&path), Prefs::default(), "no file yet");
        let hide = Prefs {
            hide_drafts: true,
            ..Prefs::default()
        };
        save(&path, &hide).unwrap();
        assert_eq!(load(&path), hide);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // A newer gic's keys are ignored; a broken file is not an error.
        std::fs::write(&path, r#"{"hide_drafts":true,"sort":"size"}"#).unwrap();
        assert_eq!(load(&path), hide);
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(load(&path), Prefs::not_read());
        assert!(!Prefs::not_read().start_line(), "a start writes nothing");
        let other = AccountId {
            host: Host::github_com(),
            user_db_id: 7,
        };
        assert_ne!(file(&d, &other), path, "one file per account");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// NEX-177: the diff wraps unless the account chose to cut lines. The
    /// default writes nothing, and a file from before has no key: wrap.
    #[test]
    fn the_diff_wraps_unless_cut_was_chosen() {
        assert!(!Prefs::default().diff_no_wrap);
        let cut = Prefs {
            diff_no_wrap: true,
            ..Prefs::default()
        };
        let text = serde_json::to_string(&cut).unwrap();
        assert!(text.contains("\"diff_no_wrap\":true"), "{text}");
        assert_eq!(serde_json::from_str::<Prefs>(&text).unwrap(), cut);
        let default = serde_json::to_string(&Prefs::default()).unwrap();
        assert!(!default.contains("diff_no_wrap"), "{default}");
        let old: Prefs = serde_json::from_str(r#"{"hide_drafts":true}"#).unwrap();
        assert!(!old.diff_no_wrap);
    }

    /// NEX-258: the diff's order is kept by name; path writes nothing,
    /// and a newer gic's name reads as path without losing the rest.
    #[test]
    fn the_diff_keeps_its_file_order() {
        use crate::diff::order::Order as Files;
        let mut prefs = Prefs::default();
        assert_eq!(prefs.diff_order(), Files::Path);
        prefs.set_diff_order(Files::TestsLast);
        let text = serde_json::to_string(&prefs).unwrap();
        assert!(text.contains(r#""diff_order":"tests_last""#), "{text}");
        let back: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(back.diff_order(), Files::TestsLast);
        prefs.set_diff_order(Files::Path);
        let default = serde_json::to_string(&prefs).unwrap();
        assert!(!default.contains("diff_order"), "{default}");
        let newer: Prefs =
            serde_json::from_str(r#"{"hide_drafts":true,"diff_order":"risk"}"#).unwrap();
        assert!(newer.hide_drafts);
        assert_eq!(newer.diff_order(), Files::Path);
    }

    /// NEX-452: three starts show the line that says where to begin, or
    /// fewer when the user finds the queue or the help first.
    #[test]
    fn three_starts_say_where_to_begin() {
        let mut p = Prefs::default();
        for _ in 0..FIRST_STARTS {
            assert!(p.start_line());
            p.count_start(false);
        }
        assert!(!p.start_line());
        p.count_start(false);
        assert_eq!(p.first_starts, FIRST_STARTS);
        let mut p = Prefs::default();
        p.count_start(true);
        assert!(!p.start_line());
    }

    /// NEX-159: each section keeps its order. A newer gic's order name
    /// reads as the default, and the rest of the file still counts.
    #[test]
    fn each_section_keeps_its_order() {
        let d = std::env::temp_dir().join(format!("gic-prefs-sort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = file(
            &d,
            &AccountId {
                host: Host::github_com(),
                user_db_id: 9,
            },
        );
        let size = Order {
            by: By::Size,
            reverse: true,
        };
        let mut prefs = Prefs::default();
        prefs.set_sort("is:pr review-requested:@me", size);
        save(&path, &prefs).unwrap();
        let back = load(&path);
        assert_eq!(back.sort("is:pr review-requested:@me"), size);
        assert_eq!(back.sort("is:pr author:@me"), Order::default());
        std::fs::write(
            &path,
            r#"{"hide_drafts":true,"sorts":{"q":{"by":"stars","reverse":true}}}"#,
        )
        .unwrap();
        let newer = load(&path);
        assert!(newer.hide_drafts);
        assert_eq!(newer.sort("q"), Order::default());
        prefs.set_sort("is:pr review-requested:@me", Order::default());
        assert!(prefs.sorts.is_empty(), "the default needs no entry");
        let _ = std::fs::remove_dir_all(&d);
    }
}
