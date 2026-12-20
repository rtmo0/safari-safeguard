//! Per-page engine for rules Safari cannot enforce natively: hides,
//! procedural cosmetics, `:style`/`:remove` actions, and scriptlets. Queried
//! by the Safe Guard extension's native handler for each frame.
//! Page exceptions (`$generichide` and the like), cosmetics and scriptlets
//! are all matched here, by the same host index; scriptlets are returned
//! as calls, because the extension must inject them as files (a script string
//! would be subject to the page's CSP). The lines come from `compile`, which
//! already dropped untrusted `trusted-*` scriptlets.

use crate::ast::{CosmeticBody, DomainList, DomainMatcher, ExceptionScope, NetworkAction, NetworkRule, ParsedLine, Party, Rule};
use regex_automata::{meta, util::syntax, Input, MatchKind, PatternSet};
use serde::Serialize;
use std::cmp::Ordering;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

pub struct Engine {
    scriptlets: Scriptlets,
    popups: Scriptlets,
    /// Page exceptions, as `page_exception` writes them.
    pages: Scriptlets,
    /// Popup and page call regexes, compiled when a URL first contains their
    /// literal. Each entry holds a single `meta::Cache` created for that regex
    /// instead of `regex`'s per-thread `Pool`, since `Engine` is `!Sync` and
    /// serialized by callers (#1242).
    popup_regexes: RefCell<FxHashMap<u32, Option<CachedRegex>>>,
    page_regexes: RefCell<FxHashMap<u32, Option<CachedRegex>>>,
}

struct CachedRegex {
    regex: meta::Regex,
    cache: meta::Cache,
}

impl CachedRegex {
    fn new(pattern: &str, case_insensitive: bool) -> Result<Self, meta::BuildError> {
        let regex = build_regex(pattern, case_insensitive)?;
        let cache = regex.create_cache();
        Ok(Self { regex, cache })
    }

    fn is_match(&mut self, haystack: &[u8]) -> bool {
        self.regex
            .search_half_with(&mut self.cache, &Input::new(haystack).earliest(true))
            .is_some()
    }
}

/// Cosmetic actions for one page URL.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PagePayload {
    /// Selectors to hide with `display: none !important`.
    pub hide: Vec<String>,
    /// Stylesheets that cannot be expressed as native hide actions.
    pub styles: Vec<String>,
    /// JSON-encoded procedural filters and actions.
    pub procedural: Vec<String>,
    /// Scriptlet calls, each `[name, args...]`, in rule order.
    pub scriptlets: Vec<Vec<String>>,
    /// True when a `$generichide` exception applies to the page.
    pub generichide: bool,
    /// Present only for a popup-target lookup on the opener URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popup_blocked: Option<bool>,
}

/// Scriptlet calls and the rules that select them, read in place. Loading an
/// engine copies these tables and decodes the generic rules' scopes once.
struct Scriptlets {
    /// Entry `i` is call `i`, its strings; keys are empty.
    calls: Table,
    /// Keyed by hostname or entity (`name.*`); `""` holds generic ones
    /// (cosmetic-filtering.js semantics). Values: call ids, each with the
    /// keys it is excluded from.
    rules: Table,
    /// Keyed like `rules`. Values: call ids plus one, or 0 for `#@#+js()`.
    exceptions: Table,
    /// The domain regexes' patterns, the keys `regexes` matches by index.
    patterns: Vec<String>,
    /// Compiled on the first lookup that needs it, so opening an engine that
    /// answers no regex domain compiles no DFAs.
    regexes: OnceLock<Option<meta::Regex>>,
    /// Single reusable match cache for `regexes`, avoiding per-thread pool growth.
    regex_cache: RefCell<Option<meta::Cache>>,
    // Global calls are consulted on every lookup; their scopes are indexed on
    // the first, so an engine that only answers pages never decodes popups'.
    generic_rules: OnceLock<GenericIndex>,
    /// Whether any key is `name>>`; a subframe lookup tries ancestor keys only then.
    ancestors: bool,
}

/// Inverted index for generic rules (`key == ""`) splitting unconditional rules
/// from conditional ones keyed by excluded host.
struct GenericIndex {
    unconditional_other: Box<[u32]>,
    unconditional_hides: Box<[u32]>,
    conditional: Box<[(u32, bool)]>,
    excluded_by_key: FxHashMap<String, Box<[u32]>>,
}

fn runtime_regex_config() -> meta::Config {
    // Intel Safari extensions crashed in hybrid::search::find_fwd during frame lookup.
    meta::Config::new()
        .utf8_empty(false)
        .hybrid(!cfg!(all(target_os = "macos", target_arch = "x86_64")))
}

fn build_regex(pattern: &str, case_insensitive: bool) -> Result<meta::Regex, meta::BuildError> {
    let build = |unicode: bool| {
        meta::Builder::new()
            .configure(runtime_regex_config())
            .syntax(
                syntax::Config::new()
                    .utf8(false)
                    .unicode(unicode)
                    .case_insensitive(case_insensitive),
            )
            .build(pattern)
    };
    build(false).or_else(|_| build(true))
}

impl Scriptlets {
    fn regexes(&self) -> Option<&meta::Regex> {
        // The patterns were validated when the engine was built.
        self.regexes
            .get_or_init(|| {
                let build = |unicode: bool| {
                    meta::Builder::new()
                        .configure(runtime_regex_config().match_kind(MatchKind::All))
                        .syntax(syntax::Config::new().utf8(false).unicode(unicode))
                        .build_many(&self.patterns)
                };
                build(false).or_else(|_| build(true)).ok()
            })
            .as_ref()
    }
}

/// Scriptlet rules as `Engine::build` collects them.
#[derive(Default)]
struct ScriptletRules {
    calls: Vec<Vec<String>>,
    index: FxHashMap<Vec<String>, u32>,
    rules: BTreeMap<String, Vec<(u32, Vec<String>)>>,
    exceptions: BTreeMap<String, Vec<Option<u32>>>,
    regexes: FxHashSet<String>,
}

