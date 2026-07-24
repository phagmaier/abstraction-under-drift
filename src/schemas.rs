//! Reproducibility metadata, version constants, and validated run records (§1.4).
//!
//! Section 1.4 of the implementation checklist requires deterministic,
//! hash-pinned identifiers for every artefact that could affect experimental
//! results.  Nothing here participates in the search; it exists so that a run's
//! outputs can be traced back to the exact code, configuration, and benchmark
//! that produced them.
//!
//! # Canonical serialization
//!
//! Config and manifest hashes are taken over [`canonical_config_serialization`],
//! which reproduces Python's `json.dumps(obj, sort_keys=True,
//! ensure_ascii=False)` byte for byte — keys sorted, `", "` between items, `": "`
//! after keys.  Hashes computed by the Python implementation therefore compare
//! equal to hashes computed here.  [`ConfigValue`] is the small JSON-shaped value
//! type used to feed it; the crate deliberately carries no serde dependency, so
//! the writer is hand-rolled for the same reason
//! [`crate::operators::library_pricing_signature`] is.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::errors::{JsonError, SchemaError};
use crate::operators::json_string;

// ---------------------------------------------------------------------------
// 1.4  Version constants
// ---------------------------------------------------------------------------

/// Base DSL version string.
///
/// Increment the minor version whenever the language of Boolean expressions
/// changes (new operators, changed arities, removed forms, ...).  The patch
/// component is reserved for doc / comment changes that do not affect semantics.
pub const DSL_VERSION: &str = "0.1.0";

/// Enumeration-order version string.
///
/// Must be incremented whenever the canonical enumeration order — the sequence
/// in which programs are visited by [`crate::enumerator`] — changes, even if the
/// DSL itself is unchanged.
pub const ENUMERATION_ORDER_VERSION: &str = "1.0.0";

/// Schema version for all serialised output files (JSON, YAML, ...).
///
/// Bump the major version on breaking changes, minor on additive changes, patch
/// on clarifications that do not affect machine-readability.
pub const SCHEMA_VERSION: &str = "1.1.0";

// ---------------------------------------------------------------------------
// 1.4  Repository provenance
// ---------------------------------------------------------------------------

static REPO_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Absolute path to the repository root (cached after the first call).
///
/// Resolved from `CARGO_MANIFEST_DIR`, which Cargo bakes in at compile time and
/// which points at the directory holding `Cargo.toml`.
pub fn repo_root() -> &'static Path {
    REPO_ROOT.get_or_init(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// Full SHA of the current Git `HEAD`.
///
/// Returns the empty string when called outside a Git repository (or when `git`
/// is not installed) so that runs in ephemeral environments do not crash — the
/// same fallback the Python implementation takes.  [`RunRecord::new`] is where an
/// empty commit is rejected, so provenance is still enforced at record time.
pub fn git_commit_hash() -> String {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo_root())
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// 1.4  Canonical serialization and hashing
// ---------------------------------------------------------------------------

/// A JSON-shaped configuration value.
///
/// [`ConfigValue::Map`] is a [`BTreeMap`], so key ordering is sorted by
/// construction — that *is* Python's `sort_keys=True`, applied recursively.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<ConfigValue>),
    Map(BTreeMap<String, ConfigValue>),
}

impl ConfigValue {
    /// Build a [`ConfigValue::Map`] from any iterator of key/value pairs.
    pub fn map<K: Into<String>, I: IntoIterator<Item = (K, ConfigValue)>>(entries: I) -> Self {
        ConfigValue::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// Build a [`ConfigValue::Str`] without an explicit `.to_owned()` at the call site.
    pub fn str(value: impl Into<String>) -> Self {
        ConfigValue::Str(value.into())
    }

    /// Build a [`ConfigValue::List`] of integers without a cast at every element.
    pub fn ints<I: IntoIterator<Item = i64>>(values: I) -> Self {
        ConfigValue::List(values.into_iter().map(ConfigValue::Int).collect())
    }

    /// Borrow the map entries, or `None` if this is not a [`ConfigValue::Map`].
    pub fn as_map(&self) -> Option<&BTreeMap<String, ConfigValue>> {
        match self {
            ConfigValue::Map(entries) => Some(entries),
            _ => None,
        }
    }

    /// Borrow the list items, or `None` if this is not a [`ConfigValue::List`].
    pub fn as_list(&self) -> Option<&[ConfigValue]> {
        match self {
            ConfigValue::List(items) => Some(items),
            _ => None,
        }
    }

    /// Borrow the string contents, or `None` if this is not a [`ConfigValue::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            ConfigValue::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The integer value, or `None` if this is not a [`ConfigValue::Int`].
    pub fn as_int(&self) -> Option<i64> {
        match self {
            ConfigValue::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// The numeric value as `f64`, accepting either an integer or a float.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            ConfigValue::Int(i) => Some(*i as f64),
            ConfigValue::Float(f) => Some(*f),
            _ => None,
        }
    }

    fn write_json(&self, out: &mut String, item_separator: &str, key_separator: &str) {
        match self {
            ConfigValue::Null => out.push_str("null"),
            ConfigValue::Bool(true) => out.push_str("true"),
            ConfigValue::Bool(false) => out.push_str("false"),
            ConfigValue::Int(i) => {
                let _ = write!(out, "{i}");
            }
            // `{:?}` is the shortest representation that round-trips, matching
            // Python's `repr` for floats (`1.0` stays `1.0`, not `1`).
            ConfigValue::Float(f) => {
                let _ = write!(out, "{f:?}");
            }
            ConfigValue::Str(s) => out.push_str(&json_string(s)),
            ConfigValue::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(item_separator);
                    }
                    item.write_json(out, item_separator, key_separator);
                }
                out.push(']');
            }
            ConfigValue::Map(entries) => {
                out.push('{');
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push_str(item_separator);
                    }
                    out.push_str(&json_string(key));
                    out.push_str(key_separator);
                    value.write_json(out, item_separator, key_separator);
                }
                out.push('}');
            }
        }
    }
}

/// Canonical, deterministic JSON serialization of `config`.
///
/// Keys are sorted recursively (a property of [`BTreeMap`]) and the separators
/// match Python's `json.dumps` defaults, so the output is byte-identical to the
/// reference implementation's and the hashes below compare equal across ports.
pub fn canonical_config_serialization(config: &ConfigValue) -> String {
    let mut out = String::new();
    config.write_json(&mut out, ", ", ": ");
    out
}

/// Canonical JSON with Python's *compact* separators, `(",", ":")`.
///
/// This is the spelling that [`crate::pricing`] and [`crate::mincost`] hash and
/// persist: `json.dumps(obj, sort_keys=True, separators=(",", ":"),
/// ensure_ascii=False)`.  It differs from [`canonical_config_serialization`] only
/// in whitespace, but the two are *not* interchangeable — a hash taken over one
/// never matches a hash taken over the other.
pub fn canonical_compact_json(value: &ConfigValue) -> String {
    let mut out = String::new();
    value.write_json(&mut out, ",", ":");
    out
}

/// SHA-256 of the compact canonical serialization of `value`.
pub fn compact_content_hash(value: &ConfigValue) -> String {
    hex_digest(canonical_compact_json(value).as_bytes())
}

