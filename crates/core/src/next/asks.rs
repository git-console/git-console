//! "Someone asked me since my last word" (NEX-426, NEX-372): one rule
//! for `:next`'s issue rows (YOUR ISSUES) and PR rows (RETURNED TO YOU).
//! A word asks me when another account wrote it after my last word, it
//! is not hidden, and it names `@me` outside code. From stored words
//! only: when the words held cannot tell, the answer is "not known".

use gic_proto::AuthorKind;

/// One word on an issue or a PR: a description, a comment or a review's
/// text. Host text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word<'a> {
    /// `None`: GitHub gave no account.
    pub login: Option<&'a str>,
    pub kind: AuthorKind,
    /// When it was written (host time).
    pub at_ms: i64,
    pub text: &'a str,
    /// GitHub hid ("minimized") it.
    pub hidden: bool,
}

/// Words that asked me after my last word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// When the first of them was written: how long it waits on me.
    pub first_ms: i64,
    /// When the newest was written: a newer one wakes a snooze.
    pub newest_ms: i64,
    /// Who asked, oldest first: login and kind (host text). A login
    /// shows once; `None` (GitHub gave no account) is never merged with
    /// another, nor with a real `ghost`.
    pub by: Vec<(Option<String>, AuthorKind)>,
}

impl Asked {
    /// Of `by`, the bots, by the host's account type (NEX-237).
    pub fn bots(&self) -> usize {
        self.by
            .iter()
            .filter(|(_, kind)| *kind == AuthorKind::Bot)
            .count()
    }
}

/// Whether someone asked me, from one issue's or PR's stored words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskState {
    Asked(Asked),
    No,
    NotKnown,
}

/// The rule over `words`, oldest first. `whole`: the words are all the
/// words since the start; else older words were not read, and with no
/// word of mine among those held, a word not read may ask me.
pub fn ask_state(words: &[Word<'_>], me: &str, whole: bool) -> AskState {
    let mine = |login: Option<&str>| login.is_some_and(|l| l.eq_ignore_ascii_case(me));
    let last_mine = words.iter().rposition(|w| mine(w.login));
    let after = last_mine.map_or(0, |i| i + 1);
    let asks: Vec<&Word<'_>> = words[after..]
        .iter()
        .filter(|w| !w.hidden && !mine(w.login) && mentions(w.text, me))
        .collect();
    if let (Some(first), Some(newest)) = (asks.first(), asks.last()) {
        let mut by: Vec<(Option<String>, AuthorKind)> = Vec::new();
        for w in &asks {
            let seen = w.login.is_some_and(|login| {
                by.iter()
                    .any(|(l, _)| l.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(login)))
            });
            if !seen {
                by.push((w.login.map(str::to_owned), w.kind));
            }
        }
        return AskState::Asked(Asked {
            first_ms: first.at_ms,
            newest_ms: newest.at_ms,
            by,
        });
    }
    // No word read asks me after my last one. Known when my last word is
    // among those read, or every word was read.
    if last_mine.is_some() || whole {
        AskState::No
    } else {
        AskState::NotKnown
    }
}

/// What a PR's words said about one account when its detail was written
/// (NEX-372, `pr_detail_state.asks_json`): `of_conversation`'s answer,
/// so `:next` never parses whole conversations on a read. `NotKnown`
/// here means a list GitHub cut held no word of `me`: a new read cannot
/// tell more while the list stays cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    /// The login the rule ran for: the cache's account at the write. A
    /// renamed account reads as "not read".
    pub me: String,
    pub state: AskState,
}

/// The digest of `c` for `me`; `None` when the reviews' text was not
/// asked (a read from before NEX-372).
pub fn digest(c: &crate::cache::Conversation, me: &str) -> Option<Digest> {
    c.reviews.as_ref()?;
    Some(Digest {
        me: me.to_owned(),
        state: of_conversation(c, me),
    })
}