impl ScriptletRules {
    /// A cosmetic or scriptlet filter. As uBO compiles them, its negated
    /// hostnames are exceptions there, which lift the call of every filter;
    /// an exception's negated hostnames are ignored (uBlock#3375).
    fn add_filter(&mut self, exception: bool, mut domains: DomainList, call: Vec<String>) {
        let exclude = std::mem::take(&mut domains.exclude);
        if !exception && !exclude.is_empty() {
            self.register(&exclude);
            if exclude.iter().any(|m| matches!(m, DomainMatcher::Regex(r) if !self.regexes.contains(r))) {
                return;
            }
            self.add(true, DomainList { include: exclude, exclude: Vec::new() }, call.clone());
        }
        self.add(exception, domains, call);
    }

    /// Makes `matchers`' regex domains host keys a lookup can produce.
    fn register<'a>(&mut self, matchers: impl IntoIterator<Item = &'a DomainMatcher>) {
        for matcher in matchers {
            if let DomainMatcher::Regex(pattern) = matcher {
                // Keep UTF-8 regex validation so a raw byte pattern cannot
                // break the RegexSet Unicode fallback if another pattern needs it.
                if !self.regexes.contains(pattern) && regex::Regex::new(pattern).is_ok() {
                    self.regexes.insert(pattern.clone());
                }
            }
        }
    }

    fn add(&mut self, exception: bool, domains: DomainList, call: Vec<String>) {
        self.register(domains.include.iter().chain(&domains.exclude));
        let id = (!call[0].is_empty()).then(|| {
            *self.index.entry(call.clone()).or_insert_with(|| {
                self.calls.push(call);
                self.calls.len() as u32 - 1
            })
        });
        let mut keys: Vec<String> = domains.include.iter().map(key).collect();
        if domains.include.is_empty() {
            keys.push(String::new());
        }
        // An exclusion is the host key it matches; an invalid regex one is
        // `""`, which every host has, so it never widens a rule.
        let exclude: Vec<String> = domains.exclude.iter().map(|m| match m {
            DomainMatcher::Regex(r) if !self.regexes.contains(r) => String::new(),
            m => key(m),
        }).collect();
        for k in keys {
            if exception {
                self.exceptions.entry(k).or_default().push(id);
            } else if let Some(id) = id {
                self.rules.entry(k).or_default().push((id, exclude.clone()));
            }
        }
    }

    fn finish(self) -> Scriptlets {
        let ancestors = self.rules.keys().chain(self.exceptions.keys()).any(|k| k.ends_with(">>"));
        let rules = Table::encode(self.rules.iter().map(|(k, rules)| {
            let mut value = Vec::new();
            put_varint(&mut value, rules.len());
            for (id, exclude) in rules {
                put_varint(&mut value, *id as usize);
                put_strs(&mut value, exclude);
            }
            (k.as_str(), value)
        }));
        Scriptlets {
            generic_rules: OnceLock::new(),
            ancestors,
            patterns: self.regexes.into_iter().collect(),
            regexes: OnceLock::new(),
            regex_cache: RefCell::new(None),
            calls: Table::encode(self.calls.iter().map(|call| {
                let mut value = Vec::new();
                put_strs(&mut value, call);
                ("", value)
            })),
            rules,
            exceptions: Table::encode(self.exceptions.iter().map(|(k, ids)| {
                let mut value = Vec::new();
                put_varint(&mut value, ids.len());
                for id in ids {
                    put_varint(&mut value, id.map_or(0, |id| id as usize + 1));
                }
                (k.as_str(), value)
            })),
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// A count, then each string's length and bytes.
fn put_strs(out: &mut Vec<u8>, strs: &[String]) {
    put_varint(out, strs.len());
    for s in strs {
        put_varint(out, s.len());
        out.extend(s.as_bytes());
    }
}

/// Reads what `put_varint` and `put_strs` wrote; `None` once malformed.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<usize> {
        let mut n = 0usize;
        for shift in (0..64).step_by(7) {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            n |= ((b & 0x7f) as usize).checked_shl(shift)?;
            if b < 0x80 { return Some(n); }
        }
        None
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.varint()?;
        let (s, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(s)
    }

    fn str(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.bytes()?).ok()
    }

    fn strs(&mut self) -> Option<Vec<&'a str>> {
        (0..self.varint()?).map(|_| self.str()).collect()
    }

    /// A count, then that many items read by `item`.
    fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        (0..self.varint()?).map(|_| item(self)).collect()
    }
}

/// The bytes an engine's tables are read from: built or copied in, or a
/// mapping of the engine file, which stays clean and out of the process's
/// footprint.
enum Blob {
    Owned(Vec<u8>),
    Mapped(memmap2::Mmap),
}

impl std::ops::Deref for Blob {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Blob::Owned(bytes) => bytes,
            Blob::Mapped(map) => map,
        }
    }
}

/// Read-only map from byte keys to byte values, in sorted key order.
/// Layout: u32 LE `n`, `n + 1` u32 LE entry ends, then the entries, each a
/// varint key length, the key, and the value. Lookups binary-search in place.
struct Table {
    blob: Arc<Blob>,
    range: Range<usize>,
}