/// SHA-256 of the canonical serialization of `config`.
pub fn compute_config_hash(config: &ConfigValue) -> String {
    hex_digest(canonical_config_serialization(config).as_bytes())
}

/// SHA-256 of a benchmark manifest.
///
/// The manifest goes through exactly the same canonical serialization as a
/// configuration object, so the two hashes are directly comparable in kind.
pub fn compute_benchmark_manifest_hash(manifest: &ConfigValue) -> String {
    hex_digest(canonical_config_serialization(manifest).as_bytes())
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        })
}

// ---------------------------------------------------------------------------
// 1.4  Minimal JSON reader
// ---------------------------------------------------------------------------

/// Parse a JSON document into a [`ConfigValue`].
///
/// Only enough of JSON to read back what this crate writes: no serde, matching
/// the hand-rolled writer above.  Object keys land in a [`BTreeMap`], so a
/// parsed document re-serialized through [`canonical_compact_json`] comes back
/// byte-identical to the canonical form regardless of the order the keys
/// appeared in the file — which is what makes content-hash verification on load
/// meaningful.
///
/// Integers stay [`ConfigValue::Int`] and only numbers carrying a `.`, `e`, or
/// `E` become [`ConfigValue::Float`], so integer tables survive a
/// write/read/hash round trip exactly.
pub fn parse_json(text: &str) -> Result<ConfigValue, JsonError> {
    let bytes = text.as_bytes();
    let mut position = 0;
    let value = parse_value(bytes, &mut position)?;
    skip_whitespace(bytes, &mut position);
    if position != bytes.len() {
        return Err(JsonError::TrailingInput { position });
    }
    Ok(value)
}

fn skip_whitespace(bytes: &[u8], position: &mut usize) {
    while *position < bytes.len() && bytes[*position].is_ascii_whitespace() {
        *position += 1;
    }
}

fn peek(bytes: &[u8], position: usize) -> Result<u8, JsonError> {
    bytes.get(position).copied().ok_or(JsonError::UnexpectedEnd)
}

fn expect(bytes: &[u8], position: &mut usize, byte: u8) -> Result<(), JsonError> {
    if peek(bytes, *position)? != byte {
        return Err(unexpected(bytes, *position));
    }
    *position += 1;
    Ok(())
}

fn unexpected(bytes: &[u8], position: usize) -> JsonError {
    JsonError::Unexpected {
        position,
        found: bytes[position] as char,
    }
}

fn parse_value(bytes: &[u8], position: &mut usize) -> Result<ConfigValue, JsonError> {
    skip_whitespace(bytes, position);
    match peek(bytes, *position)? {
        b'{' => parse_object(bytes, position),
        b'[' => parse_array(bytes, position),
        b'"' => Ok(ConfigValue::Str(parse_string(bytes, position)?)),
        b't' => parse_literal(bytes, position, "true", ConfigValue::Bool(true)),
        b'f' => parse_literal(bytes, position, "false", ConfigValue::Bool(false)),
        b'n' => parse_literal(bytes, position, "null", ConfigValue::Null),
        b'-' | b'0'..=b'9' => parse_number(bytes, position),
        _ => Err(unexpected(bytes, *position)),
    }
}

fn parse_literal(
    bytes: &[u8],
    position: &mut usize,
    word: &str,
    value: ConfigValue,
) -> Result<ConfigValue, JsonError> {
    if bytes[*position..].starts_with(word.as_bytes()) {
        *position += word.len();
        return Ok(value);
    }
    Err(unexpected(bytes, *position))
}

fn parse_object(bytes: &[u8], position: &mut usize) -> Result<ConfigValue, JsonError> {
    expect(bytes, position, b'{')?;
    let mut entries = BTreeMap::new();
    skip_whitespace(bytes, position);
    if peek(bytes, *position)? == b'}' {
        *position += 1;
        return Ok(ConfigValue::Map(entries));
    }
    loop {
        skip_whitespace(bytes, position);
        let key = parse_string(bytes, position)?;
        skip_whitespace(bytes, position);
        expect(bytes, position, b':')?;
        entries.insert(key, parse_value(bytes, position)?);
        skip_whitespace(bytes, position);
        match peek(bytes, *position)? {
            b',' => *position += 1,
            b'}' => {
                *position += 1;
                return Ok(ConfigValue::Map(entries));
            }
            _ => return Err(unexpected(bytes, *position)),
        }
    }
}

fn parse_array(bytes: &[u8], position: &mut usize) -> Result<ConfigValue, JsonError> {
    expect(bytes, position, b'[')?;
    let mut items = Vec::new();
    skip_whitespace(bytes, position);
    if peek(bytes, *position)? == b']' {
        *position += 1;
        return Ok(ConfigValue::List(items));
    }
    loop {
        items.push(parse_value(bytes, position)?);
        skip_whitespace(bytes, position);
        match peek(bytes, *position)? {
            b',' => *position += 1,
            b']' => {
                *position += 1;
                return Ok(ConfigValue::List(items));
            }
            _ => return Err(unexpected(bytes, *position)),
        }
    }
}

