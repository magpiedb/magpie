//! Masking of private data at write time (ANU-46, D77).
//!
//! A policy is a list of rules (a built-in rule or a regex of the caller, each with a replacement text) and a list
//! of attribute paths whose values are removed whole. `Store::write`, `Store::upsert` and `Store::write_scores`
//! apply it BEFORE the write log record is made, so the log, both indexes, the trace summaries, the previews and
//! the exports only ever hold masked text. A replay of the log never masks again: the records are masked already.
//! One more way into the index never masks: `Store::replay` (`pub(crate)`; only the rebuild of an upgrade in place
//! calls it, `store/upgrade.rs`). It takes spans and scores OUT OF A STORE, where their text is masked, and writes
//! them as they are into the new generation of the same store (docs/DESIGN-UPGRADE.md B11).
//! Off by default (`Options::mask: None`): the write path then does not come here at all.
//!
//! What is masked: `input`, `output`, `error`, every string value in `attributes` and in `events` (all depths),
//! and of a score its `label` and its `comment`. What is NOT masked: ids (trace, span, parent, session, user),
//! the span name, kind, model, service, environment, tags, attribute keys, numbers, and of a score its name,
//! source, author id and eval id.
//!
//! How: the matches of all rules are found on the ORIGINAL text. Where two matches overlap, the one that starts
//! first wins, then the longer one, then the rule that is first in the policy. The text is then written once, with
//! each winning match replaced. A text that holds JSON is masked as text (no parse): a value that is written with
//! a JSON escape inside it (`bob\u0040example.com`) is not found.
//!
//! The built-in rules are regexes written for this file, each with a check in code. They are narrow on purpose,
//! and they do not find names of people (a regex cannot). The reference copy of the built-in rules is the test
//! table at the end of this file and `crates/core/tests/mask.rs`.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use regex::{Regex, RegexSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Error, Result, Score, Span};

/// What to mask. JSON: `{"rules": [{"builtin": "email"}, {"name": "ticket", "pattern": "TCK-[0-9]{6}", "replace":
/// "[TICKET]"}], "dropAttributes": ["user.address"]}`. Unknown fields are refused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaskPolicy {
    /// In this order: where two matches start at the same place and are equally long, the first rule wins.
    #[serde(default, deserialize_with = "crate::null_default")]
    pub rules: Vec<MaskRule>,
    /// Attribute paths whose values are removed whole, whatever they hold. A dot is a path step, as in an
    /// attribute filter: `user.email` names the flat key `"user.email"` and the nested `{"user": {"email": ..}}`.
    /// A path names everything below it too.
    #[serde(default, deserialize_with = "crate::null_default")]
    pub drop_attributes: Vec<String>,
}

/// One rule: `builtin` or `pattern`, never both.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaskRule {
    /// The name in the counts and in the default replacement. Needed with `pattern`; a built-in rule without a
    /// name has the name of the built-in. No two rules of a policy have one name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `email`, `credit_card`, `ipv4`, `phone` or `secret`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<String>,
    /// A regex (the syntax of the Rust `regex` crate: no look-around, no back-references). Every match is masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// The text that goes in the place of a match, as it is (no `$1`). Not empty. Default: the name in upper case
    /// in square brackets (`[EMAIL]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace: Option<String>,
}

impl MaskRule {
    pub fn builtin(id: &str) -> MaskRule {
        MaskRule { builtin: Some(id.into()), ..Default::default() }
    }

    pub fn pattern(name: &str, pattern: &str) -> MaskRule {
        MaskRule { name: Some(name.into()), pattern: Some(pattern.into()), ..Default::default() }
    }
}

/// How much was masked since the store opened (or since the `Mask` was made). Counts only: no value is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskCounts {
    /// One row per rule, in the order of the policy.
    pub rules: Vec<MaskRuleCount>,
    /// Attribute values that `dropAttributes` removed.
    pub dropped_attributes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskRuleCount {
    pub name: String,
    /// Matches of this rule that were replaced.
    pub masked: u64,
}

/// A check on a match that a regex cannot make: `(text, start, end)` of the match -> keep it.
type Check = fn(&str, usize, usize) -> bool;

struct Rule {
    name: String,
    re: Regex,
    /// A built-in rule: the match is the capture group that took part (the whole match also holds the character
    /// before it). A pattern of the caller: the whole match.
    builtin: bool,
    check: Option<Check>,
    replace: String,
}