impl Table {
    fn encode<'a>(entries: impl Iterator<Item = (&'a str, Vec<u8>)>) -> Self {
        let (mut ends, mut data) = (vec![0u32], Vec::new());
        for (key, value) in entries {
            put_varint(&mut data, key.len());
            data.extend(key.as_bytes());
            data.extend(value);
            ends.push(data.len() as u32);
        }
        let mut bytes = (ends.len() as u32 - 1).to_le_bytes().to_vec();
        for end in &ends {
            bytes.extend(end.to_le_bytes());
        }
        bytes.extend(data);
        Self { range: 0..bytes.len(), blob: Arc::new(Blob::Owned(bytes)) }
    }

    fn parse(blob: &Arc<Blob>, range: Range<usize>) -> Result<Self, String> {
        let bytes = &blob[range.clone()];
        let malformed = || "engine: malformed scriptlets".to_string();
        let word = |at: usize| {
            bytes
                .get(at..at + 4)
                .map(|w| u32::from_le_bytes(w.try_into().unwrap()) as usize)
        };
        let n = word(0).ok_or_else(malformed)?;
        let header = 4 + 4 * (n + 1);
        if bytes.len() < header {
            return Err(malformed());
        }
        let end = |i: usize| word(4 + 4 * i).expect("header checked");
        if end(0) != 0 || !(1..=n).all(|i| end(i - 1) <= end(i)) || header + end(n) != bytes.len() {
            return Err(malformed());
        }
        Ok(Self { blob: blob.clone(), range })
    }

    fn bytes(&self) -> &[u8] {
        &self.blob[self.range.clone()]
    }

    fn len(&self) -> usize {
        u32::from_le_bytes(self.bytes()[..4].try_into().unwrap()) as usize
    }

    fn entry(&self, i: usize) -> Reader<'_> {
        let bytes = self.bytes();
        let base = 4 + 4 * (self.len() + 1);
        let end = |i: usize| u32::from_le_bytes(bytes[4 + 4 * i..8 + 4 * i].try_into().unwrap()) as usize;
        Reader(&bytes[base + end(i)..base + end(i + 1)])
    }

    /// Entry `i`'s key, and a reader at its value.
    fn key_value(&self, i: usize) -> (&[u8], Reader<'_>) {
        let mut entry = self.entry(i);
        let key = entry.varint().and_then(|len| entry.0.split_at_checked(len));
        key.map_or((&[][..], Reader(&[])), |(key, value)| (key, Reader(value)))
    }

    /// A reader at the value for `key`.
    fn get(&self, key: &str) -> Option<Reader<'_>> {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (k, value) = self.key_value(mid);
            match k.cmp(key.as_bytes()) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return Some(value),
            }
        }
        None
    }

    /// Each rule for `key`: its call id and the keys it is excluded from.
    fn rules(&self, key: &str) -> Vec<(u32, Vec<&str>)> {
        self.get(key)
            .and_then(|mut r| r.list(|r| Some((r.varint()? as u32, r.strs()?))))
            .unwrap_or_default()
    }
}

impl Scriptlets {
    /// Call `id`'s name and arguments; empty when it does not decode.
    fn call(&self, id: u32) -> Vec<&str> {
        self.reader(id).strs().unwrap_or_default()
    }

    /// A reader at call `id`'s argument count.
    fn reader(&self, id: u32) -> Reader<'_> {
        let i = id as usize;
        if i < self.calls.len() { self.calls.key_value(i).1 } else { Reader(&[]) }
    }

    fn name(&self, id: u32) -> &str {
        let mut call = self.reader(id);
        call.varint().filter(|n| *n > 0).and_then(|_| call.str()).unwrap_or_default()
    }

    fn is_cosmetic(&self, id: u32) -> bool {
        matches!(self.name(id), "wbe:hide" | "wbe:css" | "wbe:procedural")
    }

    /// Appends `/regex/` keys for each regex domain `host` matches into `keys`.
    fn extend_regex_keys(&self, host: &str, keys: &mut Vec<String>) {
        if !self.patterns.is_empty() {
            if let Some(regexes) = self.regexes() {
                let mut patset = PatternSet::new(regexes.pattern_len());
                let mut slot = self.regex_cache.borrow_mut();
                let cache = slot.get_or_insert_with(|| regexes.create_cache());
                regexes.which_overlapping_matches_with(cache, &Input::new(host.as_bytes()), &mut patset);
                keys.extend(patset.iter().map(|i| format!("/{}/", self.patterns[i.as_usize()])));
            }
        }
    }

    fn build_generic_index(&self) -> GenericIndex {
        let mut unconditional_other = Vec::new();
        let mut unconditional_hides = Vec::new();
        let mut conditional = Vec::new();
        let mut excluded_by_key: FxHashMap<String, Vec<u32>> = FxHashMap::default();

        for (id, exclude) in self.rules.rules("") {
            if exclude.is_empty() {
                if self.name(id) == "wbe:hide" {
                    unconditional_hides.push(id);
                } else {
                    unconditional_other.push(id);
                }
            } else if !exclude.iter().any(|e| e.is_empty()) {
                let idx = conditional.len() as u32;
                conditional.push((id, self.name(id) == "wbe:hide"));
                for e in exclude {
                    excluded_by_key.entry(e.to_owned()).or_default().push(idx);
                }
            }
        }

        unconditional_other.sort_unstable();
        unconditional_other.dedup();
        unconditional_hides.sort_unstable();
        unconditional_hides.dedup();
        let excluded_by_key = excluded_by_key
            .into_iter()
            .map(|(k, mut indices)| {
                indices.sort_unstable();
                indices.dedup();
                (k, indices.into_boxed_slice())
            })
            .collect();

        GenericIndex {
            unconditional_other: unconditional_other.into_boxed_slice(),
            unconditional_hides: unconditional_hides.into_boxed_slice(),
            conditional: conditional.into_boxed_slice(),
            excluded_by_key,
        }
    }

    fn ids_for(&self, keys: &[String], site_cosmetic: bool, generic_hides: bool) -> (Vec<u32>, FxHashSet<u32>, bool) {
        let mut excepted = FxHashSet::default();
        let mut all_scriptlets_excepted = false;
        for k in keys {
            let ids = self.exceptions.get(k).and_then(|mut r| r.list(Reader::varint)).unwrap_or_default();
            for id in ids {
                match id.checked_sub(1) {
                    None => all_scriptlets_excepted = true,
                    Some(id) => {
                        excepted.insert(id as u32);
                    }
                }
            }
        }
        let generic = self.generic_rules.get_or_init(|| self.build_generic_index());
        let mut ids = Vec::with_capacity(
            generic.unconditional_other.len()
                + if generic_hides { generic.unconditional_hides.len() } else { 0 }
                + generic.conditional.len(),
        );
        ids.extend_from_slice(&generic.unconditional_other);
        if generic_hides {
            ids.extend_from_slice(&generic.unconditional_hides);
        }
        if !generic.conditional.is_empty() {
            let mut excluded_indices: Vec<u32> = Vec::new();
            for k in keys {
                if let Some(indices) = generic.excluded_by_key.get(k.as_str()) {
                    excluded_indices.extend_from_slice(indices);
                }
            }
            if excluded_indices.is_empty() {
                for &(id, is_hide) in generic.conditional.iter() {
                    if generic_hides || !is_hide {
                        ids.push(id);
                    }
                }
            } else {
                excluded_indices.sort_unstable();
                excluded_indices.dedup();
                let mut ex = excluded_indices.iter().copied().peekable();
                for (idx, &(id, is_hide)) in generic.conditional.iter().enumerate() {
                    if ex.next_if_eq(&(idx as u32)).is_some() {
                        continue;
                    }
                    if generic_hides || !is_hide {
                        ids.push(id);
                    }
                }
            }
        }
        for k in keys.iter().filter(|k| !k.is_empty()) {
            for (id, exclude) in self.rules.rules(k) {
                if !exclude.iter().any(|e| keys.iter().any(|k| k == e))
                    && (site_cosmetic || !self.is_cosmetic(id))
                {
                    ids.push(id);
                }
            }
        }
        ids.retain(|id| !excepted.contains(id)
            && (!all_scriptlets_excepted || matches!(self.name(*id), "wbe:hide" | "wbe:css" | "wbe:procedural" | "wbe:popup")));
        ids.sort_unstable();
        ids.dedup();
        (ids, excepted, all_scriptlets_excepted)
    }

    /// `top`, the host of a subframe's top page, also selects `name>>` rules.
    /// `keys` must hold `host_keys(host)` on entry; this method may append
    /// regex and ancestor keys to it.
    fn lookup(&self, host: &str, keys: &mut Vec<String>, top: Option<&str>, site_cosmetic: bool, generic_hides: bool) -> Vec<Vec<&str>> {
        self.extend_regex_keys(host, keys);
        if let Some(top) = top.filter(|_| self.ancestors) {
            keys.extend(host_keys(top).into_iter().skip(1).map(|k| k + ">>"));
        }
        let (ids, excepted, all_scriptlets_excepted) = self.ids_for(keys, site_cosmetic, generic_hides);
        let mut calls: Vec<Vec<&str>> = ids.into_iter().map(|id| self.call(id)).collect();
        // Pair matched response rules with Safari's player requests and watch mode.
        const REQUEST: &str = "trusted-youtube-player-request";
        if matches!(
            host,
            "youtube.com" | "www.youtube.com" | "youtube-nocookie.com" | "www.youtube-nocookie.com"
        )
            && !all_scriptlets_excepted
            && !excepted.iter().any(|id| self.call(*id).as_slice() == [REQUEST])
            && calls.iter().any(|call| {
                call.len() == 4
                    && matches!(
                        call[0],
                        "trusted-replace-fetch-response" | "trusted-replace-xhr-response"
                    )
                    && matches!(call[1], "\"adPlacements\"" | "\"adSlots\"")
                    && call[2] == "\"no_ads\""
            })
        {
            if !calls.iter().any(|call| call.as_slice() == [REQUEST]) {
                calls.push(vec![REQUEST]);
            }
            let watch = [
                "set-constant",
                "ytcfg.data_.EXPERIMENT_FLAGS.web_streaming_watch",
                "false",
            ];
            if !calls.iter().any(|call| call == &watch) && !excepted.iter().any(|id| self.call(*id) == watch) {
                calls.push(watch.to_vec());
            }
        }
        calls
    }
}