fn parse_string(bytes: &[u8], position: &mut usize) -> Result<String, JsonError> {
    expect(bytes, position, b'"')?;
    let mut out = String::new();
    loop {
        let byte = peek(bytes, *position)?;
        *position += 1;
        match byte {
            b'"' => return Ok(out),
            b'\\' => {
                let escape = peek(bytes, *position)?;
                *position += 1;
                match escape {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{8}'),
                    b'f' => out.push('\u{c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => out.push(parse_unicode_escape(bytes, position)?),
                    _ => {
                        return Err(JsonError::InvalidEscape {
                            position: *position - 1,
                        });
                    }
                }
            }
            // Multi-byte UTF-8 sequences: copy the whole code point verbatim.
            _ if byte < 0x80 => out.push(byte as char),
            _ => {
                let start = *position - 1;
                while *position < bytes.len() && bytes[*position] & 0xC0 == 0x80 {
                    *position += 1;
                }
                let text = std::str::from_utf8(&bytes[start..*position])
                    .map_err(|_| JsonError::InvalidEscape { position: start })?;
                out.push_str(text);
            }
        }
    }
}

fn parse_unicode_escape(bytes: &[u8], position: &mut usize) -> Result<char, JsonError> {
    let start = *position;
    let code = read_hex4(bytes, position)?;
    // A high surrogate must be followed by `\uXXXX` carrying its low half.
    if (0xD800..0xDC00).contains(&code) {
        if bytes.get(*position) != Some(&b'\\') || bytes.get(*position + 1) != Some(&b'u') {
            return Err(JsonError::InvalidEscape { position: start });
        }
        *position += 2;
        let low = read_hex4(bytes, position)?;
        if !(0xDC00..0xE000).contains(&low) {
            return Err(JsonError::InvalidEscape { position: start });
        }
        let combined = 0x1_0000 + ((code - 0xD800) << 10) + (low - 0xDC00);
        return char::from_u32(combined).ok_or(JsonError::InvalidEscape { position: start });
    }
    char::from_u32(code).ok_or(JsonError::InvalidEscape { position: start })
}

fn read_hex4(bytes: &[u8], position: &mut usize) -> Result<u32, JsonError> {
    let start = *position;
    let digits = bytes
        .get(start..start + 4)
        .ok_or(JsonError::UnexpectedEnd)?;
    let text =
        std::str::from_utf8(digits).map_err(|_| JsonError::InvalidEscape { position: start })?;
    let code =
        u32::from_str_radix(text, 16).map_err(|_| JsonError::InvalidEscape { position: start })?;
    *position += 4;
    Ok(code)
}

fn parse_number(bytes: &[u8], position: &mut usize) -> Result<ConfigValue, JsonError> {
    let start = *position;
    let mut is_float = false;
    if peek(bytes, *position)? == b'-' {
        *position += 1;
    }
    while let Some(&byte) = bytes.get(*position) {
        match byte {
            b'0'..=b'9' => {}
            b'.' | b'e' | b'E' => is_float = true,
            b'+' | b'-' if matches!(bytes[*position - 1], b'e' | b'E') => {}
            _ => break,
        }
        *position += 1;
    }
    let text = std::str::from_utf8(&bytes[start..*position]).unwrap_or_default();
    let invalid = || JsonError::InvalidNumber {
        position: start,
        text: text.to_owned(),
    };
    if is_float {
        return text
            .parse::<f64>()
            .map(ConfigValue::Float)
            .map_err(|_| invalid());
    }
    text.parse::<i64>()
        .map(ConfigValue::Int)
        .map_err(|_| invalid())
}

/// Direct dependencies whose versions are recorded in a run record.
///
/// Kept in sync with `[dependencies]` in `Cargo.toml`.  These are the *declared*
/// requirements; the exact resolved builds are pinned by `Cargo.lock`, which —
/// together with [`git_commit_hash`] — is the real reproducibility guarantee in
/// a Rust build.  The Python implementation had to interrogate the interpreter
/// at runtime because it had no equivalent lockfile-plus-commit pin.
pub const DECLARED_DEPENDENCIES: [(&str, &str); 2] = [("sha2", "0.11.0"), ("thiserror", "2.0.19")];

/// Key build dependencies and their versions, for the run record.
pub fn dependency_versions() -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    deps.insert(
        env!("CARGO_PKG_NAME").to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
    );
    for (name, version) in DECLARED_DEPENDENCIES {
        deps.insert(name.to_owned(), version.to_owned());
    }
    deps
}

// ---------------------------------------------------------------------------
// 1.4  Timestamps
// ---------------------------------------------------------------------------

/// Current UTC time as an RFC 3339 string, e.g. `"2026-07-19T12:34:56.123456Z"`.
///
/// Microsecond precision and a literal `Z` suffix, matching what the Python
/// implementation's `datetime.now(UTC)` serialises to.  Implemented directly on
/// [`SystemTime`] to keep the crate free of a calendar dependency.
pub fn utc_now_rfc3339() -> String {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format_unix_micros(since_epoch.as_secs() as i64, since_epoch.subsec_micros())
}

/// Format `seconds` since the Unix epoch plus `micros` as RFC 3339 UTC.
pub fn format_unix_micros(seconds: i64, micros: u32) -> String {
    let days = seconds.div_euclid(86_400);
    let secs_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

/// Convert a day count since 1970-01-01 into a proleptic-Gregorian `(y, m, d)`.
///
/// Howard Hinnant's `civil_from_days`, which is exact for the whole range of
/// [`i64`] days and needs no lookup tables.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    // Shift the epoch to 0000-03-01 so leap days land at the end of the cycle.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097; // 0..=146096
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153; // month index with March == 0
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

// ---------------------------------------------------------------------------
// 1.4  Run record
// ---------------------------------------------------------------------------

/// Length of a SHA-256 hex digest.
const HASH_HEX_LEN: usize = 64;

fn check_hash(field: &'static str, value: &str) -> Result<(), SchemaError> {
    if value.len() == HASH_HEX_LEN
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Ok(());
    }
    Err(SchemaError::InvalidHash {
        field,
        value: value.to_owned(),
    })
}

/// Everything an experiment run must record (§1.4).
///
/// Construct with [`RunRecord::new`], which enforces the invariants the Python
/// implementation expressed as pydantic validators; the struct itself is then a
/// plain immutable snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRecord {
    pub run_id: String,
    pub timestamp: String,
    pub code_commit: String,
    pub configuration_hash: String,
    pub benchmark_manifest_hash: String,
    pub dependency_versions: BTreeMap<String, String>,
    /// Every master and derived RNG seed used by benchmark construction, the
    /// continual policies, or the preregistered analysis. Keys are stable
    /// purpose names; values serialize as 16-digit hexadecimal strings so the
    /// full `u64` range survives JSON without signed-integer overflow.
    pub random_seeds: BTreeMap<String, u64>,

    // Derived / convenience fields -----------------------------------------
    pub dsl_version: String,
    pub enumeration_order_version: String,
    pub schema_version: String,
}

impl RunRecord {
    /// Build a validated run record, stamping the current UTC time.
    ///
    /// Rejects an empty `code_commit`, hashes that are not 64 lowercase hex
    /// characters, and an empty seed list.
    pub fn new(
        run_id: impl Into<String>,
        code_commit: impl Into<String>,
        configuration_hash: impl Into<String>,
        benchmark_manifest_hash: impl Into<String>,
        dependency_versions: BTreeMap<String, String>,
        random_seeds: BTreeMap<String, u64>,
    ) -> Result<Self, SchemaError> {
        Self::at(
            run_id,
            utc_now_rfc3339(),
            code_commit,
            configuration_hash,
            benchmark_manifest_hash,
            dependency_versions,
            random_seeds,
        )
    }

    /// [`RunRecord::new`] with an explicit timestamp, for replay and tests.
    #[allow(clippy::too_many_arguments)]
    pub fn at(
        run_id: impl Into<String>,
        timestamp: impl Into<String>,
        code_commit: impl Into<String>,
        configuration_hash: impl Into<String>,
        benchmark_manifest_hash: impl Into<String>,
        dependency_versions: BTreeMap<String, String>,
        random_seeds: BTreeMap<String, u64>,
    ) -> Result<Self, SchemaError> {
        let code_commit = code_commit.into();
        if code_commit.is_empty() {
            return Err(SchemaError::EmptyCodeCommit);
        }
        let configuration_hash = configuration_hash.into();
        check_hash("configuration_hash", &configuration_hash)?;
        let benchmark_manifest_hash = benchmark_manifest_hash.into();
        check_hash("benchmark_manifest_hash", &benchmark_manifest_hash)?;
        if random_seeds.is_empty() {
            return Err(SchemaError::EmptyRandomSeeds);
        }
        Ok(Self {
            run_id: run_id.into(),
            timestamp: timestamp.into(),
            code_commit,
            configuration_hash,
            benchmark_manifest_hash,
            dependency_versions,
            random_seeds,
            dsl_version: DSL_VERSION.to_owned(),
            enumeration_order_version: ENUMERATION_ORDER_VERSION.to_owned(),
            schema_version: SCHEMA_VERSION.to_owned(),
        })
    }

