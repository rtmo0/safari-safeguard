//! One Safe Guard apply: every selected list parsed once and spread over the
//! content blockers. What used to be text passes in the app happens here on
//! parsed rules:
//!
//! - per-list site scope (#653, #767) and the global cosmetic scope (#899),
//! - `!#safari_cb_affinity` routing and shards of lists too big for one blocker,
//! - one copy of a rule shared by blockers with the same exceptions (#681),
//! - exceptions copied into the blockers whose blocks they cancel (#836),
//! - a large excluded list's plain blocks ahead of one ignore rule (#925),
//! - per-list counts of the rules each blocker admitted.
//!
//! `Plan::new` does the shared work; `Plan::compile_target` builds one
//! blocker's output and may run for several blockers at once.

use crate::ast::{
    DomainList, DomainMatcher, NetworkAction, NetworkRule, Party, ResourceTypes, Rule, SourceRef,
};
use crate::compile::{
    compile_blocker, parallel_indices, parse_list, parse_one, CompileOptions, CompileOutput,
    surviving, NetworkContext, Others, Stats,
};
use crate::compile::prune::Seen;
use crate::compile::regex::domain_top_url;
use crate::parse::{cosmetic::with_domains, restate};
use crate::webkit::{SafariVersion, WebkitJson, WkAction, WkRule, WkTrigger};
use memmap2::Mmap;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::ops::{Deref, Range};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SiteScope {
    /// Sites the list must not apply to (`name.*` for every ending).
    #[serde(default)]
    pub exclude: Vec<String>,
    /// When set, the only sites the list applies to.
    #[serde(default)]
    pub only: Option<Vec<String>>,
}