/// The host key a domain matcher selects: its filter text.
fn key(m: &DomainMatcher) -> String {
    m.text()
}

/// `""`, the host and each parent, and the entity form (`label.*`) of each of
/// those that ends in the host's public suffix.
fn host_keys(host: &str) -> Vec<String> {
    let mut keys = vec![String::new()];
    let suffix = crate::registrable_domain(host)
        .and_then(|r| r.split_once('.'))
        .map(|(_, s)| s);
    let mut rest = host;
    loop {
        keys.push(rest.to_string());
        if let Some(entity) = suffix
            .and_then(|s| rest.strip_suffix(s))
            .filter(|e| e.len() > 1)
        {
            keys.push(format!("{entity}*"));
        }
        match rest.split_once('.') {
            Some((_, parent)) => rest = parent,
            None => break,
        }
    }
    keys
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    host.rsplit_once(':')
        .filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit()))
        .map_or(host, |(h, _)| h)
}

impl Engine {
    /// `lines` are uBO-syntax cosmetic, procedural, and scriptlet rules.
    pub fn build(lines: &[String]) -> Self {
        let mut scriptlets = ScriptletRules::default();
        let mut popups = ScriptletRules::default();
        let mut page_rules = Vec::new();
        for line in lines {
            match crate::parse_line(line, Default::default()) {
                ParsedLine::Rule(Rule::Cosmetic(r)) => {
                    let call = match (r.body, r.matches_path) {
                        (CosmeticBody::Style(css), _) => vec!["wbe:css".into(), css],
                        (CosmeticBody::Hide(selector), None) => match placeholder_hide_css(&selector) {
                            Some(css) => vec!["wbe:css".into(), css],
                            None => vec!["wbe:hide".into(), selector],
                        },
                        (CosmeticBody::Hide(selector) | CosmeticBody::Procedural(selector), path) => {
                            let Ok(mut filter) = crate::parse::cosmetic::procedural(&selector) else { continue };
                            if path.is_none() {
                                if let Some(css) = plain_important_style(&filter) {
                                    scriptlets.add_filter(r.exception, r.domains, vec!["wbe:css".into(), css]);
                                    continue;
                                }
                            }
                            if let Some(path) = path {
                                filter["selector"].as_array_mut().unwrap().insert(0, serde_json::json!({"type":"matches-path", "arg":path}));
                            }
                            vec!["wbe:procedural".into(), filter.to_string()]
                        }
                    };
                    scriptlets.add_filter(r.exception, r.domains, call);
                }
                // uBO drops a scriptlet exception whose hostnames are all negated.
                ParsedLine::Rule(Rule::Scriptlet(r)) if r.exception && r.domains.include.is_empty() && !r.domains.exclude.is_empty() => {}
                ParsedLine::Rule(Rule::Scriptlet(r)) => {
                    let call = std::iter::once(r.name).chain(r.args).collect();
                    scriptlets.add_filter(r.exception, r.domains, call);
                }
                // `@@...$doc,popup` is both a popup allow and a page exception.
                ParsedLine::Rule(Rule::Network(r)) if r.types.contains(crate::ast::ResourceTypes::POPUP) || r.exception && !r.scope.is_empty() => {
                    if let Some(rule) = popup_rule(&r).ok().filter(|_| r.types.contains(crate::ast::ResourceTypes::POPUP)) {
                        // Network allow rules are candidates, not cosmetic exceptions.
                        // An allow keeps its opener domains: indexed for every
                        // opener, uBO's `@@$popup,domain=datanodes.to` allowed
                        // every popup on every site (#1072). Safari's tab event
                        // names the opener tab, so a frame-only allow can miss.
                        popups.add(false, r.from.clone(), rule.into_call());
                    }
                    if r.exception && !r.scope.is_empty() { page_rules.push(r); }
                }
                _ => {},
            }
        }
        // As uBO, a `$badfilter` cancels the identical filter (the compiler
        // routes both here).
        let mut ctx = crate::compile::network::Context::default();
        page_rules.iter().for_each(|r| ctx.add(r));
        let mut pages = ScriptletRules::default();
        for r in page_rules.into_iter().flat_map(|r| crate::compile::network::surviving(&ctx, *r)) {
            if let Some((domains, call)) = page_exception(&r) {
                pages.register(r.to.include.iter().chain(&r.to.exclude));
                pages.add(false, domains, call);
            }
        }
        Self {
            scriptlets: scriptlets.finish(),
            popups: popups.finish(),
            pages: pages.finish(),
            popup_regexes: Default::default(),
            page_regexes: Default::default(),
        }
    }