    /// Render the record as a [`ConfigValue`], for canonical serialization.
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("run_id", ConfigValue::str(&self.run_id)),
            ("timestamp", ConfigValue::str(&self.timestamp)),
            ("code_commit", ConfigValue::str(&self.code_commit)),
            (
                "configuration_hash",
                ConfigValue::str(&self.configuration_hash),
            ),
            (
                "benchmark_manifest_hash",
                ConfigValue::str(&self.benchmark_manifest_hash),
            ),
            (
                "dependency_versions",
                ConfigValue::map(
                    self.dependency_versions
                        .iter()
                        .map(|(k, v)| (k.as_str(), ConfigValue::str(v))),
                ),
            ),
            (
                "random_seeds",
                ConfigValue::map(self.random_seeds.iter().map(|(purpose, seed)| {
                    (purpose.as_str(), ConfigValue::str(format!("{seed:016x}")))
                })),
            ),
            ("dsl_version", ConfigValue::str(&self.dsl_version)),
            (
                "enumeration_order_version",
                ConfigValue::str(&self.enumeration_order_version),
            ),
            ("schema_version", ConfigValue::str(&self.schema_version)),
        ])
    }
}

// ---------------------------------------------------------------------------
// 1.3  Experiment configuration
// ---------------------------------------------------------------------------

/// One of the seven core library-maintenance conditions (spec §10).
///
/// A typed enum rather than a string, because the Python-era config files used a
/// different naming scheme (`primitive`, `frozen`, `accumulate`, `reselect`,
/// `recent_window`, `recent_replay`) and those names must not survive into a run
/// record: a config naming a policy that no longer exists has to fail loudly at
/// load time, not silently price the wrong condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Policy {
    /// Base DSL forever; the fixed-representation control.
    Flat,
    /// Handcrafted regime-aware library; a diagnostic, not a learner.
    Oracle,
    /// Learn during the first P block, then freeze permanently.
    FrozenC,
    /// Append at most `append_per_checkpoint` concepts, never remove.
    AppendC,
    /// Rebuild a bounded library from all solved history each checkpoint.
    HistoryC,
    /// Rebuild from the most recent `window` attempted tasks only.
    WindowC,
    /// Recent window plus a `replay_reservoir` of older solutions.
    ReplayC,
}

impl Policy {
    /// Every policy, in the order the spec introduces them.
    pub const ALL: [Policy; 7] = [
        Policy::Flat,
        Policy::Oracle,
        Policy::FrozenC,
        Policy::AppendC,
        Policy::HistoryC,
        Policy::WindowC,
        Policy::ReplayC,
    ];

    /// The spec's name for this policy — the only spelling accepted in a config.
    pub const fn name(self) -> &'static str {
        match self {
            Policy::Flat => "FLAT",
            Policy::Oracle => "ORACLE",
            Policy::FrozenC => "FROZEN-C",
            Policy::AppendC => "APPEND-C",
            Policy::HistoryC => "HISTORY-C",
            Policy::WindowC => "WINDOW-C",
            Policy::ReplayC => "REPLAY-C",
        }
    }

    /// Whether this policy *learns* a library from solved history.
    ///
    /// `FLAT` holds no library by design and `ORACLE` carries a fixed,
    /// hand-authored one (a diagnostic, not a learner); the five continual
    /// conditions are the learners.  The distinction is what lets analysis tell
    /// a learner that mined nothing all stream apart from a policy that is
    /// flat on purpose (§5.3, the stream-7 blackout).
    pub const fn is_learner(self) -> bool {
        matches!(
            self,
            Policy::FrozenC
                | Policy::AppendC
                | Policy::HistoryC
                | Policy::WindowC
                | Policy::ReplayC
        )
    }

    /// Parse a policy name, rejecting anything not in [`Policy::ALL`].
    pub fn from_name(name: &str) -> Result<Self, SchemaError> {
        Policy::ALL
            .into_iter()
            .find(|policy| policy.name() == name)
            .ok_or_else(|| SchemaError::UnknownPolicy {
                name: name.to_owned(),
            })
    }
}

/// Run-wide thresholds for the policy-layer §9.3 candidate filter.
///
/// These values deliberately live in [`ExperimentConfig`], not `MineConfig`:
/// mining remains a corpus-only compression procedure while policies apply the
/// same task-provenance checks to every condition (rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateFilterConfig {
    /// A candidate must occur in at least this many distinct solved tasks.
    pub min_distinct_task_solutions: u32,
    /// A candidate must occur below the root in at least this many distinct tasks.
    pub min_distinct_below_root_solutions: u32,
    /// Minimum base-DSL operator nodes in the recursively expanded definition.
    pub min_expanded_operator_nodes: u32,
    /// Maximum base-DSL operator nodes in the recursively expanded definition.
    pub max_expanded_operator_nodes: u32,
}

impl Default for CandidateFilterConfig {
    fn default() -> Self {
        Self {
            min_distinct_task_solutions: 3,
            min_distinct_below_root_solutions: 2,
            min_expanded_operator_nodes: 2,
            max_expanded_operator_nodes: 20,
        }
    }
}

impl CandidateFilterConfig {
    /// Validate the thresholds before a run begins.
    pub fn validate(&self) -> Result<(), SchemaError> {
        check_range(
            "candidate_filter.min_distinct_task_solutions",
            self.min_distinct_task_solutions,
            1,
            None,
        )?;
        check_range(
            "candidate_filter.min_distinct_below_root_solutions",
            self.min_distinct_below_root_solutions,
            1,
            None,
        )?;
        check_range(
            "candidate_filter.min_expanded_operator_nodes",
            self.min_expanded_operator_nodes,
            1,
            None,
        )?;
        check_range(
            "candidate_filter.max_expanded_operator_nodes",
            self.max_expanded_operator_nodes,
            1,
            None,
        )?;
        if self.max_expanded_operator_nodes < self.min_expanded_operator_nodes {
            return Err(SchemaError::CandidateFilterSizeBounds {
                min: self.min_expanded_operator_nodes,
                max: self.max_expanded_operator_nodes,
            });
        }
        Ok(())
    }

    fn from_config_value(value: &ConfigValue) -> Result<Self, SchemaError> {
        let map = value.as_map().ok_or(SchemaError::MalformedField {
            field: "candidate_filter",
            expected: "object",
        })?;
        let defaults = Self::default();
        let known = [
            "min_distinct_task_solutions",
            "min_distinct_below_root_solutions",
            "min_expanded_operator_nodes",
            "max_expanded_operator_nodes",
        ];
        for key in map.keys() {
            if !known.contains(&key.as_str()) {
                return Err(SchemaError::UnknownField {
                    field: format!("candidate_filter.{key}"),
                });
            }
        }
        Self {
            min_distinct_task_solutions: get_u32(
                map,
                "min_distinct_task_solutions",
                defaults.min_distinct_task_solutions,
            )?,
            min_distinct_below_root_solutions: get_u32(
                map,
                "min_distinct_below_root_solutions",
                defaults.min_distinct_below_root_solutions,
            )?,
            min_expanded_operator_nodes: get_u32(
                map,
                "min_expanded_operator_nodes",
                defaults.min_expanded_operator_nodes,
            )?,
            max_expanded_operator_nodes: get_u32(
                map,
                "max_expanded_operator_nodes",
                defaults.max_expanded_operator_nodes,
            )?,
        }
        .checked()
    }