/// The rule over a PR's stored conversation (NEX-372): its comments and
/// its reviews' text, oldest first. The PR's description is no word.
/// Not known when the reviews' text was not asked (a read from before
/// NEX-372). When GitHub cut a list, only the words from that list's
/// earliest held word on are whole; older words of the other list are
/// left out, so "my last word" is never one that a cut word came after.
/// GitHub lists reviews by when they were started, and a review can stay
/// pending long before it is sent: the boundary of the reviews is the
/// earliest send time held. A review started before every held one and
/// sent after that time is not seen (a known limit).
pub fn of_conversation(c: &crate::cache::Conversation, me: &str) -> AskState {
    let Some(r) = &c.reviews else {
        return AskState::NotKnown;
    };
    let comments_cut = c.total > c.comments.len() as u64;
    let reviews_cut = r.total > r.reviews.len() as u64;
    let from = [
        (
            comments_cut,
            c.comments.iter().map(|w| w.created_at_ms).min(),
        ),
        (
            reviews_cut,
            r.reviews.iter().map(|w| w.submitted_at_ms).min(),
        ),
    ]
    .into_iter()
    .filter(|(cut, _)| *cut)
    .map(|(_, oldest)| oldest.unwrap_or(i64::MAX))
    .max()
    .unwrap_or(i64::MIN);
    let mut words: Vec<Word<'_>> = c
        .comments
        .iter()
        .map(|w| Word {
            login: w.author_login.as_deref(),
            kind: w.author_kind,
            at_ms: w.created_at_ms,
            text: &w.body,
            hidden: w.minimized,
        })
        .chain(r.reviews.iter().map(|w| Word {
            login: w.author_login.as_deref(),
            kind: w.author_kind,
            at_ms: w.submitted_at_ms,
            text: &w.body,
            hidden: w.minimized,
        }))
        .filter(|w| w.at_ms >= from)
        .collect();
    words.sort_by_key(|w| w.at_ms);
    ask_state(&words, me, !comments_cut && !reviews_cut)
}

/// Whether `text` names `@login` outside code, as GitHub links a mention:
/// no letter, digit, `-`, `_` or `/` right before the `@`, and no letter,
/// digit, `-` or `_` right after the login. Case does not matter.
pub fn mentions(text: &str, login: &str) -> bool {
    if login.is_empty() {
        return false;
    }
    // Most words name nobody: look for `@login` first, with no copy
    // (`:next` reads every stored word of its PRs, NEX-372). Logins are
    // ASCII.
    let (t, l) = (text.as_bytes(), login.as_bytes());
    let named = t.iter().enumerate().any(|(i, b)| {
        *b == b'@'
            && t.get(i + 1..i + 1 + l.len())
                .is_some_and(|w| w.eq_ignore_ascii_case(l))
    });
    if !named {
        return false;
    }
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let run = |c: char| trimmed.chars().take_while(|x| *x == c).count();
        let opens = [('`', run('`')), ('~', run('~'))]
            .into_iter()
            .find(|(_, n)| *n >= 3);
        match (fence, opens) {
            (Some((c, n)), Some((o, m))) if o == c && m >= n => {
                fence = None;
                continue;
            }
            (Some(_), _) => continue,
            (None, Some(open)) => {
                fence = Some(open);
                continue;
            }
            (None, None) => {}
        }
        if mention_in_line(&outside_code(line), login) {
            return true;
        }
    }
    false
}

/// A line without its inline code spans: a run of backticks opens one,
/// and the next run of the same length closes it. An open span with no
/// close is text, as in CommonMark.
fn outside_code(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '`' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let n = chars[i..].iter().take_while(|c| **c == '`').count();
        // The closing run of exactly `n` backticks.
        let mut j = i + n;
        let mut close = None;
        while j < chars.len() {
            if chars[j] == '`' {
                let m = chars[j..].iter().take_while(|c| **c == '`').count();
                if m == n {
                    close = Some(j);
                    break;
                }
                j += m;
            } else {
                j += 1;
            }
        }
        match close {
            Some(j) => {
                out.push(' ');
                i = j + n;
            }
            None => {
                out.extend(&chars[i..i + n]);
                i += n;
            }
        }
    }
    out
}