    /// The runtime tables, each length-prefixed.
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for index in [&self.scriptlets, &self.popups, &self.pages] {
            for table in [&index.calls, &index.rules, &index.exceptions] { put(&mut out, table.bytes()); }
            let patterns: std::collections::BTreeSet<_> = index.patterns.iter().collect();
            put(&mut out, &serde_json::to_vec(&patterns).expect("regex patterns serialize"));
            out.push(u8::from(index.ancestors));
        }
        out
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, String> {
        Self::load(Arc::new(Blob::Owned(bytes.to_vec())), 0)
    }

    /// Maps the engine that starts `offset` bytes into the file at `path`.
    /// The file must not be written while the engine is open; publishers
    /// replace it by rename, which leaves the mapping intact.
    pub fn open(path: &std::path::Path, offset: usize) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("engine: {e}"))?;
        // SAFETY: the file is never modified in place (see above).
        let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("engine: {e}"))?;
        Self::load(Arc::new(Blob::Mapped(map)), offset)
    }

    /// The engine serialized in `blob` from `offset`, reading its tables in place.
    fn load(blob: Arc<Blob>, offset: usize) -> Result<Self, String> {
        let bytes = &blob[..];
        let mut at = offset;
        let mut index = || -> Result<Scriptlets, String> {
            let mut take = || -> Result<Range<usize>, String> {
                let len = bytes
                    .get(at..at + 4)
                    .map(|w| u32::from_le_bytes(w.try_into().unwrap()) as usize)
                    .ok_or("engine: truncated")?;
                let section = at + 4..at + 4 + len;
                bytes.get(section.clone()).ok_or("engine: truncated")?;
                at = section.end;
                Ok(section)
            };
            let (calls, rules, exceptions) = (Table::parse(&blob, take()?)?, Table::parse(&blob, take()?)?, Table::parse(&blob, take()?)?);
            let patterns = serde_json::from_slice::<Vec<String>>(&bytes[take()?]).map_err(|e| e.to_string())?;
            let ancestors = match bytes.get(at) {
                Some(0) => false,
                Some(1) => true,
                Some(_) => return Err("engine: malformed ancestors".into()),
                None => return Err("engine: truncated".into()),
            };
            at += 1;
            Ok(Scriptlets {
                calls,
                generic_rules: OnceLock::new(),
                ancestors,
                rules,
                exceptions,
                patterns,
                regexes: OnceLock::new(),
                regex_cache: RefCell::new(None),
            })
        };
        let (scriptlets, popups, pages) = (index()?, index()?, index()?);
        if at != bytes.len() {
            return Err("engine: trailing bytes".into());
        }
        Ok(Self {
            scriptlets,
            popups,
            pages,
            popup_regexes: Default::default(),
            page_regexes: Default::default(),
        })
    }

    /// The scopes of the page exceptions that apply to the page at `url`.
    /// `keys` must hold `host_keys(host)` on entry; this method may append
    /// regex and label keys to it.
    fn page_scope(&self, url: &str, host: &str, keys: &mut Vec<String>) -> ExceptionScope {
        self.pages.extend_regex_keys(host, keys);
        keys.extend(host.split('.').map(|label| format!("|{label}")));
        let lowered = url.to_ascii_lowercase();
        let mut regexes = self.page_regexes.borrow_mut();
        let mut scope = ExceptionScope::empty();
        for id in self.pages.ids_for(keys, true, true).0 {
            let mut call = self.pages.reader(id);
            let (Some(7), Some(_), Some(bits), Some(case), Some(needle), Some(pattern), Some(to), Some(not_to)) =
                (call.varint(), call.bytes(), call.str(), call.bytes(), call.bytes(), call.str(), call.str(), call.str()) else { continue };
            let bits = ExceptionScope::from_bits_truncate(bits.parse().unwrap_or(0));
            if scope.contains(bits) { continue; }
            let has = |k: &str| keys.iter().any(|key| key == k);
            if !to.is_empty() && !to.split('\n').any(has) || !not_to.is_empty() && not_to.split('\n').any(has) { continue; }
            if pattern != ".*" {
                if !needle.split_first().is_none_or(|(first, rest)| memchr::memchr_iter(*first, lowered.as_bytes()).any(|i| lowered.as_bytes()[i + 1..].starts_with(rest))) { continue; }
                let regex = regexes.entry(id).or_insert_with(|| CachedRegex::new(pattern, case != b"1").ok());
                if !regex.as_mut().is_some_and(|r| r.is_match(url.as_bytes())) { continue; }
            }
            scope |= bits;
        }
        scope
    }

    /// Normal page URLs return cosmetics and scriptlets. Internal
    /// `wbe-popup-https://opener/path#https://target/` URIs ask the same engine
    /// for a popup verdict while retaining the opener host for native site state.
    pub fn lookup(&self, url: &str) -> PagePayload {
        self.lookup_frame(url, None)
    }

    /// `lookup` for a frame embedded in `top_url`: scriptlets scoped to an
    /// ancestor (`name>>`) also apply. Safari names only the top page, so an
    /// intermediate frame's host is not an ancestor here.
    pub fn lookup_frame(&self, url: &str, top_url: Option<&str>) -> PagePayload {
        if let Some((source, target)) = url.strip_prefix("wbe-popup-").and_then(|query| query.split_once('#')) {
            let host = host_of(source).to_ascii_lowercase();
            let mut keys = host_keys(&host);
            let base_len = keys.len();
            let scope = self.page_scope(source, &host, &mut keys);
            keys.truncate(base_len);
            let blocked = !scope.contains(ExceptionScope::DOC)
                && self.blocks_popup(&host, &mut keys, target, scope.contains(ExceptionScope::GENERICBLOCK));
            return PagePayload { hide: vec![], styles: vec![], procedural: vec![], scriptlets: vec![], generichide: false, popup_blocked: Some(blocked) };
        }
        let host = host_of(url).to_ascii_lowercase();
        let mut keys = host_keys(&host);
        let base_len = keys.len();
        let scope = self.page_scope(url, &host, &mut keys);
        let specific_off = scope.contains(ExceptionScope::SHIDE);
        let generic_off = scope.contains(ExceptionScope::GHIDE);
        let document = scope.contains(ExceptionScope::DOC);
        let elemhide = scope.intersects(ExceptionScope::DOC | ExceptionScope::EHIDE);
        let calls = if document { Vec::new() } else {
            keys.truncate(base_len);
            let top = top_url.map(|t| host_of(t).to_ascii_lowercase());
            self.scriptlets.lookup(&host, &mut keys, top.as_deref(), !specific_off, !generic_off)
        };
        let (mut hide, mut styles, mut procedural, mut scriptlets) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for call in calls {
            let list = match call[0] {
                "wbe:hide" => &mut hide,
                "wbe:css" => &mut styles,
                "wbe:procedural" => &mut procedural,
                _ => {
                    scriptlets.push(call.into_iter().map(str::to_owned).collect());
                    continue;
                }
            };
            if !elemhide { list.push(call[1].to_owned()); }
        }
        hide.sort_unstable();
        PagePayload { hide, styles, procedural, scriptlets, generichide: elemhide || generic_off, popup_blocked: None }
    }
    fn blocks_popup(&self, host: &str, keys: &mut Vec<String>, target: &str, genericblock: bool) -> bool {
        // As uBO, data: and blob: targets are tested too; about:blank is where
        // every popup starts, before it reaches its URL.
        if !["http://", "https://", "blob:", "data:"].iter().any(|p| target.starts_with(p)) { return false; }
        let target_host = host_of(target).to_ascii_lowercase();
        let site = |h: &str| crate::registrable_domain(h).map_or_else(|| h.to_string(), str::to_string);
        let third = site(host) != site(&target_host);
        let lowered = target.to_ascii_lowercase();
        let mut regexes = self.popup_regexes.borrow_mut();
        let mut block = false;
        let mut allow = false;
        let mut important_block = false;
        let mut important_allow = false;
        self.popups.extend_regex_keys(host, keys);
        for id in self.popups.ids_for(keys, true, true).0 {
            // Read only as far as each check needs.
            let mut call = self.popups.reader(id);
            let (Some(4), Some(_), Some(flags), Some(needle)) = (call.varint(), call.bytes(), call.bytes(), call.bytes()) else { continue };
            let &[allows, generic, important, match_case, party] = flags else { continue };
            let party_ok = match PARTIES.get(party.wrapping_sub(b'0') as usize) {
                Some(Party::Any) => true,
                Some(Party::First) => !third,
                Some(Party::Third) => third,
                Some(Party::StrictFirst) => host == target_host,
                Some(Party::StrictThird) => host != target_host,
                None => false,
            };
            // Compiling every candidate's regex took ~160 ms per lookup on
            // the default lists; a literal every match contains rules out
            // nearly all of them first.
            if !party_ok || !needle.split_first().is_none_or(|(first, rest)| memchr::memchr_iter(*first, lowered.as_bytes()).any(|i| lowered.as_bytes()[i + 1..].starts_with(rest))) { continue; }
            let Some(pattern) = call.str() else { continue };
            let regex = regexes.entry(id).or_insert_with(|| CachedRegex::new(pattern, match_case != b'1').ok());
            if !regex.as_mut().is_some_and(|r| r.is_match(target.as_bytes())) { continue; }
            match (allows == b'1', important == b'1') {
                (false, false) => block |= !(genericblock && generic == b'1'),
                (true, false) => allow = true,
                (false, true) => important_block = true, (true, true) => important_allow = true,
            }
        }
        !important_allow && (important_block || (block && !allow))
    }

}