    /// Canonical, reportable representation included in the run configuration.
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "min_distinct_task_solutions",
                ConfigValue::Int(self.min_distinct_task_solutions.into()),
            ),
            (
                "min_distinct_below_root_solutions",
                ConfigValue::Int(self.min_distinct_below_root_solutions.into()),
            ),
            (
                "min_expanded_operator_nodes",
                ConfigValue::Int(self.min_expanded_operator_nodes.into()),
            ),
            (
                "max_expanded_operator_nodes",
                ConfigValue::Int(self.max_expanded_operator_nodes.into()),
            ),
        ])
    }

    fn checked(self) -> Result<Self, SchemaError> {
        self.validate()?;
        Ok(self)
    }
}

/// A validated experiment configuration (§1.3), loaded from JSON.
///
/// JSON, not YAML: [`parse_json`] already exists, and a YAML parser would be a
/// third dependency bought for nothing (spec §14.1).
///
/// Fields are public and [`Default`] supplies the pilot-scale defaults; call
/// [`ExperimentConfig::validate`] — or go through [`ExperimentConfig::checked`]
/// or [`ExperimentConfig::from_json`] — before using a config that came from
/// outside the program.
///
/// Every field here enters [`ExperimentConfig::to_config_value`] and therefore
/// the configuration hash. That is the invariant to preserve when adding one: a
/// parameter that changes what a run does but sits outside the hash is a
/// reproducibility hole, because two different runs would then claim the same
/// provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct ExperimentConfig {
    pub name: String,
    pub description: String,

    /// Master seed. Per-subsystem streams derive from it (see [`crate::rng`]);
    /// nothing draws from this value directly.
    pub random_seed: u64,
    pub num_tasks: u32,
    pub num_inputs: u32,
    pub policies: Vec<Policy>,
    /// Shared §9.3 thresholds applied to every learned-library policy.
    ///
    /// This is one run-level value, rather than policy-owned configuration, so
    /// rule 6 is structural: two policies in the same run cannot silently use
    /// different candidate filters.
    pub candidate_filter: CandidateFilterConfig,

    /// `B` — maximum logical candidate rank allowed for one task search (§5.6).
    ///
    /// Provisional until §11.5 calibrates it against the base language and §22.3
    /// freezes it. It is not a tuning knob: one `B` for every policy.
    pub budget: u64,
    /// `K` — attempted tasks between library checkpoints (§10, §11).
    pub checkpoint_size: u32,
    /// `N` — maximum active learned abstractions (§10).
    pub library_bound: u32,
    /// `W` — recent-window length in attempted tasks, for WINDOW-C and REPLAY-C.
    pub window: u32,
    /// `R` — REPLAY-C's reservoir size of older solved tasks.
    pub replay_reservoir: u32,
    /// `M` — abstractions APPEND-C may append per checkpoint.
    pub append_per_checkpoint: u32,
    /// Independent streams; the stream is the unit of replication (§13.1).
    pub num_streams: u32,
    /// λ — definition-size penalty on learned-operator weight (§5.2).
    ///
    /// `0.0` is the primary experiment (every call costs one node);
    /// `{0.25, 0.5, 1.0}` are the robustness settings.
    pub cost_model_lambda: f64,

    /// Depth cap on hidden generator programs (§9.1).
    pub max_program_depth: u32,
    /// Size cap on hidden generator programs (§9.1).
    pub max_program_size: u32,
}

impl Default for ExperimentConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            random_seed: 42,
            num_tasks: 1000,
            num_inputs: 4,
            // All seven conditions: a config that names no policy runs nothing,
            // and a partial default would quietly drop a condition from a run.
            policies: Policy::ALL.to_vec(),
            candidate_filter: CandidateFilterConfig::default(),
            budget: 100_000,
            checkpoint_size: 25,
            library_bound: 8,
            window: 100,
            replay_reservoir: 50,
            append_per_checkpoint: 1,
            num_streams: 12,
            cost_model_lambda: 0.0,
            max_program_depth: 6,
            max_program_size: 15,
        }
    }
}

impl ExperimentConfig {
    /// Check every documented field bound.
    pub fn validate(&self) -> Result<(), SchemaError> {
        check_range("num_tasks", self.num_tasks, 1, None)?;
        // The frozen runner, manifests, and dense price tables are exactly
        // four-input artifacts. Five inputs have a separate extension schema.
        check_range("num_inputs", self.num_inputs, 4, Some(4))?;
        check_range("max_program_depth", self.max_program_depth, 1, None)?;
        check_range("max_program_size", self.max_program_size, 1, None)?;
        self.candidate_filter.validate()?;

        if self.policies.is_empty() {
            return Err(SchemaError::EmptyPolicies);
        }
        for (i, policy) in self.policies.iter().enumerate() {
            if self.policies[..i].contains(policy) {
                return Err(SchemaError::DuplicatePolicy {
                    name: policy.name(),
                });
            }
        }

        if self.budget == 0 {
            return Err(SchemaError::FieldOutOfRange {
                field: "budget",
                value: 0,
                min: 1,
                max: None,
            });
        }
        check_range("checkpoint_size", self.checkpoint_size, 1, None)?;
        check_range("library_bound", self.library_bound, 1, None)?;
        check_range("window", self.window, 1, None)?;
        // `replay_reservoir` may be zero: R = 0 degrades REPLAY-C to WINDOW-C,
        // which is a legitimate §30.5 sensitivity point.
        check_range("append_per_checkpoint", self.append_per_checkpoint, 1, None)?;
        check_range("num_streams", self.num_streams, 1, None)?;

        if !self.cost_model_lambda.is_finite() || !(0.0..=1.0).contains(&self.cost_model_lambda) {
            return Err(SchemaError::LambdaOutOfRange {
                value: self.cost_model_lambda,
            });
        }
        Ok(())
    }

    /// [`ExperimentConfig::validate`] as a consuming check, for chaining.
    pub fn checked(self) -> Result<Self, SchemaError> {
        self.validate()?;
        Ok(self)
    }

    /// Parse and validate a config from JSON text.
    ///
    /// Unknown keys are rejected rather than ignored: a typo'd or stale field
    /// (`policy` for `policies`, a Python-era name) would otherwise be silently
    /// dropped and the run would proceed under defaults it never asked for.
    pub fn from_json(text: &str) -> Result<Self, SchemaError> {
        Self::from_config_value(&parse_json(text)?)
    }