fn mention_in_line(line: &str, login: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let lower = line.to_ascii_lowercase();
    let want = format!("@{}", login.to_ascii_lowercase());
    let mut from = 0;
    while let Some(at) = lower[from..].find(&want) {
        let start = from + at;
        let end = start + want.len();
        let before = lower[..start].chars().next_back();
        let after = lower[end..].chars().next();
        if before.is_none_or(|c| !word(c) && c != '/') && after.is_none_or(|c| !word(c)) {
            return true;
        }
        from = start + 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "torben";

    /// A mention counts as GitHub links one: outside code, with the login
    /// whole, any case; never inside an email, a path or a longer login.
    #[test]
    fn a_mention_is_a_whole_login_outside_code() {
        assert!(mentions("@torben can you look?", ME));
        assert!(mentions("cc @Torben.", ME));
        assert!(mentions("(@torben)", ME));
        assert!(mentions("line one\nping @torben", ME));
        assert!(!mentions("@torbenlabs", ME), "a longer login");
        assert!(!mentions("@torben-x", ME));
        assert!(!mentions("@torben_x", ME));
        assert!(!mentions("mail x@torben", ME), "an email");
        assert!(!mentions("org/@torben", ME), "a path");
        assert!(!mentions("run `gic @torben`", ME), "inline code");
        assert!(!mentions("run ``a ` @torben``", ME), "a double span");
        assert!(mentions("an open ` tick @torben", ME), "no close: text");
        assert!(!mentions("```\n@torben\n```", ME), "a fence");
        assert!(!mentions("~~~sh\n@torben\n~~~", ME), "a tilde fence");
        assert!(mentions("```\ncode\n```\n@torben", ME), "after the fence");
        assert!(
            !mentions("````\n```\n@torben\n````", ME),
            "a shorter run inside"
        );
        assert!(!mentions("@torben", ""));
    }

    fn comment(who: &str, at: i64, body: &str) -> crate::cache::ConversationComment {
        crate::cache::ConversationComment {
            db_id: at as u64,
            author_login: Some(who.into()),
            author_kind: AuthorKind::User,
            author_association: None,
            body: body.into(),
            created_at_ms: at,
            minimized: false,
            minimized_reason: None,
        }
    }

    /// NEX-372: when GitHub cut one list, my last word is never taken
    /// from before the oldest word held of that list: a word not read
    /// may have asked me after it. My review at 1, then the comments
    /// from 10 on (two older ones not read): "no" would be a guess.
    #[test]
    fn a_cut_list_never_reaches_back_past_its_oldest_word() {
        use crate::cache::{Conversation, ReviewWord, ReviewWords};
        let mine = ReviewWord {
            author_login: Some(ME.into()),
            author_kind: AuthorKind::User,
            state: "COMMENTED".into(),
            body: String::new(),
            submitted_at_ms: 1,
            minimized: false,
        };
        let with = |comments: Vec<crate::cache::ConversationComment>, reviews: Vec<ReviewWord>| {
            Conversation {
                comments,
                total: 3,
                reviews: Some(ReviewWords {
                    total: reviews.len() as u64,
                    reviews,
                }),
            }
        };
        let c = with(vec![comment("lena", 10, "thanks")], vec![mine.clone()]);
        assert_eq!(of_conversation(&c, ME), AskState::NotKnown);
        // Whole, the same words say "no".
        let whole = Conversation { total: 1, ..c };
        assert_eq!(of_conversation(&whole, ME), AskState::No);
        // A word held that asks me asks me; my word after it answers.
        let c = with(vec![comment("lena", 10, "@torben?")], vec![mine.clone()]);
        assert!(matches!(of_conversation(&c, ME), AskState::Asked(_)));
        let late = ReviewWord {
            submitted_at_ms: 12,
            ..mine
        };
        let c = with(vec![comment("lena", 10, "@torben?")], vec![late]);
        assert_eq!(of_conversation(&c, ME), AskState::No);
    }

    /// NEX-372 (review of #619): GitHub lists reviews by when they were
    /// started. A review started first but pending until 20 does not move
    /// the boundary past one sent at 12: lena asked me at 13 and my word
    /// at 15 answered her; the reviews from 12 on are all held.
    #[test]
    fn the_reviews_boundary_is_their_earliest_send_time() {
        use crate::cache::{Conversation, ReviewWord, ReviewWords};
        let review = |who: &str, at: i64, body: &str| ReviewWord {
            author_login: Some(who.into()),
            author_kind: AuthorKind::User,
            state: "COMMENTED".into(),
            body: body.into(),
            submitted_at_ms: at,
            minimized: false,
        };
        let c = Conversation {
            comments: vec![comment(ME, 15, "Fixed.")],
            total: 1,
            reviews: Some(ReviewWords {
                // Started first, sent last; then one sent at 12.
                reviews: vec![
                    review("max", 20, "LGTM"),
                    review("lena", 13, "@torben why?"),
                    review("ann", 12, "ok"),
                ],
                total: 60,
            }),
        };
        assert_eq!(of_conversation(&c, ME), AskState::No);
    }
}