/// A popup filter as the runtime matches it.
pub(crate) struct PopupRule {
    allow: bool,
    generic: bool,
    important: bool,
    match_case: bool,
    party: Party,
    pattern: String,
}

/// Popup flags store the party as its index here.
const PARTIES: [Party; 5] = [Party::Any, Party::First, Party::Third, Party::StrictFirst, Party::StrictThird];

impl PopupRule {
    /// The rule as a call: `wbe:popup`; flags `allow`, `generic`,
    /// `important`, `match_case` as `0`/`1` and the party's index; the
    /// literal every match contains; the pattern.
    fn into_call(self) -> Vec<String> {
        let party = PARTIES.iter().position(|p| *p == self.party).expect("every party is listed");
        let flags = [self.allow, self.generic, self.important, self.match_case].map(|f| if f { '1' } else { '0' });
        let flags = flags.iter().collect::<String>() + &party.to_string();
        let needle = required_literal(&self.pattern);
        vec!["wbe:popup".into(), flags, needle, self.pattern]
    }
}

/// The longest literal, lowercased, that every match of `pattern` contains.
/// `pattern` is `url_filter` output, joined with `|` when a trailing `^`
/// compiles to `X[sep]|X$`. Each top-level branch is scanned on its own and
/// a literal contained in every branch is kept; anything this does not follow
/// yields `""`, which every URL contains.
fn required_literal(pattern: &str) -> String {
    let literals: Vec<String> = top_level_branches(pattern).into_iter().map(branch_literal).collect();
    let Some(shortest) = literals.iter().min_by_key(|l| l.len()) else {
        return String::new();
    };
    if !shortest.is_empty() && literals.iter().all(|l| l.contains(shortest.as_str())) {
        shortest.clone()
    } else {
        String::new()
    }
}