    /// Build a config from an already-parsed [`ConfigValue`] map.
    pub fn from_config_value(value: &ConfigValue) -> Result<Self, SchemaError> {
        let map = value.as_map().ok_or(SchemaError::MalformedField {
            field: "<root>",
            expected: "object",
        })?;

        let defaults = Self::default();
        let known = [
            "name",
            "description",
            "random_seed",
            "num_tasks",
            "num_inputs",
            "policies",
            "candidate_filter",
            "budget",
            "checkpoint_size",
            "library_bound",
            "window",
            "replay_reservoir",
            "append_per_checkpoint",
            "num_streams",
            "cost_model_lambda",
            "max_program_depth",
            "max_program_size",
        ];
        for key in map.keys() {
            if !known.contains(&key.as_str()) {
                return Err(SchemaError::UnknownField { field: key.clone() });
            }
        }

        let policies = match map.get("policies") {
            None => defaults.policies,
            Some(value) => {
                let items = value.as_list().ok_or(SchemaError::MalformedField {
                    field: "policies",
                    expected: "list of policy names",
                })?;
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .ok_or(SchemaError::MalformedField {
                                field: "policies",
                                expected: "list of policy names",
                            })
                            .and_then(Policy::from_name)
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
        };

        let candidate_filter = match map.get("candidate_filter") {
            None => defaults.candidate_filter,
            Some(value) => CandidateFilterConfig::from_config_value(value)?,
        };

        Self {
            name: get_str(map, "name", &defaults.name)?,
            description: get_str(map, "description", &defaults.description)?,
            random_seed: get_u64(map, "random_seed", defaults.random_seed)?,
            num_tasks: get_u32(map, "num_tasks", defaults.num_tasks)?,
            num_inputs: get_u32(map, "num_inputs", defaults.num_inputs)?,
            policies,
            candidate_filter,
            budget: get_u64(map, "budget", defaults.budget)?,
            checkpoint_size: get_u32(map, "checkpoint_size", defaults.checkpoint_size)?,
            library_bound: get_u32(map, "library_bound", defaults.library_bound)?,
            window: get_u32(map, "window", defaults.window)?,
            replay_reservoir: get_u32(map, "replay_reservoir", defaults.replay_reservoir)?,
            append_per_checkpoint: get_u32(
                map,
                "append_per_checkpoint",
                defaults.append_per_checkpoint,
            )?,
            num_streams: get_u32(map, "num_streams", defaults.num_streams)?,
            cost_model_lambda: get_f64(map, "cost_model_lambda", defaults.cost_model_lambda)?,
            max_program_depth: get_u32(map, "max_program_depth", defaults.max_program_depth)?,
            max_program_size: get_u32(map, "max_program_size", defaults.max_program_size)?,
        }
        .checked()
    }

    /// Render the config as a [`ConfigValue`], for [`compute_config_hash`].
    ///
    /// Every field, so that the hash covers everything that can change a run.
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("name", ConfigValue::str(&self.name)),
            ("description", ConfigValue::str(&self.description)),
            ("random_seed", ConfigValue::Int(self.random_seed as i64)),
            ("num_tasks", ConfigValue::Int(self.num_tasks.into())),
            ("num_inputs", ConfigValue::Int(self.num_inputs.into())),
            (
                "policies",
                ConfigValue::List(
                    self.policies
                        .iter()
                        .map(|policy| ConfigValue::str(policy.name()))
                        .collect(),
                ),
            ),
            ("candidate_filter", self.candidate_filter.to_config_value()),
            ("budget", ConfigValue::Int(self.budget as i64)),
            (
                "checkpoint_size",
                ConfigValue::Int(self.checkpoint_size.into()),
            ),
            ("library_bound", ConfigValue::Int(self.library_bound.into())),
            ("window", ConfigValue::Int(self.window.into())),
            (
                "replay_reservoir",
                ConfigValue::Int(self.replay_reservoir.into()),
            ),
            (
                "append_per_checkpoint",
                ConfigValue::Int(self.append_per_checkpoint.into()),
            ),
            ("num_streams", ConfigValue::Int(self.num_streams.into())),
            (
                "cost_model_lambda",
                ConfigValue::Float(self.cost_model_lambda),
            ),
            (
                "max_program_depth",
                ConfigValue::Int(self.max_program_depth.into()),
            ),
            (
                "max_program_size",
                ConfigValue::Int(self.max_program_size.into()),
            ),
        ])
    }

    /// Canonical JSON for this config — what [`compute_config_hash`] hashes.
    pub fn to_json(&self) -> String {
        canonical_config_serialization(&self.to_config_value())
    }

    /// SHA-256 of the canonical serialization.
    pub fn config_hash(&self) -> String {
        compute_config_hash(&self.to_config_value())
    }
}

fn get_str(
    map: &BTreeMap<String, ConfigValue>,
    field: &'static str,
    default: &str,
) -> Result<String, SchemaError> {
    match map.get(field) {
        None => Ok(default.to_owned()),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or(SchemaError::MalformedField {
                field,
                expected: "string",
            }),
    }
}

fn get_u64(
    map: &BTreeMap<String, ConfigValue>,
    field: &'static str,
    default: u64,
) -> Result<u64, SchemaError> {
    match map.get(field) {
        None => Ok(default),
        Some(value) => {
            value
                .as_int()
                .and_then(|i| u64::try_from(i).ok())
                .ok_or(SchemaError::MalformedField {
                    field,
                    expected: "non-negative integer",
                })
        }
    }
}

fn get_u32(
    map: &BTreeMap<String, ConfigValue>,
    field: &'static str,
    default: u32,
) -> Result<u32, SchemaError> {
    match map.get(field) {
        None => Ok(default),
        Some(value) => {
            value
                .as_int()
                .and_then(|i| u32::try_from(i).ok())
                .ok_or(SchemaError::MalformedField {
                    field,
                    expected: "non-negative integer",
                })
        }
    }
}

fn get_f64(
    map: &BTreeMap<String, ConfigValue>,
    field: &'static str,
    default: f64,
) -> Result<f64, SchemaError> {
    match map.get(field) {
        None => Ok(default),
        Some(value) => value.as_f64().ok_or(SchemaError::MalformedField {
            field,
            expected: "number",
        }),
    }
}