/// A compiled policy. `Store::open` makes one from `Options::mask`; `magpie-server mask-test` uses one alone.
pub struct Mask {
    rules: Vec<Rule>,
    /// All rules as one automaton: one pass over a text says which rules have a match in it at all. Most texts
    /// have none, and then no rule runs (F55: with 10 rules a load cost up to 72% more without it). None: the set
    /// was too large to compile; every rule then runs on every text.
    set: Option<RegexSet>,
    drop: Vec<String>,
    /// Per rule; the last one counts the dropped attribute values.
    counts: Vec<AtomicU64>,
}

impl std::fmt::Debug for Mask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mask({} rules, {} dropped paths)", self.rules.len(), self.drop.len())
    }
}

/// What comes before a built-in match: the start of the text, a character that is not an ASCII letter, digit or
/// `_`, or a JSON escape (`\n` in text that holds JSON: its `n` is not a letter of the text). The escapes are
/// first: of two ways to match at one place, the regex takes the first.
const BEFORE: &str = r"(?:\\u[0-9A-Fa-f]{4}|\\[nrtbf]|^|[^A-Za-z0-9_])";

const OCTET: &str = "(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])";

/// The built-in rules: the regex of the match itself, and its check.
fn builtin(id: &str) -> Option<(String, Option<Check>)> {
    Some(match id {
        // ASCII addresses only. The domain has a dot and ends with letters.
        "email" => (r"[A-Za-z0-9_][A-Za-z0-9._%+-]*@(?:[A-Za-z0-9-]+\.)+[A-Za-z]{2,}".into(), None),
        // 16 digits in four groups of four, 14 or 15 digits as 4-6-4 or 4-6-5, or 13 to 19 digits in one run. One
        // kind of separator (space or dash). The check: the first digit, Luhn, and what is next to the match.
        "credit_card" => (
            "[0-9]{4}(?: [0-9]{4}){3}|[0-9]{4}(?:-[0-9]{4}){3}|[0-9]{4} [0-9]{6} [0-9]{4,5}|[0-9]{4}-[0-9]{6}-[0-9]{4,5}|[0-9]{13,19}".into(),
            Some(card as Check),
        ),
        "ipv4" => (format!(r"(?:{OCTET}\.){{3}}{OCTET}(?-u:\b)"), Some(ipv4 as Check)),
        // Narrow on purpose: `+`, then 8 to 15 digits, with at most two of space, dot, dash and brackets between
        // two digits. A number with no `+` is not found.
        "phone" => (r"\+[0-9](?:[ .()-]{0,2}[0-9]){7,14}".into(), Some(phone as Check)),
        // Key shapes that say what they are. In this order: OpenAI and other `sk-` keys, Stripe live keys, AWS
        // access key ids, GitHub tokens, Slack tokens, Google API keys, JWTs, `Bearer <token>`. `sk-` and `Bearer`
        // are also in plain words: what follows them must hold a digit, as a random key does (and the check
        // wants 20 and 16 characters).
        "secret" => (
            [
                r"sk-[A-Za-z_-]*[0-9][A-Za-z0-9_-]*",
                r"(?:sk|rk)_live_[A-Za-z0-9]{16,}",
                r"(?:AKIA|ASIA)[A-Z0-9]{16}(?-u:\b)",
                r"gh[pousr]_[A-Za-z0-9]{36,}",
                r"github_pat_[A-Za-z0-9_]{22,}",
                r"xox[abeprs]-[A-Za-z0-9-]{10,}",
                r"AIza[A-Za-z0-9_-]{35}",
                r"eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*",
                r"(?i:bearer)[ \t]+[A-Za-z._~+/-]*[0-9][A-Za-z0-9._~+/-]*=*",
            ]
            .join("|"),
            Some(secret as Check),
        ),
        _ => return None,
    })
}

const BUILTINS: &str = "email, credit_card, ipv4, phone, secret";

/// A card number: starts with 2 to 6 (the big card networks), passes the Luhn check, and is not a part of a
/// longer number or id.
fn card(text: &str, start: usize, end: usize) -> bool {
    let b = text.as_bytes();
    // `0.4111111111111111` (a fraction) and `-4111..` (the end of an id): not a card.
    if start > 0 && matches!(b[start - 1], b'.' | b'-') {
        return false;
    }
    let after = |i: usize| b.get(end + i).copied();
    let next_is = |f: fn(&u8) -> bool| after(1).is_some_and(|c| f(&c));
    match after(0) {
        Some(c) if c.is_ascii_alphanumeric() || c == b'_' => return false,
        // `...1111-ab12`: a part of an id (a UUID). `...1111.5`: a number with a fraction.
        Some(b'-') if next_is(u8::is_ascii_alphanumeric) => return false,
        Some(b'.') if next_is(u8::is_ascii_digit) => return false,
        _ => {}
    }
    let digits: Vec<u32> = b[start..end].iter().filter(|c| c.is_ascii_digit()).map(|c| (c - b'0') as u32).collect();
    (2..=6).contains(&digits[0]) && luhn(&digits)
}

fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits.iter().rev().enumerate().map(|(i, &d)| if i % 2 == 1 { (d * 2) % 10 + d / 5 } else { d }).sum();
    sum % 10 == 0
}

/// Four numbers, not five: `1.2.3.4.5` and `.1.2.3.4` are not addresses.
fn ipv4(text: &str, start: usize, end: usize) -> bool {
    let b = text.as_bytes();
    !(start > 0 && b[start - 1] == b'.') && !(b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit))
}

/// At most 15 digits: a longer run of digits is not a phone number.
fn phone(text: &str, _start: usize, end: usize) -> bool {
    !text.as_bytes().get(end).is_some_and(u8::is_ascii_digit)
}

/// The shortest `sk-` key and the shortest token after `Bearer` (the regex has no place for these two counts).
fn secret(text: &str, start: usize, end: usize) -> bool {
    let m = &text[start..end];
    match m.get(..6) {
        Some(p) if p.eq_ignore_ascii_case("bearer") => m[6..].trim_start_matches([' ', '\t']).len() >= 16,
        _ if m.starts_with("sk-") => m.len() >= 23,
        _ => true,
    }
}

/// A PEM private key block, with real line ends or with the `\n` of JSON text. The end line can be missing: the
/// match then goes on while the text looks like the key (letters, digits, `+/=`, white space). It needs no
/// boundary before it.
const PEM: &str = r"-----BEGIN [A-Z ]{0,40}PRIVATE KEY-----(?:[A-Za-z0-9+/= \t\r\n]|\\[nr])*(?:-----END [A-Z ]{0,40}PRIVATE KEY-----)?";

fn invalid(m: String) -> Error {
    Error::InvalidMask(m)
}

impl Mask {
    /// Compiles a policy, or says which rule is wrong.
    pub fn new(policy: &MaskPolicy) -> Result<Mask> {
        let mut rules = Vec::new();
        let mut names = HashSet::new();
        for (i, r) in policy.rules.iter().enumerate() {
            let name = r.name.clone().or_else(|| r.builtin.clone()).unwrap_or_default();
            let bad = |m: String| invalid(format!("rule {} ({name:?}): {m}", i + 1));
            if name.is_empty() {
                return Err(bad("a rule with a pattern needs a name".into()));
            }
            if !names.insert(name.clone()) {
                return Err(bad("two rules have this name".into()));
            }
            let (re, is_builtin, check) = match (&r.builtin, &r.pattern) {
                (Some(id), None) => {
                    let (re, check) = builtin(id).ok_or_else(|| bad(format!("no built-in rule {id:?}: the built-in rules are {BUILTINS}")))?;
                    let pem = if id == "secret" { format!("|({PEM})") } else { String::new() };
                    (Regex::new(&format!("{BEFORE}({re}){pem}")).expect("built-in rule"), true, check)
                }
                (None, Some(p)) => {
                    let re = Regex::new(p).map_err(|e| bad(format!("pattern: {e}")))?;
                    if re.is_match("") {
                        return Err(bad("the pattern matches the empty text".into()));
                    }
                    (re, false, None)
                }
                _ => return Err(bad("give one of builtin and pattern".into())),
            };
            let replace = r.replace.clone().unwrap_or_else(|| format!("[{}]", name.to_uppercase()));
            if replace.is_empty() {
                return Err(bad("replace must not be empty".into()));
            }
            rules.push(Rule { name, re, builtin: is_builtin, check, replace });
        }
        if let Some(p) = policy.drop_attributes.iter().find(|p| p.is_empty() || p.split('.').any(str::is_empty)) {
            return Err(invalid(format!("dropAttributes: {p:?} is not an attribute path")));
        }
        let counts = (0..=rules.len()).map(|_| AtomicU64::new(0)).collect();
        let set = RegexSet::new(rules.iter().map(|r| r.re.as_str())).ok();
        Ok(Mask { rules, set, drop: policy.drop_attributes.clone(), counts })
    }