/// `pattern` split at each `|` outside an escape, a character class, or a group.
fn top_level_branches(pattern: &str) -> Vec<&str> {
    let (mut out, mut start, mut depth, mut class) = (Vec::new(), 0, 0usize, false);
    let mut chars = pattern.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => { chars.next(); }
            '[' if !class => {
                class = true;
                if matches!(chars.clone().next(), Some((_, '^'))) { chars.next(); }
                // The first character of a class is literal, `]` included.
                if matches!(chars.clone().next(), Some((_, c)) if c != '\\') { chars.next(); }
            }
            ']' if class => class = false,
            '(' if !class => depth += 1,
            ')' if !class => depth = depth.saturating_sub(1),
            '|' if !class && depth == 0 => { out.push(&pattern[start..i]); start = i + 1; }
            _ => {}
        }
    }
    out.push(&pattern[start..]);
    out
}

fn branch_literal(pattern: &str) -> String {
    let (mut best, mut run) = (String::new(), String::new());
    let mut depth = 0usize;
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        let literal = match c {
            '\\' => match chars.next() {
                Some(e) if e.is_ascii_punctuation() => Some(e),
                Some('d' | 'D' | 'w' | 'W' | 's' | 'S' | 'b' | 'B') => None,
                _ => return String::new(),
            },
            '[' => {
                let mut first = true;
                loop {
                    match chars.next() {
                        Some('\\') => { chars.next(); }
                        Some('^') if first => continue,
                        Some(']') if !first => break,
                        Some('[') | None => return String::new(),
                        _ => {}
                    }
                    first = false;
                }
                None
            }
            '(' => { depth += 1; None }
            ')' => { depth = depth.saturating_sub(1); None }
            '|' if depth == 0 => return String::new(),
            '|' => None,
            // The character before an optional quantifier is not required.
            '*' | '?' => { run.pop(); None }
            '{' => {
                run.pop();
                if !chars.by_ref().any(|c| c == '}') { return String::new(); }
                None
            }
            c if c.is_ascii() && !matches!(c, '.' | '^' | '$' | '+' | '}') => Some(c),
            _ => None,
        };
        match literal {
            Some(c) if depth == 0 => run.push(c.to_ascii_lowercase()),
            _ => {
                if run.len() > best.len() { best = std::mem::take(&mut run); }
                run.clear();
            }
        }
    }
    if run.len() > best.len() { run } else { best }
}

/// Popup matching uses the same URL compiler and source-domain index as the
/// rest of the engine. Unsupported constraints never become broader blocks.
pub(crate) fn popup_rule(r: &crate::ast::NetworkRule) -> Result<PopupRule, String> {
    use crate::ast::NetworkAction;
    if !matches!(r.action, NetworkAction::Block) {
        return Err("popup: unsupported action".into());
    }
    // `domain=` and party are judged against the opener tab, as uBO does
    // when it cannot tell which frame opened the popup.
    let constrained = !r.to.is_empty() || !r.denyallow.is_empty()
        || !r.method.include.is_empty() || !r.method.exclude.is_empty()
        || !r.runtime_only_options.is_empty();
    if constrained && !r.exception { return Err("popup: unsupported destination, method or response constraint".into()); }
    let pattern = match crate::compile::regex::url_filter(&r.pattern) {
        Some(p) if !constrained => p.join("|"),
        _ if r.exception => ".*".into(), // conservative allow, never a broader block
        _ => return Err("popup: unsupported URL pattern".into()),
    };
    Ok(PopupRule { pattern, allow: r.exception, important: r.important,
        match_case: r.match_case, party: r.party, generic: r.from.include.is_empty() })
}

fn put(out: &mut Vec<u8>, section: &[u8]) {
    out.extend((section.len() as u32).to_le_bytes());
    out.extend(section);
}