fn check_range(
    field: &'static str,
    value: u32,
    min: u32,
    max: Option<u32>,
) -> Result<(), SchemaError> {
    if value < min || max.is_some_and(|m| value > m) {
        return Err(SchemaError::FieldOutOfRange {
            field,
            value,
            min,
            max,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn canonical_serialization_sorts_keys_and_matches_python_separators() {
        let config = ConfigValue::map([
            ("b", ConfigValue::Int(2)),
            ("a", ConfigValue::str("x")),
            (
                "c",
                ConfigValue::List(vec![ConfigValue::Bool(true), ConfigValue::Null]),
            ),
        ]);
        assert_eq!(
            canonical_config_serialization(&config),
            r#"{"a": "x", "b": 2, "c": [true, null]}"#
        );
    }

    #[test]
    fn nested_maps_are_sorted_recursively() {
        let inner = ConfigValue::map([("z", ConfigValue::Int(1)), ("y", ConfigValue::Int(2))]);
        let outer = ConfigValue::map([("k", inner)]);
        assert_eq!(
            canonical_config_serialization(&outer),
            r#"{"k": {"y": 2, "z": 1}}"#
        );
    }

    #[test]
    fn config_hash_is_the_sha256_of_the_canonical_form() {
        let config = ConfigValue::map([("a", ConfigValue::Int(1))]);
        let hash = compute_config_hash(&config);
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
        // Empty object: a fixed value the Python implementation also produces.
        assert_eq!(
            compute_config_hash(&ConfigValue::Map(BTreeMap::new())),
            hex_digest(b"{}")
        );
        // Equal content, different insertion order => equal hash.
        let reordered = ConfigValue::map([("a", ConfigValue::Int(1))]);
        assert_eq!(compute_config_hash(&reordered), hash);
    }

    #[test]
    fn manifest_and_config_hashing_agree_on_identical_payloads() {
        let payload = ConfigValue::map([("tasks", ConfigValue::Int(7))]);
        assert_eq!(
            compute_config_hash(&payload),
            compute_benchmark_manifest_hash(&payload)
        );
    }

    #[test]
    fn run_record_rejects_bad_provenance() {
        let deps = dependency_versions();
        let seeds = BTreeMap::from([("experiment/master".to_owned(), 1)]);
        assert!(matches!(
            RunRecord::new("r", "", ZEROS, ZEROS, deps.clone(), seeds.clone()),
            Err(SchemaError::EmptyCodeCommit)
        ));
        assert!(matches!(
            RunRecord::new("r", "abc", "short", ZEROS, deps.clone(), seeds.clone()),
            Err(SchemaError::InvalidHash { .. })
        ));
        // Uppercase hex is rejected: the canonical digest form is lowercase.
        let upper = ZEROS.replace('0', "A");
        assert!(matches!(
            RunRecord::new("r", "abc", &upper, ZEROS, deps.clone(), seeds.clone()),
            Err(SchemaError::InvalidHash { .. })
        ));
        assert!(matches!(
            RunRecord::new("r", "abc", ZEROS, ZEROS, deps.clone(), BTreeMap::new()),
            Err(SchemaError::EmptyRandomSeeds)
        ));
        let seeds = BTreeMap::from([
            ("experiment/bootstrap".to_owned(), u64::MAX),
            ("experiment/master".to_owned(), 1),
        ]);
        let ok = RunRecord::new("r", "abc", ZEROS, ZEROS, deps, seeds.clone()).unwrap();
        assert_eq!(ok.random_seeds, seeds);
        assert!(
            canonical_compact_json(&ok.to_config_value())
                .contains("\"experiment/bootstrap\":\"ffffffffffffffff\"")
        );
        assert_eq!(ok.dsl_version, DSL_VERSION);
        assert_eq!(ok.enumeration_order_version, ENUMERATION_ORDER_VERSION);
        assert_eq!(ok.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn experiment_config_bounds_are_enforced() {
        assert!(ExperimentConfig::default().validate().is_ok());
        let bad = ExperimentConfig {
            num_inputs: 5,
            ..Default::default()
        };
        assert!(matches!(
            bad.validate(),
            Err(SchemaError::FieldOutOfRange {
                field: "num_inputs",
                ..
            })
        ));
        let zero_tasks = ExperimentConfig {
            num_tasks: 0,
            ..Default::default()
        };
        assert!(zero_tasks.checked().is_err());

        for (field, config) in [
            (
                "budget",
                ExperimentConfig {
                    budget: 0,
                    ..Default::default()
                },
            ),
            (
                "checkpoint_size",
                ExperimentConfig {
                    checkpoint_size: 0,
                    ..Default::default()
                },
            ),
            (
                "library_bound",
                ExperimentConfig {
                    library_bound: 0,
                    ..Default::default()
                },
            ),
            (
                "window",
                ExperimentConfig {
                    window: 0,
                    ..Default::default()
                },
            ),
            (
                "append_per_checkpoint",
                ExperimentConfig {
                    append_per_checkpoint: 0,
                    ..Default::default()
                },
            ),
            (
                "num_streams",
                ExperimentConfig {
                    num_streams: 0,
                    ..Default::default()
                },
            ),
        ] {
            assert!(config.validate().is_err(), "{field} = 0 must be rejected");
        }

        // R = 0 is legal: it degrades REPLAY-C to WINDOW-C, a sensitivity point.
        assert!(
            ExperimentConfig {
                replay_reservoir: 0,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );

        for lambda in [-0.1, 1.5, f64::NAN] {
            assert!(matches!(
                ExperimentConfig {
                    cost_model_lambda: lambda,
                    ..Default::default()
                }
                .validate(),
                Err(SchemaError::LambdaOutOfRange { .. })
            ));
        }
    }

    #[test]
    fn policy_names_are_the_spec_names() {
        assert_eq!(
            Policy::ALL.map(Policy::name),
            [
                "FLAT",
                "ORACLE",
                "FROZEN-C",
                "APPEND-C",
                "HISTORY-C",
                "WINDOW-C",
                "REPLAY-C"
            ]
        );
        for policy in Policy::ALL {
            assert_eq!(Policy::from_name(policy.name()).unwrap(), policy);
        }
        // The Python-era names are gone and must not be silently accepted.
        for stale in [
            "primitive",
            "frozen",
            "accumulate",
            "reselect",
            "recent_window",
            "recent_replay",
            "flat",
        ] {
            assert!(
                matches!(
                    Policy::from_name(stale),
                    Err(SchemaError::UnknownPolicy { .. })
                ),
                "{stale} must be rejected"
            );
        }
    }

    #[test]
    fn only_the_continual_conditions_are_learners() {
        let learners: Vec<&str> = Policy::ALL
            .into_iter()
            .filter(|policy| policy.is_learner())
            .map(Policy::name)
            .collect();
        // FLAT holds no library; ORACLE's is fixed and hand-authored.
        assert_eq!(
            learners,
            ["FROZEN-C", "APPEND-C", "HISTORY-C", "WINDOW-C", "REPLAY-C"]
        );
        assert!(!Policy::Flat.is_learner());
        assert!(!Policy::Oracle.is_learner());
    }

    #[test]
    fn policies_must_be_present_and_unique() {
        let empty = ExperimentConfig {
            policies: Vec::new(),
            ..Default::default()
        };
        assert!(matches!(empty.validate(), Err(SchemaError::EmptyPolicies)));

        let duplicated = ExperimentConfig {
            policies: vec![Policy::Flat, Policy::ReplayC, Policy::Flat],
            ..Default::default()
        };
        assert!(matches!(
            duplicated.validate(),
            Err(SchemaError::DuplicatePolicy { name: "FLAT" })
        ));
    }

    #[test]
    fn config_round_trips_json_and_hashes_stably() {
        let original = ExperimentConfig {
            name: "round_trip".to_owned(),
            description: "every field set to something other than its default".to_owned(),
            random_seed: 7,
            num_tasks: 500,
            num_inputs: 4,
            policies: vec![Policy::Flat, Policy::ReplayC],
            candidate_filter: CandidateFilterConfig {
                min_distinct_task_solutions: 4,
                min_distinct_below_root_solutions: 3,
                min_expanded_operator_nodes: 2,
                max_expanded_operator_nodes: 19,
            },
            budget: 12_345,
            checkpoint_size: 10,
            library_bound: 16,
            window: 64,
            replay_reservoir: 0,
            append_per_checkpoint: 2,
            num_streams: 20,
            cost_model_lambda: 0.25,
            max_program_depth: 4,
            max_program_size: 9,
        };

        // JSON -> struct -> ConfigValue -> JSON, unchanged.
        let json = original.to_json();
        let parsed = ExperimentConfig::from_json(&json).unwrap();
        assert_eq!(parsed, original);
        assert_eq!(parsed.to_json(), json);
        assert_eq!(parsed.config_hash(), original.config_hash());

        // The hash is a function of the values, not of the object's history.
        let hash = original.config_hash();
        assert_eq!(hash.len(), 64);
        assert_eq!(
            hash,
            compute_config_hash(
                &ExperimentConfig::from_json(&json)
                    .unwrap()
                    .to_config_value()
            )
        );
    }

    #[test]
    fn every_field_is_inside_the_config_hash() {
        // A field that changes a run but not the hash is a reproducibility hole:
        // two different runs would claim identical provenance.
        let base = ExperimentConfig::default();
        let hash = base.config_hash();
        let mutations = [
            ExperimentConfig {
                name: "x".to_owned(),
                ..base.clone()
            },
            ExperimentConfig {
                description: "x".to_owned(),
                ..base.clone()
            },
            ExperimentConfig {
                random_seed: 43,
                ..base.clone()
            },
            ExperimentConfig {
                num_tasks: 999,
                ..base.clone()
            },
            ExperimentConfig {
                num_inputs: 5,
                ..base.clone()
            },
            ExperimentConfig {
                policies: vec![Policy::Flat],
                ..base.clone()
            },
            ExperimentConfig {
                candidate_filter: CandidateFilterConfig {
                    max_expanded_operator_nodes: 19,
                    ..base.candidate_filter
                },
                ..base.clone()
            },
            ExperimentConfig {
                budget: 99_999,
                ..base.clone()
            },
            ExperimentConfig {
                checkpoint_size: 26,
                ..base.clone()
            },
            ExperimentConfig {
                library_bound: 16,
                ..base.clone()
            },
            ExperimentConfig {
                window: 101,
                ..base.clone()
            },
            ExperimentConfig {
                replay_reservoir: 51,
                ..base.clone()
            },
            ExperimentConfig {
                append_per_checkpoint: 2,
                ..base.clone()
            },
            ExperimentConfig {
                num_streams: 13,
                ..base.clone()
            },
            ExperimentConfig {
                cost_model_lambda: 0.5,
                ..base.clone()
            },
            ExperimentConfig {
                max_program_depth: 7,
                ..base.clone()
            },
            ExperimentConfig {
                max_program_size: 16,
                ..base.clone()
            },
        ];
        // One mutation per field: if the count here stops matching the struct,
        // a field was added without being hashed.
        assert_eq!(
            mutations.len(),
            base.to_config_value().as_map().unwrap().len()
        );
        for mutated in mutations {
            assert_ne!(mutated.config_hash(), hash);
        }
    }

    #[test]
    fn config_parsing_rejects_stale_and_malformed_input() {
        // A Python-era YAML-shaped config, transliterated to JSON.
        let stale = r#"{"name": "core", "policies": ["primitive", "frozen"]}"#;
        assert!(matches!(
            ExperimentConfig::from_json(stale),
            Err(SchemaError::UnknownPolicy { .. })
        ));

        // A typo'd field must fail rather than silently fall back to a default.
        let typo = r#"{"policies": ["FLAT"], "libary_bound": 8}"#;
        assert!(matches!(
            ExperimentConfig::from_json(typo),
            Err(SchemaError::UnknownField { .. })
        ));

        let wrong_type = r#"{"policies": ["FLAT"], "budget": "lots"}"#;
        assert!(matches!(
            ExperimentConfig::from_json(wrong_type),
            Err(SchemaError::MalformedField {
                field: "budget",
                ..
            })
        ));

        let negative = r#"{"policies": ["FLAT"], "num_streams": -1}"#;
        assert!(ExperimentConfig::from_json(negative).is_err());

        assert!(matches!(
            ExperimentConfig::from_json("not json"),
            Err(SchemaError::Json(_))
        ));

        // Omitted fields fall back to documented defaults.
        let minimal = ExperimentConfig::from_json(r#"{"policies": ["FLAT"]}"#).unwrap();
        assert_eq!(minimal.checkpoint_size, 25);
        assert_eq!(minimal.library_bound, 8);
        assert_eq!(minimal.policies, vec![Policy::Flat]);
    }

    #[test]
    fn shipped_configs_load_and_validate() {
        for name in ["pilot", "core", "robustness"] {
            let path = repo_root().join("configs").join(format!("{name}.json"));
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let config = ExperimentConfig::from_json(&text)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(config.name, name);
            assert_eq!(config.policies.len(), Policy::ALL.len());
            assert_eq!(config.num_inputs, 4);
        }

        let core = ExperimentConfig::from_json(
            &std::fs::read_to_string(repo_root().join("configs/core.json")).unwrap(),
        )
        .unwrap();
        // The frozen learning parameters of spec 10 / checklist 22.2.
        assert_eq!(core.checkpoint_size, 25);
        assert_eq!(core.window, 100);
        assert_eq!(core.replay_reservoir, 50);
        assert_eq!(core.append_per_checkpoint, 1);
        assert!(core.num_streams >= 12, "the core run needs >= 12 streams");
        assert_eq!(core.cost_model_lambda, 0.0);

        // Checklist 6.1 freezes the spec's primary `N=8`. The pilot-motivated
        // size filter remains at 4 operator nodes and is frozen with it in the
        // preregistration. These assertions make later changes deliberate.
        assert_eq!(core.library_bound, 8);
        assert_eq!(core.candidate_filter.min_expanded_operator_nodes, 4);
    }

    #[test]
    fn shipped_configs_agree_with_the_frozen_budget_and_curriculum_length() {
        for name in ["pilot", "core", "robustness"] {
            let path = repo_root().join(format!("configs/{name}.json"));
            let config =
                ExperimentConfig::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();

            // `B` was calibrated once against separate pilot pools and frozen
            // (`docs/manual_leverage_gate.md`). A config that quietly used a
            // different budget would not be comparable with anything.
            assert_eq!(config.budget, 372_542, "{name} budget");

            // `num_tasks` is what the runner attempts per stream, and a
            // manifest stream is exactly five regime blocks of 100. Asking for
            // more is unsatisfiable; asking for <= 100 runs a single regime and
            // therefore no distribution shift at all — which would silently
            // delete the phenomenon the experiment exists to measure.
            assert_eq!(
                config.num_tasks as usize,
                crate::taskgen::Regime::ALL.len() * crate::benchmark::TASKS_PER_REGIME,
                "{name} num_tasks must cover the whole curriculum"
            );

            // Rule 6: one filter for every condition, including sweep points.
            assert_eq!(
                config.candidate_filter.min_expanded_operator_nodes, 4,
                "{name} candidate filter"
            );
        }
    }

    #[test]
    fn timestamps_render_known_instants() {
        assert_eq!(format_unix_micros(0, 0), "1970-01-01T00:00:00.000000Z");
        // 2026-07-19T12:34:56Z
        assert_eq!(
            format_unix_micros(1_784_464_496, 123_456),
            "2026-07-19T12:34:56.123456Z"
        );
        // A leap day, to exercise the civil-calendar conversion.
        assert_eq!(
            format_unix_micros(1_709_164_800, 0),
            "2024-02-29T00:00:00.000000Z"
        );
        assert!(utc_now_rfc3339().ends_with('Z'));
    }

    #[test]
    fn dependency_versions_include_the_crate_itself() {
        let deps = dependency_versions();
        assert_eq!(
            deps.get(env!("CARGO_PKG_NAME")).map(String::as_str),
            Some(env!("CARGO_PKG_VERSION"))
        );
        for (name, version) in DECLARED_DEPENDENCIES {
            assert_eq!(deps.get(name).map(String::as_str), Some(version));
        }
    }
}