    /// The masked text. Counts what it masks.
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut tally = self.tally();
        let out = self.masked(text, &mut tally);
        self.count(&tally);
        out.map_or(Cow::Borrowed(text), Cow::Owned)
    }

    pub fn counts(&self) -> MaskCounts {
        MaskCounts {
            rules: self.rules.iter().zip(&self.counts).map(|(r, n)| MaskRuleCount { name: r.name.clone(), masked: n.load(Relaxed) }).collect(),
            dropped_attributes: self.counts[self.rules.len()].load(Relaxed),
        }
    }

    /// Counts of one write, added to the store's counts when the write is accepted (`count`).
    pub(crate) fn tally(&self) -> Vec<u64> {
        vec![0; self.counts.len()]
    }

    pub(crate) fn count(&self, tally: &[u64]) {
        for (n, t) in self.counts.iter().zip(tally) {
            if *t > 0 {
                n.fetch_add(*t, Relaxed);
            }
        }
    }

    /// The matches of one rule, each as `(start, end)`: not empty, and none overlaps another.
    fn matches(rule: &Rule, text: &str, mut each: impl FnMut(usize, usize)) {
        let mut at = 0;
        while at <= text.len() {
            let found = match rule.builtin {
                false => rule.re.find_at(text, at),
                true => rule.re.captures_at(text, at).and_then(|c| c.iter().skip(1).flatten().next()),
            };
            let Some(m) = found else { break };
            let (start, end) = (m.start(), m.end());
            if end > start && rule.check.is_none_or(|ok| ok(text, start, end)) {
                each(start, end);
                at = end;
            } else {
                // Not a match after all: the next one can start inside it. A check refuses only matches of a
                // bounded length (a card, an address, a phone number, a short key), so the search stays a
                // bounded number of steps per character.
                at = start + text[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }

    /// None: nothing to mask.
    fn masked(&self, text: &str, tally: &mut [u64]) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        // One pass with the set first: only the rules that have a match somewhere in the text then run.
        let hit = self.set.as_ref().map(|set| set.matches(text));
        if hit.as_ref().is_some_and(|h| !h.matched_any()) {
            return None;
        }
        let mut found: Vec<(usize, usize, usize)> = Vec::new();
        for (i, rule) in self.rules.iter().enumerate() {
            if hit.as_ref().is_none_or(|h| h.matched(i)) {
                Mask::matches(rule, text, |start, end| found.push((start, end, i)));
            }
        }
        if found.is_empty() {
            return None;
        }
        // All matches are positions in the ORIGINAL text. Earliest start, then longest, then the first rule.
        found.sort_unstable_by_key(|&(start, end, rule)| (start, std::cmp::Reverse(end), rule));
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for (start, end, rule) in found {
            if start < done {
                continue; // overlaps a match that won
            }
            out.push_str(&text[done..start]);
            out.push_str(&self.rules[rule].replace);
            tally[rule] += 1;
            done = end;
        }
        out.push_str(&text[done..]);
        Some(out)
    }

    fn string(&self, s: &mut String, tally: &mut [u64]) {
        if let Some(m) = self.masked(s, tally) {
            *s = m;
        }
    }

    /// Every string value, at every depth. Keys stay.
    fn json(&self, v: &mut Value, tally: &mut [u64]) {
        match v {
            Value::String(s) => self.string(s, tally),
            Value::Array(a) => a.iter_mut().for_each(|x| self.json(x, tally)),
            Value::Object(o) => o.values_mut().for_each(|x| self.json(x, tally)),
            _ => {}
        }
    }

    pub(crate) fn span(&self, s: &mut Span, tally: &mut [u64]) {
        if let Some(a) = &mut s.attributes {
            let dropped = tally.len() - 1;
            for path in &self.drop {
                tally[dropped] += drop_path(a, path);
            }
            self.json(a, tally);
        }
        self.string(&mut s.input, tally);
        self.string(&mut s.output, tally);
        if let Some(e) = &mut s.error {
            self.string(e, tally);
        }
        if let Some(e) = &mut s.events {
            self.json(e, tally);
        }
    }

    pub(crate) fn score(&self, s: &mut Score, tally: &mut [u64]) {
        for v in [&mut s.label, &mut s.comment].into_iter().flatten() {
            self.string(v, tally);
        }
    }
}

/// Removes the values at `path` and returns how many went. A key can hold several steps of the path
/// (`"user.email"`), and a list on the way is passed through, as the index does with attribute paths.
fn drop_path(v: &mut Value, path: &str) -> u64 {
    match v {
        Value::Array(a) => a.iter_mut().map(|x| drop_path(x, path)).sum(),
        Value::Object(o) => {
            let mut n = 0;
            o.retain(|key, _| {
                let below = key.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
                n += below as u64;
                !below
            });
            for (key, child) in o.iter_mut() {
                if let Some(rest) = path.strip_prefix(key.as_str()).and_then(|r| r.strip_prefix('.')) {
                    n += drop_path(child, rest);
                }
            }
            n
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(rules: &[&str]) -> Mask {
        Mask::new(&MaskPolicy { rules: rules.iter().map(|r| MaskRule::builtin(r)).collect(), ..Default::default() }).unwrap()
    }

    /// The reference table of the built-in rules: `(rule, text, masked text)`. A text that must not change is
    /// there with itself.
    const TABLE: &[(&str, &str, &str)] = &[
        // email
        ("email", "mail bob.smith+tag@mail.example.co.uk now", "mail [EMAIL] now"),
        ("email", "a_b@x.io", "[EMAIL]"),
        ("email", "first@x.io and last@y.org", "[EMAIL] and [EMAIL]"),
        ("email", "end of a sentence: bob@example.com.", "end of a sentence: [EMAIL]."),
        ("email", "<bob@example.com>,\"eve@example.com\"", "<[EMAIL]>,\"[EMAIL]\""),
        ("email", "メールはbob@example.comです", "メールは[EMAIL]です"),
        ("email", "é bob@example.com ü", "é [EMAIL] ü"),
        ("email", r#"{"text":"Hello\nbob@example.com\tnext"}"#, r#"{"text":"Hello\n[EMAIL]\tnext"}"#),
        ("email", r"line\u000abob@example.com", r"line\u000a[EMAIL]"),
        ("email", "bob@localhost", "bob@localhost"),
        ("email", "a @ b.com, @handle, user@, 5@7", "a @ b.com, @handle, user@, 5@7"),
        ("email", "logo@2x.png", "[EMAIL]"), // a file name of this shape is masked too
        // credit_card (4111 1111 1111 1111, 5500 0000 0000 0004, 3782 822463 10005 and 4222222222222 pass Luhn)
        ("credit_card", "4111111111111111", "[CREDIT_CARD]"),
        ("credit_card", "card 4111 1111 1111 1111 ok", "card [CREDIT_CARD] ok"),
        ("credit_card", "card 5500-0000-0000-0004.", "card [CREDIT_CARD]."),
        ("credit_card", "amex 3782 822463 10005, visa 4222222222222", "amex [CREDIT_CARD], visa [CREDIT_CARD]"),
        ("credit_card", "カード4111111111111111です", "カード[CREDIT_CARD]です"),
        ("credit_card", "paid 12 4111 1111 1111 1111 12/27", "paid 12 [CREDIT_CARD] 12/27"),
        ("credit_card", r"pan:\n4111111111111111\n", r"pan:\n[CREDIT_CARD]\n"),
        ("credit_card", "4111111111111112", "4111111111111112"), // Luhn fails
        ("credit_card", "order 4111 1111 1111 1112", "order 4111 1111 1111 1112"),
        ("credit_card", "order number 9000000000000001", "order number 9000000000000001"), // Luhn passes, starts with 9
        ("credit_card", "at 1700000000004 ms", "at 1700000000004 ms"), // Luhn passes, starts with 1: a time
        // a UUID with a part that passes Luhn, at each place a card shape fits
        ("credit_card", "id 41111111-1111-1111-a111-000000000000", "id 41111111-1111-1111-a111-000000000000"),
        ("credit_card", "id abcd4111-1111-1111-1111-abcdefabcdef", "id abcd4111-1111-1111-1111-abcdefabcdef"),
        ("credit_card", "id abcdefab-4111-1111-1111-1111abcdefab", "id abcdefab-4111-1111-1111-1111abcdefab"),
        ("credit_card", "id 12345678-4111-1111-1111-1111 x", "id 12345678-4111-1111-1111-1111 x"),
        ("credit_card", "4111-1111-1111-1111-abcdefabcdef and 4111111111111111.5", "4111-1111-1111-1111-abcdefabcdef and 4111111111111111.5"),
        ("credit_card", "p=0.4111111111111111", "p=0.4111111111111111"),
        ("credit_card", "x4111111111111111 4111111111111111x 41111111111111110000", "x4111111111111111 4111111111111111x 41111111111111110000"),
        ("credit_card", "4111 1111-1111 1111", "4111 1111-1111 1111"), // two kinds of separator
        // ipv4
        ("ipv4", "10.0.0.1", "[IPV4]"),
        ("ipv4", "from 192.168.1.254 to 8.8.8.8.", "from [IPV4] to [IPV4]."),
        ("ipv4", "http://172.16.0.9:8080/x", "http://[IPV4]:8080/x"),
        ("ipv4", "サーバー10.0.0.1です", "サーバー[IPV4]です"),
        ("ipv4", r"hosts:\n10.0.0.1\n10.0.0.2", r"hosts:\n[IPV4]\n[IPV4]"),
        ("ipv4", "version 1.2.3.4567", "version 1.2.3.4567"),
        ("ipv4", "256.1.1.1 and 1.2.3 and 1.2.3.4.5", "256.1.1.1 and 1.2.3 and 1.2.3.4.5"),
        ("ipv4", "v1.2.3.4 x10.0.0.1 10.0.0.1x", "v1.2.3.4 x10.0.0.1 10.0.0.1x"),
        ("ipv4", "01.2.3.4", "01.2.3.4"),
        // phone
        ("phone", "+14155552671", "[PHONE]"),
        ("phone", "call +1 (415) 555-2671 or +44 20 7946 0958.", "call [PHONE] or [PHONE]."),
        ("phone", "電話+81-3-1234-5678まで", "電話[PHONE]まで"),
        ("phone", "+49.30.1234567", "[PHONE]"),
        ("phone", "415 555 2671 has no plus", "415 555 2671 has no plus"),
        ("phone", "+1234567 is short, a+14155552671, 2+14155552671", "+1234567 is short, a+14155552671, 2+14155552671"),
        ("phone", "+1234567890123456", "+1234567890123456"), // 16 digits
        ("phone", "x = 1 + 12345678", "x = 1 + 12345678"),
        // secret
        ("secret", "key sk-abcDEF123456ghiJKL7890mnop end", "key [SECRET] end"),
        ("secret", "sk-proj-Ab1_cd2-Ef3gh4Ij5kl6Mn7op8", "[SECRET]"),
        ("secret", "sk_live_4eC39HqLyjWDarjtT1zdp7dc rk_live_4eC39HqLyjWDarjtT1zdp7dc", "[SECRET] [SECRET]"),
        ("secret", "aws AKIAIOSFODNN7EXAMPLE.", "aws [SECRET]."),
        ("secret", "ghp_abcdefghijklmnopqrstuvwxyz0123456789 github_pat_11ABCDEFG0abcdefghij_klmnop", "[SECRET] [SECRET]"),
        ("secret", "xoxb-123456789012-abcdefABCDEF", "[SECRET]"),
        ("secret", "AIzaSyA-abcdefghijklmnopqrstuvwxyz01234", "[SECRET]"),
        ("secret", "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.abc-DEF_123 x", "jwt [SECRET] x"),
        ("secret", "Authorization: Bearer abcdef0123456789abcdef", "Authorization: [SECRET]"),
        ("secret", "authorization: bearer   Zm9vYmFyMTIzNDU2Nzg5MA==", "authorization: [SECRET]"),
        ("secret", "鍵sk-abcDEF123456ghiJKL7890mnopです", "鍵[SECRET]です"),
        ("secret", r"env:\nAKIAIOSFODNN7EXAMPLE\nnext", r"env:\n[SECRET]\nnext"),
        ("secret", "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIEow+/AB12\nxyz=\n-----END RSA PRIVATE KEY-----\nb", "a\n[SECRET]\nb"),
        ("secret", r"-----BEGIN PRIVATE KEY-----\nMIIEvQ12\n-----END PRIVATE KEY-----\n", r"[SECRET]\n"),
        ("secret", "x-----BEGIN EC PRIVATE KEY-----\nMHcCAQEE and no end line. Next", "x[SECRET]. Next"),
        ("secret", "task-management-system-design-doc", "task-management-system-design-doc"),
        ("secret", "sk-learn-based-classification-model", "sk-learn-based-classification-model"),
        ("secret", "desk-sk-abcDEF123456ghiJKL7890mnop", "desk-[SECRET]"),
        ("secret", "Bearer short-token-1 and sk-learn-0-based-x", "Bearer short-token-1 and sk-learn-0-based-x"),
        ("secret", "sk-short1 AKIA1234 ghp_short xoxb-1 eyJhbGciOiJIUzI1NiJ9", "sk-short1 AKIA1234 ghp_short xoxb-1 eyJhbGciOiJIUzI1NiJ9"),
        ("secret", "XAKIAIOSFODNN7EXAMPLE AKIAIOSFODNN7EXAMPLEX", "XAKIAIOSFODNN7EXAMPLE AKIAIOSFODNN7EXAMPLEX"),
        ("secret", "Bearer token-based-authentication is used", "Bearer token-based-authentication is used"),
        ("secret", "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----", "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----"),
        ("secret", "pk_live_4eC39HqLyjWDarjtT1zdp7dc", "pk_live_4eC39HqLyjWDarjtT1zdp7dc"), // a key that is public
    ];

    #[test]
    fn builtin_rules() {
        for &(rule, text, want) in TABLE {
            let m = mask(&[rule]);
            assert_eq!(m.text(text), want, "{rule}: {text:?}");
            // A match at the start and at the end of the text, and the count of what was replaced.
            let token = format!("[{}]", rule.to_uppercase());
            assert_eq!(m.counts().rules[0].masked as usize, want.matches(&token).count(), "{rule}: count for {text:?}");
        }
    }

    #[test]
    fn luhn_check() {
        assert!(luhn(&[4, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]));
        assert!(!luhn(&[4, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2]));
        assert!(luhn(&[7, 9, 9, 2, 7, 3, 9, 8, 7, 1, 3])); // the textbook number
    }

    /// Where two rules match the same text: earliest start, then longest, then the first rule; all on the
    /// original text.
    #[test]
    fn overlaps() {
        let policy = |rules: Vec<MaskRule>| Mask::new(&MaskPolicy { rules, ..Default::default() }).unwrap();
        let rule = |name: &str, pattern: &str, replace: &str| MaskRule { replace: Some(replace.into()), ..MaskRule::pattern(name, pattern) };
        // Earliest start wins, also against a longer match and against rule order.
        let m = policy(vec![rule("late", "cdefgh", "<L>"), rule("early", "abcd", "<E>")]);
        assert_eq!(m.text("abcdefgh"), "<E>efgh");
        // Same start: the longer one.
        let m = policy(vec![rule("short", "abc", "<S>"), rule("long", "abcdef", "<G>")]);
        assert_eq!(m.text("abcdefgh"), "<G>gh");
        // Same start, same length: the first rule.
        let m = policy(vec![rule("one", "ab[a-z]", "<1>"), rule("two", "a[a-z]c", "<2>")]);
        assert_eq!(m.text("abc abc"), "<1> <1>");
        assert_eq!(m.counts().rules.iter().map(|r| r.masked).collect::<Vec<_>>(), [2, 0]);
        // On the original text: the replacement of one rule is never matched by another rule (here `X` is the
        // replacement of the first and the pattern of the second), and a text that only the replacement makes
        // (`a` + `b` around a removed `-`) is not matched either.
        let m = policy(vec![rule("first", "secret", "X"), rule("second", "X", "<wrong>")]);
        assert_eq!(m.text("a secret, an X"), "a X, an <wrong>");
        let m = policy(vec![rule("dash", "--", "_"), rule("joined", "a_b", "<wrong>")]);
        assert_eq!(m.text("a--b"), "a_b");
        // A match of a later rule that an earlier match covers in part is dropped whole, and the text after the
        // winner is still masked.
        let m = policy(vec![rule("mid", "cde", "<M>"), rule("head", "abc", "<H>"), rule("tail", "fg", "<T>")]);
        assert_eq!(m.text("abcdefg"), "<H>de<T>");
        // Two built-in rules. A key that is the name part of an address: same start, the address is longer.
        let m = mask(&["secret", "email", "ipv4"]);
        assert_eq!(m.text("sk-abcDEF123456ghiJKL7890mnop@example.com from 10.0.0.1"), "[EMAIL] from [IPV4]");
        // An address inside a token: the token starts first.
        assert_eq!(m.text("Bearer 10.0.0.1.abcdef0123456789 x"), "[SECRET] x");
        assert_eq!(m.text("bob@10.0.0.1 x"), "bob@[IPV4] x");
        assert_eq!(m.counts().rules.iter().map(|r| r.masked).collect::<Vec<_>>(), [1, 1, 2]);
    }

    #[test]
    fn start_and_end_of_the_text() {
        let m = mask(&["email", "credit_card", "ipv4", "phone", "secret"]);
        for (text, want) in [
            ("bob@example.com", "[EMAIL]"),
            ("bob@example.com then 4111111111111111", "[EMAIL] then [CREDIT_CARD]"),
            ("10.0.0.1 then +14155552671", "[IPV4] then [PHONE]"),
            ("AKIAIOSFODNN7EXAMPLE then bob@example.com", "[SECRET] then [EMAIL]"),
            ("+14155552671 then AKIAIOSFODNN7EXAMPLE", "[PHONE] then [SECRET]"),
            ("4111111111111111 then 10.0.0.1", "[CREDIT_CARD] then [IPV4]"),
        ] {
            assert_eq!(m.text(text), want);
        }
        assert!(matches!(m.text("nothing here"), Cow::Borrowed(_)));
        assert_eq!(m.text(""), "");
    }

    /// A value that a JSON escape hides is not found. This is a limit, stated in the docs.
    #[test]
    fn a_json_escape_inside_a_value_hides_it() {
        let m = mask(&["email"]);
        assert_eq!(m.text(r#"{"to":"bob\u0040example.com"}"#), r#"{"to":"bob\u0040example.com"}"#);
        assert_eq!(m.counts().rules[0].masked, 0);
    }

    #[test]
    fn invalid_policies() {
        let err = |p: MaskPolicy| Mask::new(&p).unwrap_err().to_string();
        let rules = |rules: Vec<MaskRule>| MaskPolicy { rules, ..Default::default() };
        assert!(err(rules(vec![MaskRule::builtin("names")])).contains("no built-in rule \"names\""));
        assert!(err(rules(vec![MaskRule::pattern("x", "(")])).contains("rule 1 (\"x\"): pattern"));
        assert!(err(rules(vec![MaskRule::pattern("x", "a*")])).contains("empty text"));
        assert!(err(rules(vec![MaskRule { pattern: Some("a".into()), ..Default::default() }])).contains("needs a name"));
        assert!(err(rules(vec![MaskRule { name: Some("x".into()), ..Default::default() }])).contains("one of builtin and pattern"));
        assert!(err(rules(vec![MaskRule { pattern: Some("a".into()), ..MaskRule::builtin("email") }])).contains("one of builtin and pattern"));
        assert!(err(rules(vec![MaskRule::builtin("email"), MaskRule::pattern("email", "a")])).contains("two rules have this name"));
        assert!(err(rules(vec![MaskRule { replace: Some(String::new()), ..MaskRule::builtin("email") }])).contains("replace must not be empty"));
        assert!(err(MaskPolicy { drop_attributes: vec!["a..b".into()], ..Default::default() }).contains("not an attribute path"));
        assert!(serde_json::from_str::<MaskPolicy>(r#"{"rules":[{"builtin":"email","replacement":"x"}]}"#).is_err(), "unknown field");
        // The JSON shape, with the defaults.
        let p: MaskPolicy = serde_json::from_str(r#"{"rules":[{"builtin":"email"},{"name":"ticket","pattern":"TCK-[0-9]{6}","replace":"<t>"}],"dropAttributes":["user.address"]}"#).unwrap();
        let m = Mask::new(&p).unwrap();
        assert_eq!(m.text("TCK-123456 of bob@example.com"), "<t> of [EMAIL]");
        assert_eq!(serde_json::to_string(&m.counts()).unwrap(), r#"{"rules":[{"name":"email","masked":1},{"name":"ticket","masked":1}],"droppedAttributes":0}"#);
    }

    #[test]
    fn dropped_attribute_paths() {
        let m = Mask::new(&MaskPolicy { drop_attributes: vec!["user.email".into(), "card".into()], ..Default::default() }).unwrap();
        let mut s = Span::new("t", "s", "k", 1);
        s.attributes = Some(serde_json::json!({
            "user.email": "flat", "user": {"email": "nested", "email.work": "below", "name": "stays"}, "user.emails": "other key",
            "card": {"number": 1, "holder": "x"}, "card.exp": "12/27", "cards": 2,
            "list": [{"card": 1, "keep": 2}], "users": [{"email": "not on the path"}],
        }));
        let mut tally = m.tally();
        m.span(&mut s, &mut tally);
        assert_eq!(
            s.attributes,
            Some(serde_json::json!({"user": {"name": "stays"}, "user.emails": "other key", "cards": 2, "list": [{"card": 1, "keep": 2}], "users": [{"email": "not on the path"}]}))
        );
        assert_eq!(tally, [5]);
        // A list on the path is passed through.
        let m = Mask::new(&MaskPolicy { drop_attributes: vec!["list.card".into()], ..Default::default() }).unwrap();
        let mut tally = m.tally();
        m.span(&mut s, &mut tally);
        assert_eq!(s.attributes.as_ref().unwrap()["list"], serde_json::json!([{"keep": 2}]));
        assert_eq!(tally, [1]);
    }
}