/// A page exception (`@@...$ghide` and the like) as the host keys it is
/// indexed under and its call: `wbe:page`; the scope bits; `1` when the
/// pattern is case-sensitive; the literal every match contains; the URL
/// pattern, `.*` when the keys already prove it; then the `to=` hostnames
/// one of which the page must have, and those it must not, each joined by
/// newlines.
///
/// As uBO's `matchRequestReverse`, the page is the request and its own
/// context: `domain=` and `to=` both name the page's host, it is first-party
/// to itself, and request types (`$ghide,xhr`) do not narrow the page
/// exception. A filter that modifies (`$csp`, `$removeparam`, ...) or needs
/// a method, DNS or headers never excepts a page.
fn page_exception(r: &NetworkRule) -> Option<(DomainList, Vec<String>)> {
    let scope = r.scope & (ExceptionScope::GHIDE | ExceptionScope::EHIDE | ExceptionScope::SHIDE
        | ExceptionScope::DOC | ExceptionScope::GENERICBLOCK);
    if scope.is_empty() || !matches!(r.action, NetworkAction::Block)
        || matches!(r.party, Party::Third | Party::StrictThird)
        || !r.method.include.is_empty() || !r.method.exclude.is_empty()
        || !r.runtime_only_options.is_empty()
    {
        return None;
    }
    let mut pattern = crate::compile::regex::url_filter(&r.pattern)?.join("|");
    let mut domains = r.from.clone();
    if domains.include.is_empty() {
        // `||host^...` pages are the host and its subdomains; `||label.x...`
        // pages have that label.
        if let Some((host, rest)) = crate::compile::network::split_host(&r.pattern).filter(|(_, rest)| rest.starts_with(['^', '/'])) {
            if rest == "^" && !r.pattern.right_anchored { pattern = ".*".into(); }
            domains.include.push(DomainMatcher::Hostname(host));
        } else if let Some((label, _)) = (r.pattern.kind == crate::ast::PatternKind::Hostname)
            .then(|| r.pattern.body.split_once('.')).flatten()
            .filter(|(l, _)| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        {
            domains.include.push(DomainMatcher::Hostname(format!("|{}", label.to_ascii_lowercase())));
        }
    }
    let keys = |list: &[DomainMatcher]| list.iter().map(key).collect::<Vec<_>>().join("\n");
    let not_to = r.to.exclude.iter().map(key).chain(r.denyallow.iter().cloned()).collect::<Vec<_>>().join("\n");
    let call = vec!["wbe:page".into(), scope.bits().to_string(), if r.match_case { "1" } else { "0" }.into(),
        required_literal(&pattern), pattern, keys(&r.to.include), not_to];
    Some((domains, call))
}

/// Lowers a plain CSS `:style(...)` rule whose declarations are all `!important`
/// to a USER-origin stylesheet rule (`wbe:css`), bypassing page CSP and avoiding
/// `procedural.js` / MutationObserver overhead. Non-`!important` styles stay in
/// `procedural.js` because USER normal rules lose to author stylesheets, and SVG
/// `d: path(...)` stays there because WebKit has no CSS `d` property (#1122).
fn plain_important_style(filter: &serde_json::Value) -> Option<String> {
    let ops = filter.get("selector")?.as_array()?;
    if ops.len() != 1 || ops[0].get("type")?.as_str()? != "css-selector" {
        return None;
    }
    let action = filter.get("action")?;
    if action.get("type")?.as_str()? != "style" {
        return None;
    }
    let sel = ops[0].get("arg")?.as_str()?.trim();
    let decls = action.get("arg")?.as_str()?.trim();
    if sel.is_empty()
        || sel.starts_with(['>', '+', '~'])
        || decls.is_empty()
        || decls.contains(['{', '}', '<', '>'])
        || decls.to_ascii_lowercase().contains("expression(")
    {
        return None;
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quote: Option<u8> = None;
    let mut depth: u32 = 0;
    let bytes = decls.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => depth = depth.checked_sub(1)?,
            b';' if depth == 0 => {
                parts.push(&decls[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    parts.push(&decls[start..]);
    let mut count = 0;
    for raw in parts {
        let decl = raw.trim();
        if decl.is_empty() {
            continue;
        }
        let (prop, val) = decl.split_once(':')?;
        let prop = prop.trim();
        let val = val.trim();
        if prop.is_empty() || val.is_empty() {
            return None;
        }
        if prop.eq_ignore_ascii_case("d")
            && val.len() >= 5
            && val.is_char_boundary(5)
            && val[..5].eq_ignore_ascii_case("path(")
        {
            return None;
        }
        if val.len() < 10 {
            return None;
        }
        let imp_start = val.len() - 9;
        if !val.is_char_boundary(imp_start) || !val[imp_start..].eq_ignore_ascii_case("important") {
            return None;
        }
        let before_bang = val[..imp_start].trim_end().strip_suffix('!')?;
        if before_bang.trim().is_empty() {
            return None;
        }
        count += 1;
    }
    (count > 0).then(|| format!("{sel} {{ {decls} }}"))
}

/// WebKit ignores `display: none` on `::placeholder` (CSS Pseudo-Elements L4),
/// so hides targeting `::placeholder` or `::-webkit-input-placeholder` lower to
/// USER-origin CSS rules with properties WebKit honors (#1222). Mixed selector
/// lists split cleanly so ordinary selectors keep `display: none !important;`.
fn placeholder_hide_css(selector: &str) -> Option<String> {
    if !selector.as_bytes().windows(2).any(|w| w == b"::") {
        return None;
    }
    let mut normal = Vec::new();
    let mut placeholder = Vec::new();
    let mut start = 0;
    let mut quote: Option<u8> = None;
    let mut paren: usize = 0;
    let mut bracket: usize = 0;
    let bytes = selector.as_bytes();
    let mut i = 0;
    fn push_part<'a>(raw: &'a str, normal: &mut Vec<&'a str>, placeholder: &mut Vec<&'a str>) {
        let part = raw.trim();
        if part.is_empty() {
            return;
        }
        if targets_placeholder_pseudo(part) {
            placeholder.push(part);
        } else {
            normal.push(part);
        }
    }
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                i += 2;
                continue;
            }
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b',' if paren == 0 && bracket == 0 => {
                push_part(&selector[start..i], &mut normal, &mut placeholder);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    push_part(&selector[start..], &mut normal, &mut placeholder);
    if placeholder.is_empty() {
        return None;
    }
    const PLACEHOLDER_DECLS: &str = "opacity: 0 !important; visibility: hidden !important; color: transparent !important;";
    let mut rules = Vec::new();
    if !normal.is_empty() {
        rules.push(format!("{} {{ display: none !important; }}", normal.join(", ")));
    }
    rules.push(format!("{} {{ {PLACEHOLDER_DECLS} }}", placeholder.join(", ")));
    Some(rules.join("\n"))
}

fn targets_placeholder_pseudo(selector: &str) -> bool {
    let bytes = selector.as_bytes();
    let mut quote: Option<u8> = None;
    let mut paren: usize = 0;
    let mut bracket: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                i += 2;
                continue;
            }
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b':' if paren == 0 && bracket == 0 && bytes.get(i + 1) == Some(&b':') => {
                let name_start = i + 2;
                let mut name_end = name_start;
                while name_end < bytes.len()
                    && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'-' || bytes[name_end] == b'_')
                {
                    name_end += 1;
                }
                let name = &selector[name_start..name_end];
                if name.eq_ignore_ascii_case("placeholder")
                    || name.eq_ignore_ascii_case("-webkit-input-placeholder")
                {
                    return true;
                }
                i = name_end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests;