impl SiteScope {
    fn is_empty(&self) -> bool {
        self.exclude.is_empty() && self.only.is_none()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListSpec {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub path: Option<String>,
    /// Names the file at `path` (its path, inode, size, and mtime). A list whose
    /// file the parse cache knows by this key is neither read nor hashed.
    #[serde(default)]
    pub cache_key: Option<String>,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub scope: SiteScope,
    /// False when the Safe Guard extension's bundled ruleset blocks for this
    /// list: its plain blocks are left out, and its exceptions, cosmetics and
    /// scriptlets stay.
    #[serde(default = "blocks_default")]
    pub blocks: bool,
}

fn blocks_default() -> bool {
    true
}

/// A block the extension's ruleset holds when its list's `blocks` is false.
/// Popup blocks stay: the runtime engine handles them.
fn is_ruleset_block(rule: &Rule) -> bool {
    matches!(rule, Rule::Network(r) if !r.exception && !r.badfilter
        && r.action == NetworkAction::Block
        && !r.types.intersects(ResourceTypes::POPUP | ResourceTypes::POPUNDER))
}

#[derive(Debug, Clone, Deserialize)]
pub struct TargetList {
    pub list: usize,
    /// `[index, count]` when the list is split over blockers.
    #[serde(default)]
    pub shard: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TargetSpec {
    /// Safe Guard's blocker slot (1...5), which decides its affinity types.
    pub slot: u8,
    pub lists: Vec<TargetList>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CosmeticScope {
    #[serde(flatten)]
    pub sites: SiteScope,
    /// False drops hides that name no site.
    pub generic: bool,
}

impl Default for CosmeticScope {
    fn default() -> Self {
        CosmeticScope { sites: SiteScope::default(), generic: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanRequest {
    pub safari: (u16, u16),
    /// In compile order.
    pub lists: Vec<ListSpec>,
    pub targets: Vec<TargetSpec>,
    #[serde(default)]
    pub cosmetics: CosmeticScope,
    #[serde(default)]
    pub limits: Limits,
    /// The extras every blocker is compiled with, so the packing measures
    /// what the blockers will hold. Empty measures the lists alone.
    #[serde(default)]
    pub extras: Vec<Extra>,
    /// Per target, the fingerprint and size of a blocker the caller already
    /// holds for these inputs. A target whose fingerprint matches is measured
    /// from these numbers and not compiled.
    #[serde(default)]
    pub known_targets: Vec<Option<KnownTarget>>,
    /// The bytes of compiled blockers `pack` may keep, so the first
    /// `compile_unless` of each takes its output without compiling it again.
    /// 0 keeps none.
    #[serde(default)]
    pub cache_pack_outputs_max_bytes: usize,
}

/// A blocker's fingerprint and measured size, as a plan's previous apply
/// reported them.
#[derive(Clone, Debug, Deserialize)]
pub struct KnownTarget {
    /// The 16 lowercase hex digits of the blocker's fingerprint (`{:016x}`).
    pub fingerprint: String,
    pub rules: usize,
    pub bytes: usize,
}

/// Extra text one blocker compiles after its lists (zapper rules, Safe Guard's
/// compatibility rules, redirect carve-outs).
#[derive(Debug, Clone, Deserialize)]
pub struct Extra {
    pub text: String,
    #[serde(default)]
    pub trusted: bool,
    /// Every blocker of the plan is given this text. Its blocks that
    /// exceptions can reach then compile in the wide blocker alone (`Wide`).
    #[serde(default)]
    pub every_blocker: bool,
}

#[derive(Debug, Serialize)]
pub struct TargetOutput {
    #[serde(skip)]
    pub output: CompileOutput,
    /// List id -> rules this blocker admitted from it (first copies only).
    pub admitted: BTreeMap<String, u64>,
    /// `Plan::fingerprint` of these arguments.
    #[serde(skip)]
    pub fingerprint: u64,
}

/// One rule of a list, kept as a pointer to its line. The rule itself is
/// parsed again when a blocker needs it (`Plan::rule`), so the plan holds
/// the list text and these records instead of every parsed rule.
#[derive(Clone, Copy)]
struct Parsed {
    /// Byte offset of the line in the list's text.
    offset: usize,
    /// 1-based line number, the rule's `source.line`.
    line: u32,
    identity: u64,
    /// Exceptions and `$badfilter` stay in every shard and drive #681.
    shared: bool,
    /// A network rule, so the network pass can skip the other kinds unparsed.
    network: bool,
    /// A cosmetic rule (`##` / `#@#`), routed to `cosmetic_target` when packing.
    cosmetic: bool,
    /// A network rule a blocker's `NetworkContext` holds, so its scan parses it.
    in_context: bool,
    /// `is_plain_block`, which the segment of #925 compiles unscoped.
    plain: bool,
    /// What decides the rule's blocker.
    route: Route,
    /// Affinity types of the enclosing `!#safari_cb_affinity` block.
    affinity: Option<u8>,
}

struct ParsedList {
    /// The records in line order, in the chunks they were parsed in.
    chunks: Vec<Vec<Parsed>>,
    has_affinity: bool,
    /// A `!#` directive anywhere keeps the list out of #681 dedupe, as before.
    has_directive: bool,
    stats: Stats,
}

impl ParsedList {
    fn records(&self) -> impl Iterator<Item = &Parsed> + '_ {
        self.chunks.iter().flatten()
    }

    fn count(&self) -> usize {
        self.chunks.iter().map(Vec::len).sum()
    }
}

/// What `parse` reads from a list, so a list's records can be reused by any
/// plan with the same key. The text is hashed and its length kept beside the
/// hash; the records' offsets point into that text.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ParseKey {
    text: u64,
    len: usize,
    trusted: bool,
    scope: u64,
    blocks: bool,
    version: u32,
}

impl ParseKey {
    fn of(list: &ListSpec, text: u64, len: usize) -> ParseKey {
        ParseKey {
            text,
            len,
            trusted: list.trusted,
            scope: hash(&(&list.scope.exclude, &list.scope.only)),
            blocks: list.blocks,
            version: crate::OUTPUT_VERSION,
        }
    }
}

/// A list kept by the parse cache: its text, which the records' offsets point
/// into, and the records.
struct CacheEntry {
    key: ParseKey,
    /// The file the list was read from, as `ListSpec::cache_key`.
    file: Option<String>,
    text: Arc<ListText>,
    parsed: Arc<ParsedList>,
}

/// Parsed lists kept between plans. A plan keeps only the entries of its own
/// lists, so the cache holds one apply's lists and a changed list is parsed
/// again alone. The app clears it on phones after each apply.
#[derive(Default)]
pub struct ParseCache(Mutex<Vec<CacheEntry>>);

/// The cache `Plan::new` uses.
static PARSE_CACHE: ParseCache = ParseCache(Mutex::new(Vec::new()));

impl ParseCache {
    fn entries(&self) -> MutexGuard<'_, Vec<CacheEntry>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The entry of the list read from `file`, when its parse options are
    /// `list`'s. Its text is not read again.
    fn by_file(&self, file: &str, list: &ListSpec) -> Option<(ParseKey, Arc<ListText>, Arc<ParsedList>)> {
        self.entries()
            .iter()
            .find(|e| e.file.as_deref() == Some(file) && e.key == ParseKey::of(list, e.key.text, e.key.len))
            .map(|e| (e.key, e.text.clone(), e.parsed.clone()))
    }

    /// The entry for `text`, parsed now unless one has `key`; `file` is kept
    /// as the entry's file, so the next plan finds it by key.
    fn parsed(&self, key: ParseKey, file: Option<&str>, text: Arc<ListText>, list: &ListSpec) -> (Arc<ListText>, Arc<ParsedList>) {
        if let Some(hit) = self.entries().iter_mut().find(|e| e.key == key) {
            if file.is_some() {
                hit.file = file.map(str::to_owned);
            }
            return (hit.text.clone(), hit.parsed.clone());
        }
        let parsed = Arc::new(parse(list, &text));
        let mut entries = self.entries();
        if let Some(hit) = entries.iter().find(|e| e.key == key) {
            return (hit.text.clone(), hit.parsed.clone());
        }
        entries.push(CacheEntry { key, file: file.map(str::to_owned), text: text.clone(), parsed: parsed.clone() });
        (text, parsed)
    }

    fn keep(&self, keys: &[ParseKey]) {
        self.entries().retain(|e| keys.contains(&e.key));
    }

    /// Drops every entry. Plans in use keep the lists they already parsed.
    pub fn clear(&self) {
        self.entries().clear();
    }
}

/// The packing decided for one set of plan inputs, kept for the next plan
/// with the same inputs. One is kept: the app plans again with the same lists
/// when nothing changed, and the measured compiles of `pack` are the cost.
#[derive(Clone)]
struct PackDecision {
    key: u64,
    wide: Option<Wide>,
    duplicates: Vec<Vec<FxHashSet<u64>>>,
    capacity: Option<Capacity>,
}

static PACK_CACHE: Mutex<Option<PackDecision>> = Mutex::new(None);

/// Empties the process-wide parse cache and the packing decision kept with it.
pub fn clear_parse_cache() {
    PARSE_CACHE.clear();
    *PACK_CACHE.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// A list's text. A file's UTF-8 text stays mapped rather than on the heap.
pub struct ListText(Backing);

enum Backing {
    Owned(String),
    /// Checked as UTF-8 when mapped, and the map is never written.
    Mapped(Mmap),
}

impl Deref for ListText {
    type Target = str;

    fn deref(&self) -> &str {
        match &self.0 {
            Backing::Owned(text) => text,
            // SAFETY: `read_text` checked these bytes are UTF-8 when it mapped them.
            Backing::Mapped(map) => unsafe { std::str::from_utf8_unchecked(map) },
        }
    }
}

impl AsRef<str> for ListText {
    fn as_ref(&self) -> &str {
        self
    }
}

/// Reads a list file. Bytes that are not UTF-8 become U+FFFD, so one bad byte
/// does not fail the plan.
fn read_text(path: &str) -> std::io::Result<ListText> {
    let file = std::fs::File::open(path)?;
    // SAFETY: a list is replaced by rename, never written in place (see
    // `wbe_engine_open`), so the mapped bytes do not change under the plan.
    let mapped = match file.metadata()?.len() {
        0 => None,
        _ => unsafe { Mmap::map(&file) }.ok(),
    };
    let backing = match mapped {
        Some(map) if std::str::from_utf8(&map).is_ok() => Backing::Mapped(map),
        Some(map) => Backing::Owned(String::from_utf8_lossy(&map).into_owned()),
        None => Backing::Owned(String::from_utf8_lossy(&std::fs::read(path)?).into_owned()),
    };
    Ok(ListText(backing))
}

/// Records per network unit: the granularity at which rules are parsed and
/// compiled, so a unit's rules are the only ones held at once.
const UNIT_RECORDS: usize = 2048;

/// A run of records of one chunk of one list.
struct Unit {
    list: usize,
    chunk: usize,
    range: Range<usize>,
}

/// A `fmt::Write` that hashes the text it is given.
struct HashText<'a>(&'a mut DefaultHasher);

impl std::fmt::Write for HashText<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}

/// What one list adds to a blocker, gathered by `Plan::scan` in one pass over
/// the list's rules, which are then dropped.
#[derive(Default)]
struct ListScan {
    /// Whether the blocker takes any rule of the list. A list it takes none
    /// from adds no stats and no admission counts.
    takes: bool,
    /// Admission identities of the kept rules, in order.
    admitted: Vec<u64>,
    /// The whole-set facts of the kept network rules.
    ctx: NetworkContext,
    /// Cosmetic and scriptlet rules kept, in order.
    others: Others,
}

impl ListScan {
    /// Adds `part`, the scan of a later range of the same list.
    fn absorb(&mut self, part: ListScan) {
        self.takes |= part.takes;
        self.admitted.extend(part.admitted);
        self.ctx.merge(part.ctx);
        self.others.cosmetic.extend(part.others.cosmetic);
        self.others.scriptlets.extend(part.others.scriptlets);
    }
}

pub struct Plan {
    opts: CompileOptions,
    lists: Vec<ListSpec>,
    /// Each list's text, as the records' offsets point into it.
    texts: Vec<Arc<ListText>>,
    parsed: Vec<Arc<ParsedList>>,
    targets: Vec<TargetSpec>,
    cosmetics: CosmeticScope,
    limits: Limits,
    extras: Vec<Extra>,
    /// List index -> rule identities a blocker other than this one owns (#681).
    duplicates: Vec<Vec<FxHashSet<u64>>>,
    /// Hash of each list's text, for `fingerprint`.
    text_hashes: Vec<u64>,
    /// Where the blocks exceptions can reach go, when they go to one blocker.
    wide: Option<Wide>,
    capacity: Option<Capacity>,
    /// `PlanRequest::known_targets`.
    known_targets: Vec<Option<KnownTarget>>,
    /// `PlanRequest::cache_pack_outputs_max_bytes`.
    pack_output_budget: usize,
    /// Per target, the blocker `pack` compiled last, with its fingerprint, for
    /// `compile_unless` to take. Empty unless `pack_output_budget` is set.
    pack_outputs: Mutex<Vec<Option<(u64, TargetOutput)>>>,
    /// Per-target `#836` replicated rules, computed at most once per plan.
    /// Depends only on immutable inputs and `p.shared` records (never on `wide`,
    /// `duplicates`, or `extras`).
    replicated_cache: Vec<OnceLock<Vec<Rule>>>,
}

/// A packing that exceeds the limits: the budgets, and each slot's measured
/// size in target order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Capacity {
    pub rules: usize,
    pub bytes: usize,
    pub slots: Vec<Slot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Slot {
    pub rules: usize,
    pub bytes: usize,
}

impl Capacity {
    pub fn message(&self) -> String {
        let slots = self
            .slots
            .iter()
            .map(|s| format!("{} rules/{} bytes", s.rules, s.bytes))
            .collect::<Vec<_>>()
            .join(", ");
        if self.bytes == 0 {
            format!(
                "selection exceeds content blocker budget after bounded repacking ({} rules per slot); measured slots: {slots}",
                self.rules
            )
        } else {
            format!(
                "selection exceeds content blocker budgets after bounded repacking ({} rules, {} bytes per slot); measured slots: {slots}",
                self.rules, self.bytes
            )
        }
    }
}

/// What one blocker may hold. The wide blocker gains rules from every list,
/// so a plan has one only while its measured output stays within these.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Safari's rule limit per content blocker. 0 for a blocker built outside
    /// the shared plan: every blocker then keeps its own lists' blocks.
    pub rules: usize,
    /// The app's budget for a blocker's JSON. 0 disables the byte cap (macOS).
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { rules: 150_000, bytes: 19_000_000 }
    }
}

/// Where a plan's blocks go. Safari applies an exception only in its own
/// blocker, so each blocker keeps a copy of every exception that can match a
/// load one of its blocks matches (#836, `prune`), and an exception with a
/// wildcard is one more automaton WebKit runs over every URL. The wide
/// blocker takes the blocks exceptions can reach (`Route`) from every list.
/// The other blocks go to the fewest blockers that have room for them, the
/// wide one among them: each blocker with a block still keeps the exceptions
/// not anchored at a host.
#[derive(Clone, Debug, Hash)]
struct Wide {
    target: usize,
    /// Dedicated slot holding non-affinity cosmetic rules so network slots stay
    /// cosmetic-free and can omit `resource-type` behind a `top-document` barrier.
    cosmetic_target: Option<usize>,
    /// The sites (`Route::Site`) the plan's host exceptions name, sorted.
    excepted: Vec<u64>,
    /// Per list: whether some blocker compiles it.
    selected: Vec<bool>,
    /// The part (of 2^32) of the blocks no exception reaches that the wide
    /// blocker holds too.
    own: u64,
    /// The blockers that hold the rest of them.
    rest: Vec<usize>,
    /// Cumulative hash-space boundaries after measured repacking. Empty
    /// during the fixed-occupancy probe: movable blocks have no holder.
    shares: Option<Vec<(usize, u64)>>,
    /// Cumulative boundaries, by rule identity, of the blockers the blocks
    /// taken from the wide blocker are split over. Empty: the wide blocker.
    split: Vec<(usize, u64)>,
}

impl Wide {
    /// Whether the block at `p` goes to the wide blocker: one that is not
    /// anchored at a host, or one on a site an exception names.
    fn takes(&self, p: &Parsed) -> bool {
        self.takes_route(p.route, p.shared)
    }

    /// `takes`, for a rule with this route; `shared` for an exception.
    fn takes_route(&self, route: Route, shared: bool) -> bool {
        match route {
            Route::Wide => true,
            Route::Site(site) => !shared && self.excepted.binary_search(&site).is_ok(),
            Route::Identity => false,
        }
    }

    /// The blocker that holds a block with this route and identity.
    fn holder(&self, route: Route, identity: u64) -> usize {
        if self.takes_route(route, false) {
            return self.split.iter().find(|(_, end)| identity >> 32 < *end)
                .map_or(self.target, |(target, _)| *target);
        }
        if let Some(shares) = &self.shares {
            return shares.iter().find(|(_, end)| identity >> 32 < *end)
                .map_or(usize::MAX, |(target, _)| *target);
        }
        if self.rest.is_empty() || identity >> 32 < self.own {
            return self.target;
        }
        self.rest[(identity % self.rest.len() as u64) as usize]
    }
}

/// What a blocker's JSON comes to, estimated from the rule lines it is
/// compiled from: rules per line, then JSON bytes per line and per byte of
/// it. The most measured over the default lists and a 28-list selection, for
/// exceptions, the blocks the wide blocker takes, and the other blocks.
#[derive(Clone, Copy, Default)]
struct Size {
    rules: f64,
    bytes: f64,
}

impl Size {
    fn of(output: &CompileOutput) -> Self {
        Self { rules: output.webkit.rules() as f64, bytes: output.webkit.as_str().len() as f64 }
    }

    fn within(self, limits: &Limits) -> bool {
        self.rules <= limits.rules as f64 && (limits.bytes == 0 || self.bytes <= limits.bytes as f64)
    }

    const SHARED: (f64, f64, f64) = (1.3, 90.0, 6.0);
    const TAKEN: (f64, f64, f64) = (1.05, 65.0, 1.3);
    const REST: (f64, f64, f64) = (1.0, 60.0, 1.0);
    /// The part of a limit an estimate may fill. The estimate is calibrated on
    /// two setups; measured output decides whether the allocation is usable.
    const ROOM: f64 = 0.88;

    fn add(&mut self, line: &str, (rules, each, bytes): (f64, f64, f64)) {
        self.rules += rules;
        self.bytes += each + bytes * line.len() as f64;
    }

    fn plus(self, other: Size, part: f64) -> Size {
        Size { rules: self.rules + other.rules * part, bytes: self.bytes + other.bytes * part }
    }

    fn fits(self, limits: &Limits) -> bool {
        self.rules <= limits.rules as f64 * Size::ROOM
            && (limits.bytes == 0 || self.bytes <= limits.bytes as f64 * Size::ROOM)
    }

    /// The fraction of the tighter limit this size uses.
    fn ratio(self, limits: &Limits) -> f64 {
        let rules = self.rules / limits.rules as f64;
        if limits.bytes == 0 {
            rules
        } else {
            rules.max(self.bytes / limits.bytes as f64)
        }
    }
}

/// Cumulative hash-space boundaries for `targets` in proportion to `weights`,
/// the last one at the top of the space.
fn boundaries(targets: &[usize], weights: &[f64]) -> Vec<(usize, u64)> {
    let total: f64 = weights.iter().sum();
    let mut end = 0.0;
    let mut split: Vec<(usize, u64)> = targets.iter().zip(weights).map(|(&target, weight)| {
        end += weight / total;
        (target, (end * (1u64 << 32) as f64).round() as u64)
    }).collect();
    split.last_mut().unwrap().1 = 1u64 << 32;
    split
}

/// The parse of one list: its cache key, text, and records.
type Loaded = (ParseKey, Arc<ListText>, Arc<ParsedList>);

/// The list's parse from `cache`: by its file when the cache knows the file,
/// else from its text or its file's text, which is then parsed or found by hash.
fn load(cache: &ParseCache, list: &ListSpec) -> Result<Loaded, String> {
    if let Some(hit) = list.cache_key.as_deref().and_then(|file| cache.by_file(file, list)) {
        return Ok(hit);
    }
    let text = match &list.path {
        Some(path) => {
            if !list.text.is_empty() {
                return Err(format!("list {} specifies both path and text", list.id));
            }
            read_text(path).map_err(|error| format!("cannot read list {}: {error}", list.id))?
        }
        None => ListText(Backing::Owned(list.text.clone())),
    };
    let key = ParseKey::of(list, hash(&*text), text.len());
    let (text, parsed) = cache.parsed(key, list.cache_key.as_deref(), Arc::new(text), list);
    Ok((key, text, parsed))
}

impl Plan {
    /// Panics when a list file cannot be read; `try_new` reports it.
    pub fn new(request: PlanRequest) -> Plan {
        Plan::with_cache(request, &PARSE_CACHE)
    }

    /// `new`, with a list file that cannot be read reported as an error.
    pub fn try_new(request: PlanRequest) -> Result<Plan, String> {
        Plan::try_with_cache(request, &PARSE_CACHE)
    }

    /// `new`, taking each list's parse from `cache` when the cache has it.
    pub fn with_cache(request: PlanRequest, cache: &ParseCache) -> Plan {
        Plan::try_with_cache(request, cache).expect("list files are readable")
    }

    /// `with_cache`, with a list file that cannot be read reported as an error.
    pub fn try_with_cache(mut request: PlanRequest, cache: &ParseCache) -> Result<Plan, String> {
        let opts = CompileOptions {
            safari: SafariVersion::new(request.safari.0, request.safari.1),
        };
        let loaded = parallel_indices(request.lists.len(), |i| load(cache, &request.lists[i]))
            .into_iter()
            .collect::<Result<Vec<Loaded>, String>>()?;
        let keys: Vec<ParseKey> = loaded.iter().map(|(key, ..)| *key).collect();
        cache.keep(&keys);
        // The cache and the plan hold the text now; the request's copies go.
        for list in &mut request.lists {
            list.text = String::new();
        }
        let (texts, parsed) = loaded.into_iter().map(|(_, text, parsed)| (text, parsed)).unzip();
        let target_count = request.targets.len();
        let mut plan = Plan {
            opts,
            lists: request.lists,
            texts,
            parsed,
            targets: request.targets,
            cosmetics: request.cosmetics,
            limits: request.limits,
            extras: request.extras,
            duplicates: Vec::new(),
            text_hashes: keys.iter().map(|key| key.text).collect(),
            wide: None,
            capacity: None,
            known_targets: request.known_targets,
            pack_output_budget: request.cache_pack_outputs_max_bytes,
            pack_outputs: Mutex::new(Vec::new()),
            replicated_cache: (0..target_count).map(|_| OnceLock::new()).collect(),
        };
        plan.decide(&keys);
        Ok(plan)
    }

    /// Sets the wide blocker, the #681 duplicates, and the capacity: from the
    /// packing kept for these inputs when it is the same, else by packing.
    fn decide(&mut self, keys: &[ParseKey]) {
        let key = hash(&(keys, format!("{:?}{:?}{:?}{:?}{:?}", self.opts, self.targets, self.cosmetics, self.limits, self.extras)));
        let kept = PACK_CACHE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().filter(|d| d.key == key).cloned();
        if let Some(decision) = kept {
            self.wide = decision.wide;
            self.duplicates = decision.duplicates;
            self.capacity = decision.capacity;
            return;
        }
        self.wide = self.wide();
        self.duplicates = self.duplicate_rules();
        self.capacity = self.pack().err();
        let decision = PackDecision {
            key,
            wide: self.wide.clone(),
            duplicates: self.duplicates.clone(),
            capacity: self.capacity.clone(),
        };
        *PACK_CACHE.lock().unwrap_or_else(PoisonError::into_inner) = Some(decision);
    }

    /// The measured packing when it exceeds the limits, else None. The plan is
    /// still usable: callers decide whether to reject it, and no rule is
    /// truncated or discarded to satisfy a budget.
    pub fn capacity(&self) -> Option<&Capacity> {
        self.capacity.as_ref()
    }

    /// Verifies the measured list packing. Callers must reject a failed plan.
    pub fn check_capacity(&self) -> Result<(), String> {
        self.capacity.as_ref().map_or(Ok(()), |capacity| Err(capacity.message()))
    }

    /// Extras are supplied after planning, so their final output needs its own
    /// check too. The caller's byte budget must reserve its finalization extras.
    pub fn check_output(&self, output: &CompileOutput) -> Result<(), String> {
        let size = Size::of(output);
        if self.limits.rules == 0 || size.within(&self.limits) {
            Ok(())
        } else if self.limits.bytes == 0 {
            Err(format!("content blocker capacity exceeded: {} rules (budget: {} rules)",
                size.rules, self.limits.rules))
        } else {
            Err(format!("content blocker capacity exceeded: {} rules, {} bytes (budgets: {} rules, {} bytes)",
                size.rules, size.bytes, self.limits.rules, self.limits.bytes))
        }
    }

    /// Each blocker's size under the current packing. A target whose
    /// fingerprint `known_targets` gives is measured from those numbers and not
    /// compiled. The blockers compiled here are kept, within
    /// `pack_output_budget`, for `compile_unless`; this pass replaces the last.
    fn sizes(&self) -> Vec<Size> {
        let results: Vec<(Size, Option<(u64, TargetOutput)>)> =
            parallel_indices(self.targets.len(), |t| {
                let (fingerprint, replicated) = self.fingerprinted(t, &self.extras);
                if let Some(known) = self.known_targets.get(t).and_then(Option::as_ref) {
                    if known.fingerprint == format!("{fingerprint:016x}") {
                        return (
                            Size { rules: known.rules as f64, bytes: known.bytes as f64 },
                            None,
                        );
                    }
                }
                let output = self.compile_with(t, &self.extras, fingerprint, replicated);
                let size = Size::of(&output.output);
                (size, Some((fingerprint, output)))
            });
        let mut kept: Vec<Option<(u64, TargetOutput)>> = Vec::with_capacity(results.len());
        let mut sizes = Vec::with_capacity(results.len());
        let mut kept_bytes = 0;
        for (size, compiled) in results {
            sizes.push(size);
            if let Some((fingerprint, output)) = compiled {
                let bytes = output.output.webkit.as_str().len();
                if self.pack_output_budget > 0 && kept_bytes + bytes <= self.pack_output_budget {
                    kept_bytes += bytes;
                    kept.push(Some((fingerprint, output)));
                    continue;
                }
            }
            kept.push(None);
        }
        *self.pack_outputs.lock().unwrap_or_else(PoisonError::into_inner) = kept;
        sizes
    }

    /// Estimates choose the initial packing, never whether it can ship. If it
    /// overflows, the wide blocker's blocks are split over the fewest blockers
    /// whose measured sizes fit. Failing that, the shard assignments compile.
    fn pack(&mut self) -> Result<(), Capacity> {
        crate::cancel::check();
        if self.limits.rules == 0 {
            return Ok(());
        }
        let mut sizes = self.sizes();
        crate::cancel::check();
        if sizes.iter().all(|s| s.within(&self.limits)) {
            return Ok(());
        }
        // Measured compiles per plan, the first one included.
        let mut budget = 15;
        if self.split_wide(&mut budget) {
            return Ok(());
        }
        crate::cancel::check();
        // The original shard assignments can split blocks the wide optimization
        // keeps together. Compile that valid fallback before declaring failure.
        self.wide = None;
        self.duplicates = self.duplicate_rules();
        sizes = self.sizes();
        crate::cancel::check();
        if sizes.iter().all(|s| s.within(&self.limits)) {
            return Ok(());
        }
        Err(Capacity {
            rules: self.limits.rules,
            bytes: self.limits.bytes,
            slots: sizes.iter().map(|s| Slot { rules: s.rules as usize, bytes: s.bytes as usize }).collect(),
        })
    }

    /// Splits the wide blocker's taken blocks over the fewest blockers that
    /// fit, and sets their shares. False when none fits within `budget`
    /// compiles, or when a blocker the wide blocker cannot move is over a limit.
    fn split_wide(&mut self, budget: &mut usize) -> bool {
        let Some(target) = self.wide.as_ref().map(|wide| wide.target) else {
            return false;
        };
        let limits = self.limits;
        let Some(base) = self.probe(Vec::new(), budget) else {
            return false;
        };
        if base.iter().enumerate().any(|(t, s)| t != target && !s.within(&limits)) {
            return false;
        }
        if base[target].within(&limits) {
            return self.rebalance(&base, budget).is_some();
        }
        // Each wide blocker can fill about 0.85 of a limit before its fixed
        // blocks alone leave too little room, so fewer blockers would not fit.
        let fewest = (base[target].ratio(&limits) / 0.85).ceil() as usize;
        let blockers = self.targets.len();
        for k in fewest.max(2)..=blockers {
            // The wide blocker, then the others in index order.
            let mut slots = vec![target];
            slots.extend((0..blockers).filter(|&t| t != target).take(k - 1));
            let mut weights = vec![1.0; k];
            let mut fixed = Vec::new();
            for _ in 0..3 {
                let Some(sizes) = self.probe(boundaries(&slots, &weights), budget) else {
                    return false;
                };
                fixed = sizes;
                // Stop probing at 0.9 of a limit, keeping a tenth of each slot
                // for the movable blocks that rebalancing places there.
                if fixed.iter().all(|s| s.ratio(&limits) <= 0.9) {
                    break;
                }
                for (weight, &t) in weights.iter_mut().zip(&slots) {
                    *weight /= fixed[t].ratio(&limits).max(1e-6);
                }
            }
            if fixed.iter().all(|s| s.within(&limits)) && self.rebalance(&fixed, budget).is_some() {
                return true;
            }
        }
        false
    }

    /// Shares of the movable blocks, corrected from each blocker's measured
    /// size over its fixed occupancy `fixed`. Returns the sizes once all fit,
    /// leaving those shares set; None when they do not fit within six rounds.
    fn rebalance(&mut self, fixed: &[Size], budget: &mut usize) -> Option<Vec<Size>> {
        let limits = self.limits;
        let targets: Vec<usize> = (0..fixed.len()).collect();
        let mut weights: Vec<f64> = fixed.iter().map(|s| (1.0 - s.ratio(&limits)).max(0.0)).collect();
        let mut last = None;
        for _ in 0..6 {
            if weights.iter().sum::<f64>() == 0.0 {
                return None;
            }
            let shares = boundaries(&targets, &weights);
            if last.as_ref() == Some(&shares) {
                return None;
            }
            self.wide.as_mut()?.shares = Some(shares.clone());
            let sizes = self.measure(budget)?;
            if sizes.iter().all(|s| s.within(&limits)) {
                return Some(sizes);
            }
            for ((weight, size), base) in weights.iter_mut().zip(&sizes).zip(fixed) {
                let rules = (limits.rules as f64 - base.rules) / (size.rules - base.rules).max(1.0);
                let scale = if limits.bytes == 0 {
                    rules
                } else {
                    let bytes = (limits.bytes as f64 - base.bytes) / (size.bytes - base.bytes).max(1.0);
                    bytes.min(rules)
                };
                *weight *= scale.max(0.0);
            }
            last = Some(shares);
        }
        None
    }

    /// Sizes with the movable blocks of the wide blocker held by no blocker,
    /// and its taken blocks split over `split`.
    fn probe(&mut self, split: Vec<(usize, u64)>, budget: &mut usize) -> Option<Vec<Size>> {
        let wide = self.wide.as_mut()?;
        wide.split = split;
        wide.shares = Some(Vec::new());
        self.measure(budget)
    }

    /// Each blocker's size under the current shares, one compile each, or
    /// None once `budget` compiles are spent.
    fn measure(&mut self, budget: &mut usize) -> Option<Vec<Size>> {
        *budget = budget.checked_sub(1)?;
        self.duplicates = self.duplicate_rules();
        Some(self.sizes())
    }

    /// The rule a record stands for, parsed again from its line exactly as
    /// `parse` did.
    fn rule(&self, list: usize, p: &Parsed) -> Rule {
        let spec = &self.lists[list];
        let source = SourceRef {
            list: list as u32,
            line: p.line,
        };
        parse_one(self.line(list, p), source, spec.trusted, &mut Stats::default())
            .expect("indexed record parses back")
    }

    /// The line of the rule at `p`.
    fn line(&self, list: usize, p: &Parsed) -> &str {
        let text: &str = &self.texts[list];
        text[p.offset..].lines().next().unwrap_or_default()
    }

    pub fn target_count(&self) -> usize {
        self.targets.len()
    }

    fn assigned(&self, target: usize, list: usize) -> Option<&TargetList> {
        self.targets[target].lists.iter().find(|l| l.list == list)
    }

    /// The wide blocker: the first of those with the fewest rules assigned.
    /// None for a single blocker or for a zero rule limit. Measured output
    /// decides whether this optimization fits, not the estimate.
    fn wide(&self) -> Option<Wide> {
        // Nothing fits a zero limit, not even a plan with no exceptions.
        if self.limits.rules == 0 {
            return None;
        }
        let load = |t: &TargetSpec| -> usize {
            t.lists.iter().map(|a| self.parsed[a.list].count() / a.shard.map_or(1, |(_, n)| n as usize)).sum()
        };
        // In steps of 16,384 rules, so that an update moving two blockers'
        // sizes past each other seldom moves the wide blocker, which would
        // change every blocker's output.
        let target = (0..self.targets.len()).min_by_key(|&t| load(&self.targets[t]) >> 14).filter(|_| self.targets.len() > 1)?;
        let mut excepted: Vec<u64> = self
            .parsed
            .iter()
            .flat_map(|list| list.records())
            .filter_map(|p| match p.route {
                Route::Site(site) if p.shared => Some(site),
                _ => None,
            })
            .collect();
        excepted.sort_unstable();
        excepted.dedup();
        let selected: Vec<bool> = (0..self.lists.len())
            .map(|l| self.targets.iter().any(|t| t.lists.iter().any(|a| a.list == l)))
            .collect();
        let network_block_count: usize = self
            .parsed
            .iter()
            .enumerate()
            .filter(|&(l, _)| selected[l])
            .map(|(_, parsed)| parsed.records().filter(|p| p.network && !p.shared).count())
            .sum();
        let has_cosmetics = self.opts.safari.at_least(15, 0)
            && self.targets.len() > 1
            && network_block_count >= 8
            && self.parsed.iter().enumerate().any(|(l, parsed)| {
                selected[l] && !parsed.has_affinity && parsed.records().any(|p| p.cosmetic)
            });
        // Keep all non-affinity cosmetics on one slot other than `wide.target`
        // so `wide.target` (and every other network slot) stays cosmetic-free
        // and can omit `resource-type` behind a `top-document` barrier.
        let cosmetic_target = has_cosmetics.then(|| {
            (0..self.targets.len())
                .filter(|&t| t != target)
                .min_by_key(|&t| load(&self.targets[t]) >> 14)
                .unwrap_or(0)
        });
        let mut wide = Wide {
            target,
            cosmetic_target,
            excepted,
            selected,
            own: 0,
            rest: Vec::new(),
            shares: None,
            split: Vec::new(),
        };
        // The wide blocker holds every exception of the plan and the blocks
        // it takes. A blocker of the rest keeps the exceptions that are not
        // anchored at a site, whose blocks are all in the wide one.
        let (mut taken, mut kept, mut rest) = (Size::default(), Size::default(), Size::default());
        for (l, parsed) in self.parsed.iter().enumerate() {
            let placed = parsed.records().filter(|p| p.network && wide.selected[l] && !(parsed.has_affinity && p.affinity.is_some()));
            for p in placed {
                let line = self.line(l, p);
                if p.shared {
                    taken.add(line, Size::SHARED);
                    if !matches!(p.route, Route::Site(_)) {
                        kept.add(line, Size::SHARED);
                    }
                } else if wide.takes(p) {
                    taken.add(line, Size::TAKEN);
                } else {
                    rest.add(line, Size::REST);
                }
            }
        }
        // The fewest blockers the rest fits, preferring cosmetic-free slots so
        // `cosmetic_target` stays cosmetic-only unless all other slots fill up.
        let mut others: Vec<usize> = (0..self.targets.len())
            .filter(|&t| t != target && Some(t) != cosmetic_target)
            .collect();
        if let Some(ct) = cosmetic_target {
            others.push(ct);
        }
        let (taken_load, kept_load, rest_load) = if self.limits.bytes == 0 {
            (taken.rules, kept.rules, rest.rules)
        } else {
            (taken.bytes, kept.bytes, rest.bytes)
        };
        for count in 0..=others.len() {
            let part = match count {
                0 => 1.0,
                _ if rest_load == 0.0 => 0.0,
                n => {
                    let even = (rest_load + n as f64 * (kept_load - taken_load)) / ((n + 1) as f64 * rest_load);
                    (even.clamp(0.0, 1.0) * 64.0).round() / 64.0
                }
            };
            let fits = taken.plus(rest, part).fits(&self.limits)
                && (count == 0 || kept.plus(rest, (1.0 - part) / count as f64).fits(&self.limits));
            if fits || count == others.len() {
                wide.own = (part * (1u64 << 32) as f64) as u64;
                wide.rest = others[..count].to_vec();
                break;
            }
        }
        Some(wide)
    }

    /// Whether blocker `target` holds the rule at `p` of `list`: its affinity
    /// types, the blocker the plan's blocks go to, or else its shard.
    fn holds(&self, target: usize, list: usize, p: &Parsed) -> bool {
        if let (true, Some(mask)) = (self.parsed[list].has_affinity, p.affinity) {
            // A lone blocker takes every type.
            return self.targets.len() == 1 || mask & slot_types(self.targets[target].slot) != 0;
        }
        // A block goes where the plan's blocks go, whatever its list's blockers.
        if let Some(wide) = self.wide.as_ref() {
            if p.network && !p.shared {
                return target == wide.holder(p.route, p.identity) && wide.selected[list];
            }
            if p.cosmetic {
                if let Some(ct) = wide.cosmetic_target {
                    return target == ct && wide.selected[list];
                }
            }
        }
        self.assigned(target, list).is_some_and(|a| p.shared || a.shard.map_or(true, |(i, n)| p.identity % n as u64 == i as u64))
    }

    /// Whether blocker `target` keeps the rule at `p` of `list`: it holds the
    /// rule, and it is no #681 duplicate of another blocker's.
    fn keeps(&self, target: usize, list: usize, p: &Parsed) -> bool {
        self.holds(target, list, p) && !self.duplicates[target][list].contains(&p.identity)
    }

    /// Whether `target` is the first blocker keeping `p` of `list`, so shared
    /// or multi-slot rules are not double-counted when callers sum `admitted`.
    fn counts_admitted(&self, target: usize, list: usize, p: &Parsed) -> bool {
        if !p.shared && p.affinity.is_none() {
            return true;
        }
        !(0..target).any(|prev| self.keeps(prev, list, p))
    }

    /// One pass over records `range` of `list` for blocker `target`, which
    /// keeps what the compile needs from them and drops the rules themselves.
    /// The #925 segment's blocks count too: an exception must see their hosts.
    fn scan(&self, target: usize, unit: &Unit) -> ListScan {
        let list = unit.list;
        let scope = &self.lists[list].scope;
        let mut out = ListScan::default();
        for p in &self.parsed[list].chunks[unit.chunk][unit.range.clone()] {
            if !self.keeps(target, list, p) {
                continue;
            }
            let counts = self.counts_admitted(target, list, p);
            // Unscoped, the rule is kept as it is, and only its identity counts.
            if p.network && !p.in_context && scope.is_empty() {
                out.takes = true;
                if counts {
                    out.admitted.push(p.identity);
                }
                continue;
            }
            let mut rules = Vec::new();
            scoped(self.rule(list, p), scope, &mut rules);
            out.takes |= !rules.is_empty();
            for rule in rules {
                let Some(rule) = self.cosmetic_scoped(rule) else {
                    continue;
                };
                if counts {
                    out.admitted.push(identity(raw(&rule)));
                }
                match rule {
                    Rule::Network(r) => out.ctx.add(&r),
                    Rule::Cosmetic(r) => out.others.cosmetic.push(r),
                    Rule::Scriptlet(r) => out.others.scriptlets.push(r),
                }
            }
        }
        out
    }

    /// The record ranges every blocker's passes work on, in list order.
    fn record_units(&self) -> Vec<Unit> {
        let mut units = Vec::new();
        for (list, parsed) in self.parsed.iter().enumerate() {
            for (chunk, records) in parsed.chunks.iter().enumerate() {
                for start in (0..records.len()).step_by(UNIT_RECORDS) {
                    let range = start..(start + UNIT_RECORDS).min(records.len());
                    units.push(Unit { list, chunk, range });
                }
            }
        }
        units
    }

    /// `scan` for every list, the record ranges in parallel and merged per list.
    fn scans(&self, target: usize) -> Vec<ListScan> {
        let units = self.record_units();
        let parts = parallel_indices(units.len(), |u| (units[u].list, self.scan(target, &units[u])));
        let mut lists: Vec<ListScan> = (0..self.lists.len()).map(|_| ListScan::default()).collect();
        for (list, part) in parts {
            lists[list].absorb(part);
        }
        lists
    }

    /// The network rules `scan` adds to the blocker's set from records `range`
    /// of `list`, in order. Parsed again, so a unit can be compiled on its own.
    /// A rule `ctx`'s `$badfilter` rules cancel is dropped before its scope
    /// changes it.
    fn network_unit(
        &self,
        ctx: &NetworkContext,
        target: usize,
        unit: &Unit,
        segment: Option<usize>,
    ) -> Vec<NetworkRule> {
        let list = unit.list;
        let scope = &self.lists[list].scope;
        let mut out = Vec::new();
        for p in self.parsed[list].chunks[unit.chunk][unit.range.clone()].iter().filter(|p| p.network) {
            if !self.keeps(target, list, p) {
                continue;
            }
            // Badfilters cancel a rule before the list's scope narrows it.
            // Unscoped lists let `compile_units` run `surviving` once instead of twice.
            let mut rules = Vec::new();
            match self.rule(list, p) {
                Rule::Network(r) if scope.is_empty() => {
                    rules.push(Rule::Network(r));
                }
                Rule::Network(r) => {
                    for r in surviving(ctx, *r) {
                        scoped(Rule::Network(Box::new(r)), scope, &mut rules);
                    }
                }
                rule => scoped(rule, scope, &mut rules),
            }
            for rule in rules {
                if Some(list) == segment && is_plain_block(&rule) {
                    continue;
                }
                if let Rule::Network(r) = rule {
                    out.push(*r);
                }
            }
        }
        out
    }

    /// #681: a rule several blockers would compile goes to the first, list
    /// order, among blockers whose exceptions are the same.
    fn duplicate_rules(&self) -> Vec<Vec<FxHashSet<u64>>> {
        let mut duplicates =
            vec![vec![FxHashSet::default(); self.lists.len()]; self.targets.len()];
        let contexts: Vec<u64> = (0..self.targets.len())
            .map(|t| {
                let mut exceptions: Vec<u64> = Vec::new();
                for list in 0..self.lists.len() {
                    let parsed = &self.parsed[list];
                    let types = slot_types(self.targets[t].slot);
                    let assigned = self.assigned(t, list).is_some();
                    for p in parsed.records().filter(|p| p.shared) {
                        let included = match (parsed.has_affinity, p.affinity) {
                            (true, Some(mask)) => mask & types != 0,
                            _ => assigned,
                        };
                        if included {
                            exceptions.push(p.identity);
                        }
                    }
                }
                exceptions.sort_unstable();
                exceptions.dedup();
                hash(&exceptions)
            })
            .collect();
        let mut owner: FxHashMap<(u64, u64), usize> = FxHashMap::default();
        for list in 0..self.lists.len() {
            let parsed = &self.parsed[list];
            if parsed.has_affinity || parsed.has_directive {
                continue;
            }
            for t in 0..self.targets.len() {
                for p in parsed.records().filter(|p| !p.shared && self.holds(t, list, p)) {
                    match owner.get(&(contexts[t], p.identity)) {
                        Some(&first) if first != t => {
                            // Swift crossTargetDuplicateRules removes only the losing target's copy.
                            duplicates[t][list].insert(p.identity);
                        }
                        Some(_) => {}
                        None => {
                            owner.insert((contexts[t], p.identity), t);
                        }
                    }
                }
            }
        }
        duplicates
    }

    /// One blocker's output, with its admitted counts.
    /// Changes whenever `compile_target(target, extras)` could: its own lists'
    /// text, scope and shards, the #681 rules other blockers own, the #836
    /// exceptions copied in, and the shared options. A list feeding only other
    /// blockers changes it only through those copies, so callers can reuse a
    /// blocker's last output when it is unchanged.
    pub fn fingerprint(&self, target: usize, extras: &[Extra]) -> u64 {
        self.fingerprinted(target, extras).0
    }

    /// The fingerprint of `target`'s output, and the rules that other blockers'
    /// exceptions copy into it, which the output is compiled from.
    fn fingerprinted(&self, target: usize, extras: &[Extra]) -> (u64, &[Rule]) {
        let replicated = self.replicated(target);
        (self.fingerprint_of(target, extras, replicated), replicated)
    }

    fn fingerprint_of(&self, target: usize, extras: &[Extra], replicated: &[Rule]) -> u64 {
        let mut h = DefaultHasher::new();
        crate::OUTPUT_VERSION.hash(&mut h);
        format!("{:?}{:?}", self.opts, self.cosmetics).hash(&mut h);
        // Which blocks this blocker holds follows from the wide blocker.
        self.wide.hash(&mut h);
        self.targets[target].slot.hash(&mut h);
        self.segment_list(target).hash(&mut h);
        for (list, spec) in self.lists.iter().enumerate() {
            let assignment = self.assigned(target, list);
            // A blocker holds blocks from every list some blocker compiles.
            let gains = self.wide.as_ref().is_some_and(|w| w.selected[list]);
            let whole = assignment.is_some() || self.parsed[list].has_affinity;
            if whole || gains {
                if whole {
                    self.text_hashes[list].hash(&mut h);
                } else {
                    for p in self.parsed[list].records().filter(|p| !p.shared && self.holds(target, list, p)) {
                        self.line(list, p).hash(&mut h);
                    }
                }
                (list, spec.trusted, &spec.id).hash(&mut h);
                format!("{:?}", spec.scope).hash(&mut h);
                spec.blocks.hash(&mut h);
                assignment.map(|a| a.shard).hash(&mut h);
                let owned = &self.duplicates[target][list];
                let sum = owned
                    .iter()
                    .fold(0u64, |acc, id| acc.wrapping_add(hash(id)));
                (owned.len(), sum).hash(&mut h);
            }
        }
        // The rule's Debug text, hashed as it is written: the same bytes as
        // `format!("{rule:?}").hash`, without a string per rule.
        for rule in replicated {
            let mut text = HashText(&mut h);
            std::fmt::Write::write_fmt(&mut text, format_args!("{rule:?}")).expect("hash");
            h.write_u8(0xff);
        }
        for extra in extras {
            (&extra.text, extra.trusted, extra.every_blocker).hash(&mut h);
        }
        h.finish()
    }

    pub fn compile_target(&self, target: usize, extras: &[Extra]) -> TargetOutput {
        self.compile_unless(target, extras, None)
            .expect("nothing known, so the blocker compiles")
    }

    /// `compile_target`, except that when `known` is this blocker's fingerprint
    /// for these arguments, nothing is compiled and the result is None.
    pub fn compile_unless(&self, target: usize, extras: &[Extra], known: Option<u64>) -> Option<TargetOutput> {
        let (fingerprint, replicated) = self.fingerprinted(target, extras);
        if known == Some(fingerprint) {
            return None;
        }
        if let Some(output) = self.take_pack_output(target, fingerprint) {
            return Some(output);
        }
        Some(self.compile_with(target, extras, fingerprint, replicated))
    }

    /// The blocker `pack` compiled for `target` at `fingerprint`, taken out of
    /// the kept outputs: it is returned once, and the next call compiles.
    fn take_pack_output(&self, target: usize, fingerprint: u64) -> Option<TargetOutput> {
        let mut kept = self.pack_outputs.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = kept.get_mut(target)?;
        if slot.as_ref()?.0 != fingerprint {
            return None;
        }
        slot.take().map(|(_, output)| output)
    }

    /// `target`'s blocker compiled from its lists and `extras`, given the
    /// `fingerprint` and replicated rules `fingerprinted` returned for them.
    fn compile_with(&self, target: usize, extras: &[Extra], fingerprint: u64, replicated: &[Rule]) -> TargetOutput {
        crate::cancel::check();
        let segment_list = self.segment_list(target);
        let scans = self.scans(target);

        let mut stats = Stats::default();
        let mut admitted = BTreeMap::new();
        let mut seen = FxHashSet::default();
        let mut has_rules = false;
        let mut ctx = NetworkContext::default();
        let mut others = Others::default();
        // Network rules come in units: one range of records per list, then the
        // replicated and extra rules.
        for (list, scan) in scans.into_iter().enumerate() {
            if scan.takes {
                has_rules = true;
                stats.merge(&self.parsed[list].stats);
                let count = admitted.entry(self.lists[list].id.clone()).or_insert(0u64);
                for id in scan.admitted {
                    if seen.insert(id) {
                        *count += 1;
                    }
                }
            }
            ctx.merge(scan.ctx);
            others.cosmetic.extend(scan.others.cosmetic);
            others.scriptlets.extend(scan.others.scriptlets);
        }
        let units = self.record_units();
        let mut tail = Vec::new();
        for rule in replicated {
            match rule {
                Rule::Network(r) => {
                    ctx.add(r);
                    tail.push((**r).clone());
                }
                Rule::Cosmetic(r) => others.cosmetic.push(r.clone()),
                Rule::Scriptlet(r) => others.scriptlets.push(r.clone()),
            }
        }
        for (i, extra) in extras.iter().enumerate() {
            let mut extra_stats = Stats::default();
            for rule in parse_list(
                &extra.text,
                (self.lists.len() + i) as u32,
                extra.trusted,
                &mut extra_stats,
            ) {
                // Route every_blocker rules to a single owning slot when wide packing
                // is active: network blocks to their wide holder, cosmetic hides to
                // cosmetic_target (so network slots stay barrier-eligible and empty
                // slots stay empty), and scriptlets once to the wide target.
                if extra.every_blocker {
                    if let Some(w) = self.wide.as_ref() {
                        match &rule {
                            Rule::Network(_) if !is_shared(&rule) => {
                                if w.holder(Route::of(&rule), identity(raw(&rule))) != target {
                                    continue;
                                }
                            }
                            Rule::Cosmetic(c) if !c.exception => {
                                let cosmetic_owner = w.cosmetic_target.unwrap_or_else(|| {
                                    (0..self.targets.len())
                                        .find(|&t| t != w.target && !w.rest.contains(&t))
                                        .unwrap_or(w.target)
                                });
                                if cosmetic_owner != target {
                                    continue;
                                }
                            }
                            Rule::Scriptlet(_) => {
                                if w.target != target {
                                    continue;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                match self.cosmetic_scoped(rule) {
                    Some(Rule::Network(r)) => {
                        ctx.add(&r);
                        tail.push(*r);
                    }
                    Some(Rule::Cosmetic(r)) => others.cosmetic.push(r),
                    Some(Rule::Scriptlet(r)) => others.scriptlets.push(r),
                    None => {}
                }
            }
            stats.merge(&extra_stats);
        }
        // Empty slot fast path: skip unit dispatch, arena setup, and thread work
        // when this target carries no blocks, hides, or scriptlets (exceptions alone
        // cannot cancel rules in another blocker, and active blockers already emit
        // runtime page exceptions).
        if !has_rules
            && !tail.iter().any(|r| !r.exception)
            && !others.cosmetic.iter().any(|c| !c.exception)
            && others.scriptlets.is_empty()
        {
            return TargetOutput {
                output: CompileOutput {
                    webkit: WebkitJson::default(),
                    runtime: Vec::new(),
                    stats,
                },
                admitted,
                fingerprint,
            };
        }
        let has_cosmetic_hides = others.cosmetic.iter().any(|r| !r.exception);
        let admitted_total: u64 = admitted.values().sum::<u64>() + tail.len() as u64;
        let use_barrier = !has_cosmetic_hides
            && self.opts.safari.at_least(15, 0)
            && admitted_total >= 8;
        // The rules are held through the compile; spare capacity would be too.
        others.cosmetic.shrink_to_fit();
        others.scriptlets.shrink_to_fit();
        // The segment's ignore rules also cancel hides before them on its
        // excluded sites. It cannot lead the hides instead: a hide exception
        // applies to every load of its page and would lift the segment's
        // blocks. Dropping the segment wherever a hide can fire would drop it
        // in nearly every blocker and bring back #925.
        // #925: the segment's blocks lead the network rules, then one ignore
        // rule per excluded site; the exceptions after them can lift those
        // blocks. Hides and their exceptions come before all of them.
        let mut seen = Seen::default();
        let front = segment_list.map(|list| {
            // The blocker's context, so every `$badfilter` it holds applies.
            let segment = |_| {
                let plain = self.parsed[list].records().filter(|p| p.plain && self.keeps(target, list, p));
                plain.filter_map(|p| match self.rule(list, p) {
                    Rule::Network(r) => Some(*r),
                    _ => None,
                })
                .collect()
            };
            let front = compile_blocker(
                &ctx,
                1,
                segment,
                Others::default(),
                &self.opts,
                Stats::default(),
                &mut seen,
                &WebkitJson::default(),
                use_barrier,
            )
            .webkit;
            let ignores = ignore_rules(&self.lists[list].scope.exclude);
            WebkitJson::join([&front, &WebkitJson::from_rules(&ignores)])
        });
        let tail = Mutex::new(Some(tail));
        let output = compile_blocker(
            &ctx,
            units.len() + 1,
            |unit| match units.get(unit) {
                Some(unit) => self.network_unit(&ctx, target, unit, segment_list),
                None => tail.lock().expect("tail lock").take().expect("tail unit once"),
            },
            others,
            &self.opts,
            stats,
            &mut seen,
            &front.unwrap_or_default(),
            use_barrier,
        );
        TargetOutput {
            output,
            admitted,
            fingerprint,
        }
    }

    /// #925: the largest list of this blocker with excluded sites, plain
    /// blocks, and no #681 duplicates compiles its plain blocks unconditioned,
    /// then one ignore rule per excluded site. Only one list per blocker can: a
    /// second ignore would cancel the first list's blocks.
    fn segment_list(&self, target: usize) -> Option<usize> {
        (0..self.lists.len())
            .filter(|&l| {
                let scope = &self.lists[l].scope;
                !scope.exclude.is_empty()
                    && scope.exclude.iter().all(|s| can_ignore_site(s))
                    && scope.only.is_none()
                    && !self.parsed[l].has_affinity
                    && self.duplicates[target][l].is_empty()
                    && self.parsed[l].records().any(|p| p.plain && self.keeps(target, l, p))
            })
            .max_by_key(|&l| self.parsed[l].count())
    }

    fn cosmetic_scoped(&self, mut rule: Rule) -> Option<Rule> {
        let Rule::Cosmetic(r) = &mut rule else {
            return Some(rule);
        };
        if !self.cosmetics.generic && !r.exception && r.domains.include.is_empty() {
            return None;
        }
        if self.cosmetics.sites.is_empty() {
            return Some(rule);
        }
        let restricted = restrict(&r.domains, &self.cosmetics.sites)?;
        narrow(&mut r.domains, &mut r.raw, restricted);
        Some(rule)
    }

    /// #836: the exceptions and `$badfilter`s this blocker does not hold, since
    /// Safari applies an exception only in its own blocker. Every blocker gets
    /// every one of them, held or copied, as a host exception can lift a block
    /// naming no host (`/ads.`, `||ads`); `prune` drops those no earlier rule
    /// can match. Affinity still decides where a rule is held.
    fn replicated(&self, target: usize) -> &[Rule] {
        self.replicated_cache[target]
            .get_or_init(|| self.compute_replicated(target))
            .as_slice()
    }

    fn compute_replicated(&self, target: usize) -> Vec<Rule> {
        // An empty slot holding no blocks, no cosmetics, and no assigned lists
        // has nothing for replicated exceptions to cancel.
        let target_has_any_rules = !self.targets[target].lists.is_empty()
            || self.parsed.iter().any(|p| p.has_affinity)
            || self.wide.as_ref().is_some_and(|w| {
                w.target == target
                    || w.cosmetic_target == Some(target)
                    || w.rest.contains(&target)
                    || w.split.iter().any(|&(t, _)| t == target)
                    || w.shares.as_ref().is_some_and(|s| s.iter().any(|&(t, _)| t == target))
            });
        if !target_has_any_rules {
            return Vec::new();
        }
        // Only slots that can hold cosmetic hides need `#@#` cosmetic exceptions.
        let needs_cosmetic_exceptions = self.wide.as_ref().map_or(true, |w| {
            w.cosmetic_target.is_none()
                || w.cosmetic_target == Some(target)
                || self.parsed.iter().any(|p| p.has_affinity)
        });
        let units = self.record_units();
        // Records are read per range, in parallel; the `seen` check that makes
        // each rule count once runs after, in order.
        let candidates = parallel_indices(units.len(), |u| {
            let Unit { list, chunk, range } = &units[u];
            let (list, chunk) = (*list, *chunk);
            let mut found: Vec<(u64, Rule)> = Vec::new();
            for p in self.parsed[list].chunks[chunk][range.clone()]
                .iter()
                .filter(|p| {
                    p.shared
                        && (needs_cosmetic_exceptions || !p.cosmetic)
                        && !self.holds(target, list, p)
                })
            {
                let mut scoped_rules = Vec::new();
                scoped(self.rule(list, p), &self.lists[list].scope, &mut scoped_rules);
                for rule in scoped_rules {
                    match &rule {
                        Rule::Cosmetic(r) if r.exception && needs_cosmetic_exceptions => {
                            found.push((identity(&r.raw), rule))
                        }
                        Rule::Network(r) if r.exception || r.badfilter => {
                            found.push((identity(&r.raw), rule))
                        }
                        _ => {}
                    }
                }
            }
            found
        });
        let mut seen = FxHashSet::default();
        let mut out = Vec::new();
        for (id, rule) in candidates.into_iter().flatten() {
            if !seen.insert(id) {
                continue;
            }
            match rule {
                Rule::Cosmetic(_) => {
                    if let Some(rule) = self.cosmetic_scoped(rule) {
                        out.push(rule);
                    }
                }
                rule => out.push(rule),
            }
        }
        out
    }
}

/// Bytes of list text one thread parses at a time. Chunks end at line ends.
const PARSE_CHUNK: usize = 1 << 20;

/// The records of `list`. Each rule is parsed again from its line when a
/// blocker needs it (`Plan::rule`), with the list's index, so the index is not
/// needed here.
fn parse(list: &ListSpec, text: &str) -> ParsedList {
    parse_chunked(list, text, PARSE_CHUNK)
}

/// `parse` with chunks of about `chunk_bytes`, parsed in parallel. The records,
/// line numbers, and stats are the same whatever the chunk size.
fn parse_chunked(list: &ListSpec, text: &str, chunk_bytes: usize) -> ParsedList {
    let spans = line_spans(text, chunk_bytes);
    // Check once per file instead of rescanning the full file per span.
    let has_affinity_marker = text.contains(AFFINITY);
    // An affinity block's types carry from one line to the next, so each span
    // starts in the block the lines before it leave open.
    let mut open = None;
    let opens: Vec<Option<u8>> = spans
        .iter()
        .map(|(range, _, _)| {
            let start = open;
            if has_affinity_marker {
                open = text[range.clone()].lines().filter_map(affinity_directive).last().unwrap_or(open);
            }
            start
        })
        .collect();
    let parse = |i: usize| parse_lines(list, text, spans[i].0.clone(), spans[i].1, spans[i].2, opens[i]);
    let parts = if spans.len() == 1 { vec![parse(0)] } else { parallel_indices(spans.len(), parse) };
    let mut merged = ParsedList {
        chunks: Vec::with_capacity(parts.len()),
        has_affinity: false,
        has_directive: false,
        stats: Stats::default(),
    };
    for part in parts {
        merged.has_affinity |= part.has_affinity;
        merged.has_directive |= part.has_directive;
        merged.stats.merge(&part.stats);
        merged.chunks.extend(part.chunks);
    }
    merged
}

/// Byte ranges of `text` of about `chunk_bytes` each, ending after a newline,
/// with `(byte_range, lines_before, line_count)`.
pub(crate) fn line_spans(text: &str, chunk_bytes: usize) -> Vec<(Range<usize>, u32, usize)> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let (mut start, mut lines_before) = (0, 0u32);
    loop {
        let end = if bytes.len() - start <= chunk_bytes {
            bytes.len()
        } else {
            memchr::memchr(b'\n', &bytes[start + chunk_bytes..])
                .map_or(bytes.len(), |at| start + chunk_bytes + at + 1)
        };
        let newlines = memchr::memchr_iter(b'\n', &bytes[start..end]).count();
        let line_count = newlines + usize::from(end > start && bytes[end - 1] != b'\n');
        spans.push((start..end, lines_before, line_count));
        lines_before += newlines as u32;
        start = end;
        if start == bytes.len() {
            return spans;
        }
    }
}

/// The records of the lines of `list.text` in `span`, whose first line is
/// number `lines_before + 1` and in the affinity block `affinity`.
fn parse_lines(
    list: &ListSpec,
    full: &str,
    span: Range<usize>,
    lines_before: u32,
    line_count: usize,
    mut affinity: Option<u8>,
) -> ParsedList {
    let text = &full[span];
    let mut stats = Stats::default();
    // Sized up front: growing it would leave the old buffers behind.
    let mut rules = Vec::with_capacity(line_count);
    let mut has_affinity = false;
    let mut has_directive = false;
    // Lines are parsed one at a time so affinity blocks can be tracked.
    for (n, line) in text.lines().enumerate() {
        if let Some(types) = affinity_directive(line) {
            has_affinity = true;
            affinity = types;
            continue;
        }
        if line.trim().starts_with("!#") {
            has_directive = true;
        }
        let offset = line.as_ptr() as usize - full.as_ptr() as usize;
        let line_no = lines_before + n as u32 + 1;
        let source = SourceRef { list: 0, line: line_no };
        if let Some(rule) = parse_one(line, source, list.trusted, &mut stats) {
            if !list.blocks && is_ruleset_block(&rule) {
                continue;
            }
            let in_context = matches!(&rule, Rule::Network(r) if NetworkContext::holds(r));
            rules.push(Parsed {
                offset,
                line: line_no,
                identity: identity_in_scope(raw(&rule), &list.scope),
                shared: is_shared(&rule),
                network: matches!(&rule, Rule::Network(_)),
                cosmetic: matches!(&rule, Rule::Cosmetic(_)),
                in_context,
                plain: is_plain_block(&rule),
                route: Route::of(&rule),
                affinity,
            });
        }
    }
    // Capacity past the records would stay in the cache.
    rules.shrink_to_fit();
    ParsedList {
        chunks: vec![rules],
        has_affinity,
        has_directive,
        stats,
    }
}

const AFFINITY: &str = "!#safari_cb_affinity";

/// The affinity types a `!#safari_cb_affinity(...)` line opens, when `line` is one.
fn affinity_directive(line: &str) -> Option<Option<u8>> {
    let rest = line.trim().strip_prefix(AFFINITY)?;
    Some(rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')).and_then(affinity_mask))
}

/// AdGuard's content blocker types: general, privacy, social, other, custom, security.
fn affinity_mask(names: &str) -> Option<u8> {
    let mask = names.split(',').fold(0u8, |mask, name| {
        mask | match name.trim() {
            "general" => 1,
            "privacy" => 2,
            "social" => 4,
            "other" => 8,
            "custom" => 16,
            "security" => 32,
            "all" => 63,
            _ => 0,
        }
    });
    (mask != 0).then_some(mask)
}

/// The affinity types of a Safe Guard blocker slot.
fn slot_types(slot: u8) -> u8 {
    match slot {
        1 => 1,
        2 => 2,
        3 => 4 | 32,
        4 => 8,
        5 => 16,
        _ => 8,
    }
}

fn raw(rule: &Rule) -> &str {
    match rule {
        Rule::Network(r) => &r.raw,
        Rule::Cosmetic(r) => &r.raw,
        Rule::Scriptlet(r) => &r.raw,
    }
}

fn is_shared(rule: &Rule) -> bool {
    match rule {
        Rule::Network(r) => r.exception || r.badfilter,
        Rule::Cosmetic(r) => r.exception,
        Rule::Scriptlet(r) => r.exception,
    }
}

fn hash<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Identity of a rule line: hostnames and non-regex patterns compare
/// case-insensitively (SafeGuard's `FilterRuleAnalysis.ruleIdentity`).
fn identity(raw: &str) -> u64 {
    let raw = raw.trim();
    let (head, lower, tail) = if let Some((at, _)) = crate::parse::cosmetic::find_marker(raw) {
        let (domains, rest) = raw.split_at(at);
        if domains.contains('/') {
            return hash(raw);
        }
        ("", domains, rest)
    } else {
        let body = raw.strip_prefix("@@").unwrap_or(raw);
        let dollar = body.find('$').unwrap_or(body.len());
        let (pattern, options) = body.split_at(dollar);
        let case_sensitive = options
            .split(',')
            .any(|o| o.trim_start_matches('$') == "match-case");
        if pattern.starts_with('/') || case_sensitive {
            return hash(raw);
        }
        (&raw[..raw.len() - body.len()], pattern, options)
    };
    // `hash` of `head + lower.to_ascii_lowercase() + tail`, without building it.
    let mut hasher = DefaultHasher::new();
    hasher.write(head.as_bytes());
    let mut buf = [0u8; 64];
    for chunk in lower.as_bytes().chunks(buf.len()) {
        let buf = &mut buf[..chunk.len()];
        buf.copy_from_slice(chunk);
        buf.make_ascii_lowercase();
        hasher.write(buf);
    }
    hasher.write(tail.as_bytes());
    hasher.write_u8(0xff);
    hasher.finish()
}

/// Lists with different site scopes compile one rule differently, so the
/// scope is part of the identity used for #681 and shards.
fn identity_in_scope(raw: &str, scope: &SiteScope) -> u64 {
    let id = identity(raw);
    if scope.is_empty() {
        id
    } else {
        hash(&(id, &scope.exclude, &scope.only))
    }
}

/// A site as a domain matcher: `name.*` is an entity.
fn matcher(site: &str) -> DomainMatcher {
    match site.strip_suffix(".*") {
        Some(name) => DomainMatcher::Entity(name.to_string()),
        None => DomainMatcher::Hostname(site.to_string()),
    }
}

/// `None` for a regex or ancestor, which name no site to narrow.
fn site(m: &DomainMatcher) -> Option<String> {
    matches!(m, DomainMatcher::Hostname(_) | DomainMatcher::Entity(_)).then(|| m.text())
}

/// Whether `host` matches everything `site` does. `name.*` covers each
/// `name.<ending>` and its subdomains; a plain host never covers a pattern.
fn covers(host: &str, site: &str) -> bool {
    if crate::host_within(site, host) {
        return true;
    }
    let Some(name) = host.strip_suffix(".*") else {
        return false;
    };
    let name = format!(".{name}.");
    let dotted = format!(".{site}");
    if site.ends_with(".*") {
        dotted.ends_with(&format!("{name}*"))
    } else {
        dotted
            .find(&name)
            .is_some_and(|at| at + name.len() < dotted.len())
    }
}


struct Restricted {
    list: DomainList,
    /// Excluded sites that are subdomains of a kept include; the include still
    /// matches them, so they need their own handling (#767).
    uncovered: Vec<DomainMatcher>,
}

/// Narrows a domain list so it never matches an excluded site, and (with
/// `only`) matches nothing outside the selected sites. `None` when nothing is
/// left. Safe Guard's FilterListSiteExclusion.restrictDomainList.
fn restrict(domains: &DomainList, scope: &SiteScope) -> Option<Restricted> {
    let positives: Vec<String> = domains.include.iter().filter_map(site).collect();
    let regex_includes: Vec<DomainMatcher> = domains
        .include
        .iter()
        .filter(|m| site(m).is_none())
        .cloned()
        .collect();
    let negated: Vec<String> = domains.exclude.iter().filter_map(site).collect();
    if let Some(only) = &scope.only {
        let mut intersection: Vec<String> = Vec::new();
        for s in only {
            if positives.is_empty() && regex_includes.is_empty() {
                intersection.push(s.clone());
            }
            for host in &positives {
                if covers(host, s) {
                    intersection.push(s.clone());
                } else if covers(s, host) {
                    intersection.push(host.clone());
                }
            }
        }
        intersection.sort();
        intersection.dedup();
        if intersection.is_empty() {
            return None;
        }
        let narrowed = DomainList {
            include: intersection.iter().map(|s| matcher(s)).collect(),
            exclude: domains.exclude.clone(),
        };
        let mut exclude = scope.exclude.clone();
        exclude.extend(negated);
        return restrict(
            &narrowed,
            &SiteScope {
                exclude,
                only: None,
            },
        );
    }
    if positives.is_empty() && regex_includes.is_empty() {
        let mut list = domains.clone();
        for s in &scope.exclude {
            if !negated.iter().any(|n| covers(n, s)) {
                list.exclude.push(matcher(s));
            }
        }
        return Some(Restricted {
            list,
            uncovered: Vec::new(),
        });
    }
    let kept: Vec<String> = positives
        .iter()
        .filter(|h| !scope.exclude.iter().any(|s| covers(s, h)))
        .cloned()
        .collect();
    if kept.is_empty() && regex_includes.is_empty() {
        return None;
    }
    let uncovered = scope
        .exclude
        .iter()
        .filter(|s| {
            kept.iter().any(|h| h != *s && covers(h, s)) && !negated.iter().any(|n| covers(n, s))
        })
        .map(|s| matcher(s))
        .collect();
    let mut include: Vec<DomainMatcher> = kept.iter().map(|s| matcher(s)).collect();
    include.extend(regex_includes);
    Some(Restricted {
        list: DomainList {
            include,
            exclude: domains.exclude.clone(),
        },
        uncovered,
    })
}

/// Gives a cosmetic or scriptlet rule its narrowed domains, in `raw` too so
/// the runtime engine applies the same scope as Safari.
fn narrow(domains: &mut DomainList, raw: &mut String, restricted: Restricted) {
    *domains = restricted.list;
    domains.exclude.extend(restricted.uncovered);
    *raw = with_domains(raw, domains);
}

/// Applies a list's site scope to one rule: zero rules when it no longer
/// applies anywhere, two when a block needs a companion exception for an
/// excluded subdomain of its scope (#767). A `$badfilter` names a filter, not
/// pages, so it stays as written and cancels the filter in any list's scope.
fn scoped(rule: Rule, scope: &SiteScope, out: &mut Vec<Rule>) {
    if scope.is_empty() || matches!(&rule, Rule::Network(r) if r.badfilter) {
        out.push(rule);
        return;
    }
    match rule {
        Rule::Network(mut r) => {
            let Some(restricted) = restrict(&r.from, scope) else {
                return;
            };
            let companion = (!restricted.uncovered.is_empty() && !r.exception)
                .then(|| NetworkRule {
                    exception: true,
                    important: false,
                    from: DomainList {
                        include: restricted.uncovered,
                        exclude: Vec::new(),
                    },
                    ..r.as_ref().clone()
                });
            r.from = restricted.list;
            // An important block would outrank its companion; the user's
            // exclusion wins over `important`.
            r.important &= companion.is_none();
            for mut r in std::iter::once(*r).chain(companion) {
                r.raw = restate(&r);
                out.push(Rule::Network(Box::new(r)));
            }
        }
        Rule::Cosmetic(mut r) => {
            let Some(restricted) = restrict(&r.domains, scope) else {
                return;
            };
            narrow(&mut r.domains, &mut r.raw, restricted);
            out.push(Rule::Cosmetic(r));
        }
        Rule::Scriptlet(mut r) => {
            let Some(restricted) = restrict(&r.domains, scope) else {
                return;
            };
            narrow(&mut r.domains, &mut r.raw, restricted);
            out.push(Rule::Scriptlet(r));
        }
    }
}

/// A block Safari enforces natively with no positive page domain, which an
/// ignore rule placed after it can cancel for excluded sites (#925).
/// What decides the blocker of a rule (`Wide`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// The list's assignment and the rule's identity.
    Identity,
    /// A block or exception anchored at a whole host, with the hash of the
    /// host's registrable domain. A block goes to the wide blocker when an
    /// exception names its site.
    Site(u64),
    /// A block not anchored at a whole host (`/ads/`, `||ads`, `||google.*^`),
    /// which can match a load that any exception matches.
    Wide,
}

impl Route {
    fn of(rule: &Rule) -> Route {
        let Rule::Network(r) = rule else {
            return Route::Identity;
        };
        // A page exception (`$document`, `$generichide`) names its page, not
        // the loads it lifts.
        if r.badfilter || !r.scope.is_empty() {
            return Route::Identity;
        }
        // `prune::anchor` reads the compiled filter the same way.
        let host = crate::compile::split_host(&r.pattern).filter(|(_, rest)| {
            rest.starts_with(['^', '/', ':', '?']) || rest.is_empty() && r.pattern.right_anchored
        });
        // A public suffix (`||com/ads.js`) is every site under it.
        match host.as_ref().and_then(|(host, _)| crate::registrable_domain(host)) {
            Some(site) => Route::Site(hash(site)),
            None if r.exception => Route::Identity,
            None => Route::Wide,
        }
    }
}

fn is_plain_block(rule: &Rule) -> bool {
    // Explicit `$document` blocks are excluded so they stay in Phase 3
    // post-barrier tiers when the `top-document` barrier is active.
    const NATIVE: ResourceTypes = ResourceTypes::SCRIPT
        .union(ResourceTypes::IMAGE)
        .union(ResourceTypes::CSS)
        .union(ResourceTypes::XHR)
        .union(ResourceTypes::FRAME)
        .union(ResourceTypes::PING)
        .union(ResourceTypes::MEDIA)
        .union(ResourceTypes::FONT)
        .union(ResourceTypes::WEBSOCKET)
        .union(ResourceTypes::OTHER);
    let Rule::Network(r) = rule else { return false };
    !r.exception
        && !r.badfilter
        && !r.important
        && r.action == NetworkAction::Block
        && r.from.include.is_empty()
        && r.to.is_empty()
        && r.denyallow.is_empty()
        && r.method.include.is_empty()
        && r.method.exclude.is_empty()
        && r.runtime_only_options.is_empty()
        && r.scope.is_empty()
        && matches!(r.party, Party::Any | Party::First | Party::Third)
        && NATIVE.contains(r.types)
        && NATIVE.contains(r.negated_types)
}

fn can_ignore_site(site: &str) -> bool {
    match site.strip_suffix(".*") {
        Some(name) => domain_top_url(&DomainMatcher::Entity(name.into())).is_some(),
        None => true,
    }
}

/// Batches the ignore rules that lift a #925 segment on excluded sites into at
/// most two rules (one `if-domain` array for hosts, one `if-top-url` array for
/// entities).
fn ignore_rules(sites: &[String]) -> Vec<WkRule> {
    let mut hosts = Vec::new();
    let mut top_urls = Vec::new();
    for site in sites {
        match site.strip_suffix(".*") {
            Some(name) => {
                if let Some(urls) = domain_top_url(&DomainMatcher::Entity(name.into())) {
                    top_urls.extend(urls);
                }
            }
            None => hosts.push(format!("*{site}")),
        }
    }
    let mut out = Vec::new();
    if !hosts.is_empty() {
        crate::compile::cosmetic::dedup_star_domains(&mut hosts);
        out.push(WkRule {
            trigger: WkTrigger {
                url_filter: ".*".into(),
                if_domain: Some(hosts),
                ..Default::default()
            },
            action: WkAction::IgnorePreviousRules,
        });
    }
    if !top_urls.is_empty() {
        top_urls.sort_unstable();
        top_urls.dedup();
        out.push(WkRule {
            trigger: WkTrigger {
                url_filter: ".*".into(),
                if_top_url: Some(top_urls),
                ..Default::default()
            },
            action: WkAction::IgnorePreviousRules,
        });
    }
    out
}

impl Stats {
    pub(crate) fn merge(&mut self, other: &Stats) {
        self.lines += other.lines;
        self.rules += other.rules;
        for (reason, n) in &other.dropped {
            *self.dropped.entry(reason.clone()).or_default() += n;
        }
    }
}

#[cfg(test)]
mod tests;


#[cfg(test)]
mod ruleset_block_tests {
    use super::*;

    #[test]
    fn list_without_blocks_keeps_exceptions_cosmetics_and_popups() {
        let spec = ListSpec {
            id: "l".into(),
            text: String::new(),
            path: None,
            cache_key: None,
            trusted: false,
            scope: SiteScope::default(),
            blocks: false,
        };
        let text = "||ads.example^\n@@||ok.example^\nexample.com##.ad\n||pop.example^$popup\n";
        let parsed = parse_lines(&spec, text, 0..text.len(), 0, 4, None);
        let kept: Vec<&str> = parsed.chunks[0].iter().map(|p| text[p.offset..].lines().next().unwrap()).collect();
        assert_eq!(kept, ["@@||ok.example^", "example.com##.ad", "||pop.example^$popup"]);
    }
}
