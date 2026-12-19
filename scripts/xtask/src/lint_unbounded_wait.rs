//! Structural ratchet lint for unbounded waits in test-scoped function
//! bodies (`lint-unbounded-wait`, bd rc-3lx2, ADR-0069 §13.2 R1, epic
//! rc-99d5).
//!
//! # Why structural, not lexical
//!
//! The R1 sketch was a lexical `loop {` scan without an enclosing
//! `tokio::time::timeout`. Adjudication rejected it: it misses JoinHandle
//! awaits and bare channel receives (no loop at all), and brace counting
//! over raw text mis-fires on braces in strings and comments. This lint
//! walks the real `syn` AST. Scan scope: every `#[test]` /
//! `#[tokio::test]` function body anywhere, plus non-test function
//! bodies under a `tests/` path component and inside inline
//! `#[cfg(test)]` module subtrees. Out-of-line `#[cfg(test)] mod X;`
//! module files are a declared false-negative class: each file parses
//! standalone, so the cfg attribute on the declaration is not visible
//! there, and curried multi-level closure calls (`((f())())()`) remain
//! pruned under the same conservative policy — the residue of bd
//! rc-eow0s after its shapes 1-2 became detected.
//! Associated fns (`impl` / trait default methods) stay out of scope at
//! file level, mirroring the in-body pruning rule. Spawned-closure
//! pruning is unchanged: a closure whose body runs in its own task
//! scope stays out of the enclosing scan. A closure body whose closure
//! executes in the scanned body — directly invoked and awaited, or
//! synchronous and directly invoked — is analyzed as part of the
//! enclosing body; all other closures stay out of scope.
//!
//! # Detector classes (V1)
//!
//! A finding is an unbounded wait — an expression that can park the test
//! forever because it waits for externally driven progress with no
//! deadline at the call site (ADR-0069 taxonomy tag `unbounded-wait`):
//!
//! - awaited known wait methods: `recv`, `lock`, `acquire`, `wait`,
//!   `join_next`, `connect` (channel receive, async lock acquisition,
//!   semaphore, process exit, JoinSet, network connect);
//! - `blocking_recv()` calls (unbounded channel receive from sync tests);
//! - awaited `spawn` calls (`tokio::spawn(..)`, `spawn_blocking(..)`,
//!   `JoinSet::spawn(..)`) and `.await` on a binding whose initializer is
//!   such a call (JoinHandle waits);
//! - `tokio::net::TcpStream::connect(..)` awaited as a free-fn call;
//! - an awaited directly-invoked closure whose tail is a wait-class
//!   call is reported at the await site — the await drives that future
//!   inline while the body contains no inner await to unroll — and a
//!   bare wait-class tail of an async-block body counts as such a tail
//!   (the outer await polls it inline, bd rc-w4p8l), as does a bare
//!   `async { .. }.await` base; try-block bodies stay excluded
//!   (nightly-only shape, conservative); loop-site classification
//!   mirrors the same rules;
//! - a `loop` whose body contains an `.await` in test-body scope that
//!   is not bounded per site (readiness polling / retry loops); only
//!   classified wait sites count — awaited calls in WAIT_METHODS,
//!   awaited free-fn calls resolving to WAIT_CALL_TARGETS, and awaited
//!   spawn handles; awaited calls resolving to the finite-call targets
//!   (`tokio::time::sleep`, `tokio::task::yield_now`) are dropped;
//!   opaque/unclassified await bases stay sites.
//!
//! Stream I/O reads/writes (`.read().await`, `.write().await`,
//! `.flush().await`) and other out-of-class method awaits (`accept`,
//! `send`, `notified`, `on_next`) are deliberately deferred to a later
//! detector revision: they are the highest-volume class and would drown
//! the seed ceiling. Adding them later is a review-visible ratchet
//! bump. Sync
//! blocking waits (`child.wait()` on a std process, `blocking_lock`,
//! thread `join()`) are deferred with them, as are method-form deadlines
//! (`fut.timeout(d)` via `FutureExt`) and custom bounded helpers: none of
//! them create a deadline region, so sites they bound need an
//! `allow-test-wait` marker until a later revision learns them. Waits
//! embedded in macro bodies (`tokio::select!` / `join!` / `try_join!`
//! arms) are invisible — `syn` exposes a macro call as an opaque token
//! stream — so a `select!` recv arm is neither flagged nor bounded.
//! Binding-indirection forms are detected under sole-binding and
//! positional provenance — a future built by a directly-invoked closure
//! but let-bound before awaiting (`let f = (|| async { .. })(); f.await`)
//! and a closure let-bound before its direct call (`let c = || { .. };
//! c()`) are tracked when the name is bound by exactly one pattern in
//! the fn signature and body and the use site lies strictly after the
//! binding line (locals shadow outer names only from the binding
//! onward, so earlier same-name uses are provably not the binding); any
//! other pattern occurrence of the name drops it, a conservative false
//! negative. Curried multi-level calls (`((f())())()`) stay pruned —
//! the curried residue is tracked in bd rc-eow0s, shapes 1-2 are
//! closed. Glob imports
//! (`use tokio::time::*`) are resolved through candidate-set
//! expansion (see Resolution).
//!
//! The scaffolding (imports chain, scope model of terminal body items
//! and non-terminal locals, scan_items, ratchet read, workspace walk)
//! is a deliberate third copy of the `lint_test_sleep` pattern (after
//! `lint_cancel_tokens`); extract a shared module before a fourth lint
//! duplicates it again.
//!
//! # Resolution
//!
//! Path resolution uses a candidate-set walk: imports, module aliases
//! (`extern crate` renames), transitive alias targets, and glob roots are
//! all expanded. A leading `::` (absolute marker) bypasses all alias
//! rewriting. Only namespace-known items (`fn`/`const`/`static`/
//! tuple-or-unit struct; `mod`/type items) terminate the walk; imports
//! are never terminal (their namespace is unknowable at `syn` level, so
//! they always contribute candidates and continue). Ambiguity never
//! bounds (a non-singleton candidate set cannot prove a timeout target)
//! and never suppresses a wait finding (any matching candidate fires
//! detection). Scope-aware body bindings replace the old fn-wide shadow
//! note: terminal body items (fn/const/static/struct items directly in
//! the fn block) terminate for the whole body; non-terminal locals
//! (let/closure/for/match-arm bindings, nested-block items) add a
//! `<local>` candidate but the walk continues so a late shadow cannot
//! suppress an earlier awaited import call. Alias expansion memoizes per
//! visited state (path + branch-local visited set) within a single
//! expansion, so repeated expansion states are served from the memo
//! without changing readings. `use` items directly inside an inline `mod`
//! declared in a test fn body are intentionally not collected into the
//! fn-wide candidate set: they bind only inside the mod, and admitting
//! them would let a mod-local alias masquerade as an enclosing binding
//! and suppress real findings (documented limitation, bd rc-jto7c).
//!
//! # Boundedness
//!
//! A wait is BOUNDED when its span lies inside the future argument (2nd
//! argument) of a `tokio::time::timeout` / `tokio::time::timeout_at`
//! call (qualified paths or resolved through module `use` imports,
//! aliases and globs included). Bounding uses three precedence rules
//! over the candidate set (excluding bare-name artifacts):
//!
//! 1. **Named rule:** a single `Named` candidate from `body_top` or the
//!    module chain (not `body_nested`) that is a timeout target bounds
//!    when no other `Named` candidate exists, no `Local` reading exists,
//!    and no `Glob` candidate sits in a strictly inner scope.
//! 2. **Literal rule:** a `Literal` candidate (the as-written qualified
//!    path) that is a timeout target bounds when no `Named` candidate
//!    and no `Local` reading exist. `Glob` candidates do not block.
//! 3. **Glob rule:** when every non-artifact candidate is `Glob`-derived,
//!    the set bounds iff it is a singleton timeout target.
//!
//! Otherwise the wait is unbounded (reported). A `Local` reading always
//! blocks bounding. The rule-2 relaxation (glob does not block literal)
//! is a documented decision: a glob can displace the extern-crate reading
//! only by exporting a same-named module — an identity re-export resolves
//! to the same crate; a non-identity masquerade is corpus-zero and
//! adversarial-only. Detection is immune (any-hit).
//!
//! A `loop` is bounded when EVERY await site in its body is individually
//! bounded: its span lies inside a timeout future region, its base is
//! itself a bounding timeout call (per-iteration deadline pattern:
//! `loop { match timeout(d, rx.recv()).await { .. } }`), or its base is a
//! local whose only binding in the loop subtree is `let f = <bounding
//! call>`. A timeout call that wraps none of the sites — a sibling
//! statement, a disjoint branch, a closure-internal call in a closure
//! that stays pruned — bounds nothing. When a `loop` is reported,
//! contained wait findings are subsumed (one defect, one ratchet
//! entry).
//!
//! The visitor has no type information: `.recv().await` is flagged
//! regardless of receiver type. ADR-0069 R1 accepts this — "a narrow
//! AST lint over known wait calls. It does not claim complete proof."
//! R6 (job-level timeouts) remains the backstop.
//!
//! # Enforcement
//!
//! Soft count ratchet, mirror of `lint-test-sleep` /
//! `lint-cancel-tokens`: `scripts/xtask/ratchet-unbounded-wait.max`
//! holds the maximum allowed count of unadjudicated findings. The count
//! spans the full widened scan scope — test-attributed fns everywhere,
//! plus non-test fns under `tests/` path components and inside inline
//! `#[cfg(test)]` module subtrees — so widening the scope is a
//! review-visible ratchet event. The number may only decrease
//! (monotone). Raising it is a review-visible regression signal.
//!
//! Escape hatch (ADR-0069 R1 normative wording): append
//! `// allow-test-wait: <reason>` (non-empty reason) to any source line
//! spanned by the finding expression. Marked sites are suppressed at
//! scan time and never count toward the ceiling.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use proc_macro2::LineColumn;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Item, ItemFn};

/// A reported unbounded wait in a test function body.
#[derive(Debug)]
pub struct Finding {
    pub line: usize,
}

/// Scanner failure. An unreadable or unparsable file makes the ratchet
/// report untrustworthy, so callers must surface the file path.
#[derive(Debug)]
pub enum ScanError {
    Parse { file: PathBuf, err: syn::Error },
    Read { file: PathBuf, err: std::io::Error },
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Parse { file, err } => {
                write!(f, "{}: parse error: {err}", file.display())
            }
            ScanError::Read { file, err } => {
                write!(f, "{}: read error: {err}", file.display())
            }
        }
    }
}

impl std::error::Error for ScanError {}

/// Parse `source` and report unbounded waits in test function bodies.
pub fn scan_source(source: &str, file: &Path) -> Result<Vec<Finding>, ScanError> {
    let ast = syn::parse_file(source).map_err(|err| ScanError::Parse {
        file: file.to_path_buf(),
        err,
    })?;
    let lines: Vec<&str> = source.lines().collect();
    let mut root_imports = Imports::new();
    collect_imports(&ast.items, &mut root_imports);
    let mut findings = Vec::new();
    let ctx = ScanCtx {
        under_tests_dir: under_tests_dir(file),
        in_cfg_test: false,
    };
    scan_items(&ast.items, &[root_imports], &lines, &mut findings, ctx);
    Ok(findings)
}

/// Member roots scanned by [`run`], relative to the workspace root.
const MEMBER_ROOTS: [&str; 5] = ["crates", "scripts", "examples", "benchmarks", "fuzz"];

/// Name of the ratchet file inside `scripts/xtask/`.
pub const RATCHET_FILE: &str = "ratchet-unbounded-wait.max";

/// Read the ratchet ceiling from `scripts/xtask/ratchet-unbounded-wait.max`.
/// First non-empty, non-`#` line must be a non-negative integer. A missing
/// file is an error: an accidentally deleted ratchet must not silently pass
/// (same fail-closed rule as `lint_test_sleep` / `lint_cancel_tokens`).
fn read_ratchet_max(workspace_root: &Path) -> Result<usize, String> {
    let path = workspace_root
        .join("scripts")
        .join("xtask")
        .join(RATCHET_FILE);
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    content
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .and_then(|l| l.parse::<usize>().ok())
        .ok_or_else(|| format!("{} must contain one integer line", path.display()))
}

/// Aggregated ratchet result for a workspace scan.
#[derive(Debug)]
pub struct Report {
    /// Unbounded-wait findings with their source-file paths.
    pub findings: Vec<(PathBuf, Finding)>,
    /// Ceiling read from the ratchet file.
    pub max: usize,
}

/// Read the ratchet ceiling, then scan every member root under `root`
/// (`crates/`, `scripts/`, `examples/`, `benchmarks/`, `fuzz/`) for
/// unbounded waits in test function bodies. Member roots that do not
/// exist are skipped and `target`, `.worktrees`, `node_modules`, and
/// `archive` directories are pruned. A read or parse failure aborts the
/// scan with a path-qualified [`ScanError`]. A missing or malformed
/// ratchet file is an error before any scanning (fail-closed).
pub fn run(root: &Path) -> Result<Report, Box<dyn std::error::Error>> {
    let max = read_ratchet_max(root)?;
    let mut findings = Vec::new();
    for member in MEMBER_ROOTS {
        let member_root = root.join(member);
        if !member_root.is_dir() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&member_root)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some("target") | Some(".worktrees") | Some("node_modules") | Some("archive")
                )
            })
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension() != Some(OsStr::new("rs")) {
                continue;
            }
            let source = std::fs::read_to_string(path).map_err(|err| ScanError::Read {
                file: path.to_path_buf(),
                err,
            })?;
            for finding in scan_source(&source, path)? {
                findings.push((path.to_path_buf(), finding));
            }
        }
    }
    Ok(Report { findings, max })
}

/// Collected import and item information for one scope.
///
/// `named` is a multimap: same-scope same-name imports push; never overwrite.
/// `items_value` = fn/const/static + tuple/unit struct constructors.
/// `items_type` = struct/enum/union/trait/type/mod.
/// `globs` = glob root prefixes (e.g. `"tokio::time"` for `use tokio::time::*`).
#[derive(Default, Clone)]
struct Imports {
    named: HashMap<String, Vec<String>>,
    items_value: HashSet<String>,
    items_type: HashSet<String>,
    globs: Vec<String>,
}

impl Imports {
    fn new() -> Self {
        Self::default()
    }
}

/// Awaited method calls that wait for externally driven progress.
const WAIT_METHODS: [&str; 6] = ["recv", "lock", "acquire", "wait", "join_next", "connect"];

/// A wait-class method call base: a WAIT_METHODS receive/lock-style
/// call or a `spawn` method (JoinHandle wait source).
fn is_wait_method(mc: &syn::ExprMethodCall) -> bool {
    WAIT_METHODS.contains(&mc.method.to_string().as_str()) || mc.method == "spawn"
}

/// Awaited free-fn calls that are finite by contract: awaiting them
/// never blocks indefinitely, so they are not unbounded-wait sites
/// (loop per-site check only; the standalone rule never sees them).
const FINITE_CALL_TARGETS: [&str; 2] = ["tokio::time::sleep", "tokio::task::yield_now"];

/// Non-awaited method calls that block without a deadline.
const BLOCKING_METHODS: [&str; 1] = ["blocking_recv"];

/// Free-function call targets that unboundedly wait when awaited.
const WAIT_CALL_TARGETS: [&str; 4] = [
    "tokio::spawn",
    "tokio::task::spawn",
    "tokio::task::spawn_blocking",
    "tokio::net::TcpStream::connect",
];

/// Calls whose 2nd argument is a future bounded by a deadline.
const TIMEOUT_TARGETS: [&str; 2] = ["tokio::time::timeout", "tokio::time::timeout_at"];

/// Provenance of a candidate reading, used for precedence-rule bounding.
#[derive(Debug, Clone, Copy)]
enum Provenance {
    /// Explicit import reading (from body_top, module chain, or body_nested).
    Named {
        depth: usize,
        from_body_top_or_chain: bool,
    },
    /// Glob-derived reading.
    Glob { depth: usize },
    /// The original/extern joined path of a qualified call.
    Literal,
    /// A non-terminal local binding (let/closure/for/etc.).
    Local,
    /// Bare as-written token (detection aid, excluded from bounding).
    BareArtifact,
}

/// A candidate reading with its provenance.
#[derive(Debug, Clone)]
struct Candidate {
    path: String,
    provenance: Provenance,
}

/// Dedup candidate readings by `(path, kind, origin)`.
///
/// Returns the candidates in first-appearance order. Identical readings
/// (same path, same provenance kind, same `from_body_top_or_chain`
/// origin for `Named`) collapse to one candidate retaining the innermost
/// (greatest) depth when both are depth-bearing (`Named` or `Glob`).
/// Conflicting readings are kept distinct.
fn dedup_candidates(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let mut positions: HashMap<(String, u8, bool), usize> = HashMap::new();
    for candidate in candidates {
        let (depth, kind, origin) = match candidate.provenance {
            Provenance::Named {
                depth,
                from_body_top_or_chain,
            } => (Some(depth), 1_u8, from_body_top_or_chain),
            Provenance::Glob { depth } => (Some(depth), 2_u8, false),
            Provenance::Literal => (None, 3_u8, false),
            Provenance::Local => (None, 4_u8, false),
            Provenance::BareArtifact => (None, 5_u8, false),
        };
        let key = (candidate.path.clone(), kind, origin);
        if let Some(&index) = positions.get(&key) {
            if let Some(new_depth) = depth {
                let stored_depth = match out[index].provenance {
                    Provenance::Named { depth, .. } => depth,
                    Provenance::Glob { depth } => depth,
                    Provenance::Literal | Provenance::Local | Provenance::BareArtifact => {
                        continue;
                    }
                };
                if new_depth > stored_depth {
                    out[index].provenance = candidate.provenance;
                }
            }
        } else {
            positions.insert(key, out.len());
            out.push(candidate);
        }
    }
    out
}

/// What one scope contributed to the candidate walk (see
/// [`ResolvesPaths::push_scope_readings`]).
#[derive(Default)]
struct ScopeContribution {
    /// The scope had a named import binding for the looked-up name.
    had_named_binding: bool,
    /// A relative-qualified glob (`crate`/`super`/`self`) contributed.
    relative_glob_contributed: bool,
    /// An extern-anchored glob contributed.
    absolute_glob_contributed: bool,
    /// A namespace-known item terminated the walk at this scope.
    terminal: bool,
}

/// Flatten body_nested scopes into a single [`Imports`] for expansion.
fn flatten_body_nested(body_nested: &[(Imports, usize)]) -> Imports {
    let mut result = Imports::new();
    for (imports, _) in body_nested {
        for (name, targets) in &imports.named {
            result
                .named
                .entry(name.clone())
                .or_default()
                .extend(targets.clone());
        }
        result.globs.extend(imports.globs.clone());
    }
    result
}

/// Source span as a `(start, end)` pair of line/column positions.
type Span = (LineColumn, LineColumn);

fn span_of<T: Spanned>(t: &T) -> Span {
    let s = t.span();
    (s.start(), s.end())
}

/// True when `inner` lies completely inside `outer`.
fn span_contains(outer: Span, inner: Span) -> bool {
    inner.0 >= outer.0 && inner.1 <= outer.1
}

/// Strip parentheses: `((expr)).await` still exposes the base expression.
fn strip_parens(e: &syn::Expr) -> &syn::Expr {
    match e {
        syn::Expr::Paren(p) => strip_parens(&p.expr),
        _ => e,
    }
}

/// True when `f` is annotated `#[test]` or `#[tokio::test]` (with or
/// without attribute arguments such as `flavor = "multi_thread"`).
fn is_test_fn(f: &ItemFn) -> bool {
    f.attrs.iter().any(|attr| {
        let names: Vec<String> = attr
            .path()
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        matches!(names.as_slice(), ["test"] | ["tokio", "test"])
    })
}

/// True when the file path has a component named exactly `tests`
/// (a directory component; a file named `tests.rs` does not match).
fn under_tests_dir(file: &Path) -> bool {
    file.components()
        .any(|c| matches!(c, std::path::Component::Normal(name) if name == OsStr::new("tests")))
}

/// True when `m` is annotated exactly `#[cfg(test)]` (attribute path
/// `cfg`, meta list tokens `test`). Other shapes — `cfg(all(test, ..))`,
/// `cfg_attr` — are deliberately not treated as cfg(test): a miss is a
/// false negative, never a false positive.
fn is_cfg_test_mod(m: &syn::ItemMod) -> bool {
    m.attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && matches!(&attr.meta, syn::Meta::List(list) if list.tokens.to_string() == "test")
    })
}

/// Scan-scope context threaded through [`scan_items`] recursion.
/// `under_tests_dir` is derived once from the file path; `in_cfg_test`
/// becomes sticky when descending into an inline `#[cfg(test)]` module
/// and is never cleared downward.
#[derive(Clone, Copy)]
struct ScanCtx {
    under_tests_dir: bool,
    in_cfg_test: bool,
}

/// Walk a use tree, populating an [`Imports`] multimap.
///
/// `absolute` is true when the containing `use` statement has a leading `::`,
/// causing targets to be prefixed with `"::"`.
fn collect_use_tree(tree: &syn::UseTree, prefix: String, imports: &mut Imports, absolute: bool) {
    match tree {
        syn::UseTree::Path(p) => {
            let next = if prefix.is_empty() {
                if absolute {
                    format!("::{}", p.ident)
                } else {
                    p.ident.to_string()
                }
            } else {
                format!("{prefix}::{}", p.ident)
            };
            collect_use_tree(&p.tree, next, imports, false);
        }
        syn::UseTree::Name(n) => {
            let target = if prefix.is_empty() {
                if absolute {
                    format!("::{}", n.ident)
                } else {
                    n.ident.to_string()
                }
            } else {
                format!("{prefix}::{}", n.ident)
            };
            imports
                .named
                .entry(n.ident.to_string())
                .or_default()
                .push(target);
        }
        syn::UseTree::Rename(r) => {
            let target = if prefix.is_empty() {
                if absolute {
                    format!("::{}", r.ident)
                } else {
                    r.ident.to_string()
                }
            } else {
                format!("{prefix}::{}", r.ident)
            };
            imports
                .named
                .entry(r.rename.to_string())
                .or_default()
                .push(target);
        }
        syn::UseTree::Group(g) => {
            for inner in &g.items {
                collect_use_tree(inner, prefix.clone(), imports, absolute);
            }
        }
        syn::UseTree::Glob(_) => {
            if !prefix.is_empty() || absolute {
                let glob_root = if prefix.is_empty() {
                    "::".to_string()
                } else {
                    prefix.clone()
                };
                imports.globs.push(glob_root);
            }
        }
    }
}

/// Register one module-level item into the imports map.
fn collect_item(item: &Item, imports: &mut Imports) {
    match item {
        Item::Use(use_item) => {
            let absolute = use_item.leading_colon.is_some();
            collect_use_tree(&use_item.tree, String::new(), imports, absolute);
        }
        Item::Fn(f) => {
            imports.items_value.insert(f.sig.ident.to_string());
        }
        Item::Const(c) => {
            imports.items_value.insert(c.ident.to_string());
        }
        Item::Static(s) => {
            imports.items_value.insert(s.ident.to_string());
        }
        Item::Struct(s) => {
            imports.items_type.insert(s.ident.to_string());
            if matches!(s.fields, syn::Fields::Unnamed(_) | syn::Fields::Unit) {
                imports.items_value.insert(s.ident.to_string());
            }
        }
        Item::Enum(e) => {
            imports.items_type.insert(e.ident.to_string());
        }
        Item::Union(u) => {
            imports.items_type.insert(u.ident.to_string());
        }
        Item::Trait(t) => {
            imports.items_type.insert(t.ident.to_string());
        }
        Item::Type(t) => {
            imports.items_type.insert(t.ident.to_string());
        }
        Item::Mod(m) => {
            imports.items_type.insert(m.ident.to_string());
        }
        Item::ExternCrate(e) => {
            if let Some((_, rename)) = &e.rename {
                imports
                    .named
                    .entry(rename.to_string())
                    .or_default()
                    .push(format!("::{}", e.ident));
            }
        }
        _ => {}
    }
}

/// Collect imports and items from a list of module-level items.
fn collect_imports(items: &[Item], imports: &mut Imports) {
    for item in items {
        collect_item(item, imports);
    }
}

/// Extract the defining name from an item, if it has one.
fn item_name(item: &Item) -> Option<String> {
    match item {
        Item::Fn(f) => Some(f.sig.ident.to_string()),
        Item::Const(c) => Some(c.ident.to_string()),
        Item::Static(s) => Some(s.ident.to_string()),
        Item::Struct(s) => Some(s.ident.to_string()),
        Item::Enum(e) => Some(e.ident.to_string()),
        Item::Union(u) => Some(u.ident.to_string()),
        Item::Trait(t) => Some(t.ident.to_string()),
        Item::Type(t) => Some(t.ident.to_string()),
        Item::Mod(m) => Some(m.ident.to_string()),
        Item::ExternCrate(e) => Some(
            e.rename
                .as_ref()
                .map(|(_, ident)| ident.to_string())
                .unwrap_or_else(|| e.ident.to_string()),
        ),
        _ => None,
    }
}

/// Memo key: expanded path plus the sorted branch-local visited set.
type MemoKey = (String, Vec<String>);

/// Expansion memo keyed by state `(path, visited_sorted)`.
type Memo = HashMap<MemoKey, Vec<(String, Option<usize>)>>;

/// Expand a path through named imports and glob roots, returning all
/// possible resolved readings tagged with the scope depth of the glob
/// that produced them (`Some(depth)`) or `None` for explicit
/// (named-target / as-written) readings. Memoized by path plus the
/// branch-local visited set and served at every depth; the memo is
/// local to a single expansion call and cycle-safe.
fn expand_readings(
    path: &str,
    chain: &[Imports],
    body_top: &Imports,
    body_nested: &[(Imports, usize)],
) -> Vec<(String, Option<usize>)> {
    #[cfg(test)]
    EXPAND_CALLS.with(|c| c.set(0));
    if path.starts_with("::") {
        return vec![(path.to_string(), None)];
    }
    let flat = flatten_body_nested(body_nested);
    // Flattened body_nested globs sit at the deepest scope; use a depth
    // beyond every real block-nesting depth so their products order
    // deeper than body_top (500) and the module chain (< 500).
    let nested_depth = 1000 + body_nested.iter().map(|(_, d)| *d).max().unwrap_or(0);
    let mut memo: Memo = HashMap::new();
    let visited: HashSet<String> = HashSet::new();
    expand_inner(
        path,
        chain,
        body_top,
        &flat,
        nested_depth,
        &mut memo,
        &visited,
    )
}

#[cfg(test)]
thread_local! {
    static EXPAND_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Expand one state `(path, visited)`. Results are memoized under the
/// full `(path, visited_sorted)` key and served at every depth; the memo
/// lives only for one `expand_readings` call.
fn expand_inner(
    path: &str,
    chain: &[Imports],
    body_top: &Imports,
    body_nested: &Imports,
    nested_depth: usize,
    memo: &mut Memo,
    visited: &HashSet<String>,
) -> Vec<(String, Option<usize>)> {
    #[cfg(test)]
    EXPAND_CALLS.with(|c| c.set(c.get() + 1));
    // Cycle truncation depends on visited-set membership, not order, so
    // the memo key sorts the set once per call.
    let mut visited_sorted: Vec<String> = visited.iter().cloned().collect();
    visited_sorted.sort();
    let key = (path.to_string(), visited_sorted);
    if let Some(cached) = memo.get(&key) {
        return cached.clone();
    }

    // splitn(2, "..") always yields at least one part, but spell the
    // invariant out instead of unwrapping (lint-unwrap discipline).
    let mut parts = path.splitn(2, "::");
    let leading = parts.next().unwrap_or_default();
    debug_assert!(!leading.is_empty(), "splitn yields a first part");
    let rest = parts.next();

    // Cycle detection: return the truncation directly (O(1), uncached).
    if visited.contains(leading) {
        return vec![(path.to_string(), None)];
    }

    let mut new_visited = visited.clone();
    new_visited.insert(leading.to_string());

    let mut result: Vec<(String, Option<usize>)> = Vec::new();

    // Look up in named maps (body_nested first, then body_top, then chain reversed)
    let mut found = false;

    for imports in std::iter::once(body_nested)
        .chain(std::iter::once(body_top))
        .chain(chain.iter().rev())
    {
        if let Some(targets) = imports.named.get(leading) {
            found = true;
            for target in targets {
                let new_path = match rest {
                    Some(r) => format!("{target}::{r}"),
                    None => target.clone(),
                };
                let branch_visited = new_visited.clone();
                result.extend(expand_inner(
                    &new_path,
                    chain,
                    body_top,
                    body_nested,
                    nested_depth,
                    memo,
                    &branch_visited,
                ));
            }
        }
    }

    // If not found in named maps, branch through globs — but skip when
    // the leading segment is already a known crate name (first segment of
    // any resolved glob root).
    if !found {
        // Globs carry their scope depth so glob-derived expansion
        // products can block the named precedence rule from inner scopes.
        let scoped_globs: Vec<(&String, usize)> = body_nested
            .globs
            .iter()
            .map(|g| (g, nested_depth))
            .chain(body_top.globs.iter().map(|g| (g, 500)))
            .chain(
                chain
                    .iter()
                    .enumerate()
                    .flat_map(|(i, s)| s.globs.iter().map(move |g| (g, i + 1))),
            )
            .collect();

        if scoped_globs.is_empty() {
            result.push((path.to_string(), None));
        } else {
            // Collect known crate names from resolved glob roots
            let known_firsts: HashSet<String> = scoped_globs
                .iter()
                .flat_map(|(g, _)| resolve_glob_root(g, chain, body_top, body_nested))
                .filter_map(|r| r.split("::").next().map(|s| s.to_string()))
                .collect();

            if known_firsts.contains(leading) {
                // Leading segment is a known crate name; emit as-is
                result.push((path.to_string(), None));
            } else {
                // Leading segment is not a known crate name (first
                // segment of any resolved glob root); emit the original
                // path as a fallback (extern crate / crate root reference) AND
                // branch through globs for additional candidate readings.
                // Branch products are GLOB-derived: they must never count as
                // the explicit named reading of the bounding rule.
                result.push((path.to_string(), None));
                for (glob, gdepth) in &scoped_globs {
                    for resolved in resolve_glob_root(glob, chain, body_top, body_nested) {
                        if leading == *glob {
                            // Leading segment is the glob root itself; replace it
                            if let Some(r) = rest {
                                result.push((format!("{resolved}::{r}"), Some(*gdepth)));
                            } else {
                                result.push((resolved.clone(), Some(*gdepth)));
                            }
                        } else {
                            // Prepend resolved root to the leading segment
                            if let Some(r) = rest {
                                result.push((format!("{resolved}::{leading}::{r}"), Some(*gdepth)));
                            } else {
                                result.push((format!("{resolved}::{leading}"), Some(*gdepth)));
                            }
                        }
                    }
                }
            }
        }
    }

    // Deduplicate
    let mut seen = HashSet::new();
    result.retain(|s| seen.insert(s.0.clone()));

    // The key carries the exact branch-local visited set: a result
    // computed under one visited state is valid only for that state.
    memo.insert(key, result.clone());
    result
}

/// Resolve a glob root through named maps, unioning across all scopes
/// (body_nested → body_top → chain). Returns all resolved roots; if no
/// named binding exists for the first segment, returns the glob root as-is.
fn resolve_glob_root(
    glob: &str,
    chain: &[Imports],
    body_top: &Imports,
    body_nested: &Imports,
) -> Vec<String> {
    let segments: Vec<&str> = glob.split("::").collect();
    if segments.is_empty() {
        return vec![glob.to_string()];
    }

    let first = segments[0];
    let rest = &segments[1..];

    // Union readings across all scopes (not first-hit)
    let mut result = HashSet::new();
    for imports in std::iter::once(body_nested)
        .chain(std::iter::once(body_top))
        .chain(chain.iter().rev())
    {
        if let Some(targets) = imports.named.get(first) {
            for target in targets {
                if rest.is_empty() {
                    result.insert(target.clone());
                } else {
                    result.insert(format!("{target}::{}", rest.join("::")));
                }
            }
        }
    }

    if result.is_empty() {
        vec![glob.to_string()]
    } else {
        result.into_iter().collect()
    }
}

/// Shared path resolution for one test fn via candidate-set walk.
trait ResolvesPaths {
    fn chain(&self) -> &[Imports];
    fn body_top(&self) -> &Imports;
    fn body_nested(&self) -> &[(Imports, usize)];
    fn non_terminal_locals(&self) -> &HashSet<String>;

    /// Push the candidate readings for `name` contributed by one
    /// scope's import map, and report what the scope contributed.
    /// `prov_depth` and `from_body_top_or_chain` tag `Named` provenance
    /// for the bounding precedence rules; `terminal_items` runs the
    /// namespace-known-item termination check when given (`Some` for
    /// body_top / chain scopes, `None` for the non-terminal
    /// body_nested scopes). The cross-scope bare-artifact fallback is
    /// deliberately not part of this helper.
    fn push_scope_readings(
        &self,
        imports: &Imports,
        prov_depth: usize,
        from_body_top_or_chain: bool,
        terminal_items: Option<&HashSet<String>>,
        name: &str,
        out: &mut Vec<Candidate>,
    ) -> ScopeContribution {
        /// True when a glob path starts with a relative qualifier
        /// (`crate`, `super`, `self`) — such globs cannot reach the
        /// extern prelude, so the original name reading must be retained.
        fn is_relative_glob(glob: &str) -> bool {
            matches!(
                glob.split("::").next().unwrap_or(""),
                "crate" | "super" | "self"
            )
        }

        let mut contribution = ScopeContribution::default();

        if let Some(targets) = imports.named.get(name) {
            contribution.had_named_binding = true;
            for target in targets {
                for (expanded, glob_depth) in
                    expand_readings(target, self.chain(), self.body_top(), self.body_nested())
                {
                    // Glob-branched expansion products carry glob
                    // provenance; only direct readings are Named.
                    let provenance = match glob_depth {
                        Some(d) => Provenance::Glob { depth: d },
                        None => Provenance::Named {
                            depth: prov_depth,
                            from_body_top_or_chain,
                        },
                    };
                    out.push(Candidate {
                        path: expanded,
                        provenance,
                    });
                }
            }
        }

        // Namespace-known items are terminal: the walk stops after
        // this scope (no glob candidates from it, no later scopes).
        if let Some(items) = terminal_items
            && items.contains(name)
        {
            out.push(Candidate {
                path: "<local>".to_string(),
                provenance: Provenance::Local,
            });
            contribution.terminal = true;
            return contribution;
        }

        // Flatten body_nested once for resolve_glob_root
        if !imports.globs.is_empty() {
            let flat_bn = flatten_body_nested(self.body_nested());
            for glob in &imports.globs {
                for resolved in resolve_glob_root(glob, self.chain(), self.body_top(), &flat_bn) {
                    if name == glob.as_str() {
                        out.push(Candidate {
                            path: resolved.clone(),
                            provenance: Provenance::Glob { depth: prov_depth },
                        });
                        if is_relative_glob(glob) {
                            contribution.relative_glob_contributed = true;
                        } else {
                            contribution.absolute_glob_contributed = true;
                        }
                    } else if resolved.split("::").next().unwrap_or("") != name {
                        out.push(Candidate {
                            path: format!("{resolved}::{name}"),
                            provenance: Provenance::Glob { depth: prov_depth },
                        });
                        if is_relative_glob(glob) {
                            contribution.relative_glob_contributed = true;
                        } else {
                            contribution.absolute_glob_contributed = true;
                        }
                    }
                }
            }
        }

        contribution
    }

    /// Build the candidate set for `name`.
    /// `value_ns` = true for single-segment (value) lookups, false for qualified first-segment.
    ///
    /// Identical readings dedup to one candidate with the innermost
    /// (greatest) depth retained; conflicting readings are untouched.
    fn candidates(&self, name: &str, value_ns: bool) -> Vec<Candidate> {
        let mut result = Vec::new();
        let mut had_named_binding = false;
        let mut relative_glob_contributed = false;
        let mut absolute_glob_contributed = false;

        // 1. non_terminal_locals (value lookups only)
        if value_ns && self.non_terminal_locals().contains(name) {
            result.push(Candidate {
                path: "<local>".to_string(),
                provenance: Provenance::Local,
            });
        }

        // 2. body_nested scopes (non-terminal: named + globs, no items check)
        for (imports, depth) in self.body_nested() {
            let contribution =
                self.push_scope_readings(imports, *depth + 1000, false, None, name, &mut result);
            had_named_binding |= contribution.had_named_binding;
            relative_glob_contributed |= contribution.relative_glob_contributed;
            absolute_glob_contributed |= contribution.absolute_glob_contributed;
        }

        // 3. body_top + chain (unified: named + items terminal + globs)
        // body_top
        {
            let scope = self.body_top();
            let items = if value_ns {
                &scope.items_value
            } else {
                &scope.items_type
            };
            let contribution =
                self.push_scope_readings(scope, 500, true, Some(items), name, &mut result);
            had_named_binding |= contribution.had_named_binding;
            relative_glob_contributed |= contribution.relative_glob_contributed;
            absolute_glob_contributed |= contribution.absolute_glob_contributed;
            if contribution.terminal {
                return dedup_candidates(result); // TERMINAL
            }
        }

        // chain
        for (rev_index, scope) in self.chain().iter().rev().enumerate() {
            let prov_depth = self.chain().len() - rev_index;
            let items = if value_ns {
                &scope.items_value
            } else {
                &scope.items_type
            };
            let contribution =
                self.push_scope_readings(scope, prov_depth, true, Some(items), name, &mut result);
            had_named_binding |= contribution.had_named_binding;
            relative_glob_contributed |= contribution.relative_glob_contributed;
            absolute_glob_contributed |= contribution.absolute_glob_contributed;
            if contribution.terminal {
                return dedup_candidates(result); // TERMINAL
            }
        }

        // When any glob (relative or extern-anchored) contributed candidates
        // and no named binding was found, also retain the original name reading
        // (extern-prelude / as-written). Without this, an extern-anchored glob
        // like `use tracing_subscriber::prelude::*;` swallows the literal
        // reading of "tokio" — candidates become
        // {tracing_subscriber::prelude::tokio} and the real tokio::spawn is
        // lost. The self-prefix guard (skip when name equals the glob root's
        // first segment) already protects the `use tokio::*;` + name "tokio"
        // self-reference case.
        if (relative_glob_contributed || absolute_glob_contributed) && !had_named_binding {
            result.push(Candidate {
                path: name.to_string(),
                provenance: Provenance::BareArtifact,
            });
        }

        dedup_candidates(result)
    }

    /// True when `path` denotes a timeout target (bounding).
    fn is_bounding_path(&self, path: &syn::Path) -> bool {
        self.resolves_to_target(path, &TIMEOUT_TARGETS)
    }

    /// True when `path` denotes an awaited free-fn call that is finite
    /// by contract (`tokio::time::sleep`, `tokio::task::yield_now`):
    /// awaiting it never blocks indefinitely, so it is never an
    /// unbounded-wait site.
    fn is_finite_call_path(&self, path: &syn::Path) -> bool {
        self.resolves_to_target(path, &FINITE_CALL_TARGETS)
    }

    /// Resolve `path` through the import chain (same precedence rules
    /// as bounding) and report whether any surviving reading lands in
    /// `targets`.
    fn resolves_to_target(&self, path: &syn::Path, targets: &[&str]) -> bool {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let qualified = segments.join("::");

        // Leading colon bypasses aliases
        if path.leading_colon.is_some() {
            return targets.contains(&qualified.as_str());
        }

        let candidates: Vec<Candidate> = if segments.len() == 1 {
            self.candidates(&segments[0], true)
        } else {
            let first_candidates = self.candidates(&segments[0], false);
            if first_candidates.is_empty() {
                // Literal fallback: the original/extern joined path
                vec![Candidate {
                    path: qualified.clone(),
                    provenance: Provenance::Literal,
                }]
            } else {
                let rest = segments[1..].join("::");
                first_candidates
                    .into_iter()
                    .map(|c| Candidate {
                        path: format!("{}::{}", c.path, rest),
                        // The as-written first segment joined with the rest
                        // IS the literal/extern joined path (rule 2 reading).
                        // Only bare single-segment calls keep the
                        // BareArtifact token — it never resolves.
                        provenance: if matches!(c.provenance, Provenance::BareArtifact) {
                            Provenance::Literal
                        } else {
                            c.provenance
                        },
                    })
                    .collect()
            }
        };

        // Filter out BareArtifact candidates for bounding
        let non_bare: Vec<&Candidate> = candidates
            .iter()
            .filter(|c| !matches!(c.provenance, Provenance::BareArtifact))
            .collect();

        // Local reading blocks all rules
        if non_bare
            .iter()
            .any(|c| matches!(c.provenance, Provenance::Local))
        {
            return false;
        }

        // Collect by provenance
        let named: Vec<&Candidate> = non_bare
            .iter()
            .filter(|c| matches!(c.provenance, Provenance::Named { .. }))
            .copied()
            .collect();
        let globs: Vec<&Candidate> = non_bare
            .iter()
            .filter(|c| matches!(c.provenance, Provenance::Glob { .. }))
            .copied()
            .collect();
        let literals: Vec<&Candidate> = non_bare
            .iter()
            .filter(|c| matches!(c.provenance, Provenance::Literal))
            .copied()
            .collect();

        // Rule 1: single Named from body_top/chain, no inner glob, no other Named
        if named.len() == 1
            && let Provenance::Named {
                depth,
                from_body_top_or_chain,
            } = named[0].provenance
            && from_body_top_or_chain
        {
            let c = named[0];
            let glob_blocks = globs.iter().any(|g| {
                if let Provenance::Glob { depth: g_depth } = g.provenance {
                    g_depth > depth
                } else {
                    false
                }
            });
            if !glob_blocks {
                let normalized = c.path.strip_prefix("::").unwrap_or(&c.path);
                if targets.contains(&normalized) {
                    return true;
                }
            }
        }

        // Rule 2: Literal candidate bounds when no Named and no Local
        if named.is_empty() && !literals.is_empty() {
            for c in &literals {
                let normalized = c.path.strip_prefix("::").unwrap_or(&c.path);
                if targets.contains(&normalized) {
                    return true;
                }
            }
        }

        // Rule 3: all non-artifact candidates are Glob-derived, singleton
        if named.is_empty() && literals.is_empty() && !globs.is_empty() {
            let all_glob = non_bare
                .iter()
                .all(|c| matches!(c.provenance, Provenance::Glob { .. }));
            if all_glob && globs.len() == 1 {
                let c = globs[0];
                let normalized = c.path.strip_prefix("::").unwrap_or(&c.path);
                if targets.contains(&normalized) {
                    return true;
                }
            }
        }

        false
    }

    /// True when `path` denotes a wait-call target (detection).
    fn is_wait_path(&self, path: &syn::Path) -> bool {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let qualified = segments.join("::");

        if path.leading_colon.is_some() {
            return WAIT_CALL_TARGETS.contains(&qualified.as_str());
        }

        let candidates: Vec<Candidate> = if segments.len() == 1 {
            self.candidates(&segments[0], true)
        } else {
            let first_candidates = self.candidates(&segments[0], false);
            if first_candidates.is_empty() {
                return WAIT_CALL_TARGETS.contains(&qualified.as_str());
            }
            let rest = segments[1..].join("::");
            first_candidates
                .into_iter()
                .map(|c| Candidate {
                    path: format!("{}::{}", c.path, rest),
                    provenance: c.provenance,
                })
                .collect()
        };

        candidates.iter().any(|c| {
            let normalized = c.path.strip_prefix("::").unwrap_or(&c.path);
            WAIT_CALL_TARGETS.contains(&normalized)
        })
    }
}

/// Collect binding names from a pattern (ident, tuple/struct
/// destructuring, reference, type-annotated, ...).
struct PatIdents<'a> {
    names: &'a mut HashSet<String>,
}

impl Visit<'_> for PatIdents<'_> {
    fn visit_pat(&mut self, pat: &syn::Pat) {
        if let syn::Pat::Ident(pi) = pat {
            self.names.insert(pi.ident.to_string());
        }
        visit::visit_pat(self, pat);
    }
}

/// Binding form of a ledger record. The resolution fallback for the
/// collect-and-await drain idiom applies only to
/// [`BindingKind::Pattern`] re-bindings (for-loop, match-arm,
/// let-condition): those re-bind a name through iteration or
/// destructuring, which is the drain-loop shape. `let` statements and
/// parameters declare fresh values — an innermost non-spawn binding of
/// those kinds is an ordinary binding and never falls back to
/// reporting.
#[derive(Clone, Copy)]
enum BindingKind {
    /// `let` statement binding.
    Let,
    /// Fn signature parameter.
    Param,
    /// Closure parameter.
    ClosureParam,
    /// For-loop, match-arm, or let-condition (`if let` / `while let`)
    /// pattern binding.
    Pattern,
}

/// One binding occurrence in the test fn (bd rc-twowa): a pattern
/// ident together with the region where it is visible and whether its
/// initializer spawns. All binding forms are recorded, not just
/// spawn-initialized lets — fn parameters, closure parameters, for-loop
/// patterns, match-arm patterns, and let-conditions included — so a
/// same-name re-binding shadows an outer spawn binding at the use site
/// instead of being invisible to name-only provenance. `is_spawn` is
/// only ever true for [`BindingKind::Let`] records (only lets have
/// initializers).
struct BindingRecord {
    name: String,
    is_spawn: bool,
    kind: BindingKind,
    /// Span of the binding occurrence itself (the pattern ident).
    intro: Span,
    /// Region where the binding is visible: the enclosing block for
    /// `let` patterns, the body block for fn/closure parameters,
    /// for-loop and let-condition bodies, and the arm body for match
    /// arms.
    scope: Span,
}

/// Push one [`BindingRecord`] per `PatIdent` of a pattern. A pattern
/// such as a tuple or struct destructure binds every ident it mentions
/// with the same scope and provenance.
struct PatBindings<'a> {
    ledger: &'a mut Vec<BindingRecord>,
    scope: Span,
    kind: BindingKind,
    is_spawn: bool,
}

impl Visit<'_> for PatBindings<'_> {
    fn visit_pat(&mut self, pat: &syn::Pat) {
        if let syn::Pat::Ident(pi) = pat {
            self.ledger.push(BindingRecord {
                name: pi.ident.to_string(),
                is_spawn: self.is_spawn,
                kind: self.kind,
                intro: span_of(&pi.ident),
                scope: self.scope,
            });
        }
        visit::visit_pat(self, pat);
    }
}

/// Collect body_nested imports and non_terminal_locals from a test fn body.
///
/// depth=0 means we're in the fn block itself (direct statements).
/// depth>0 means we're inside a nested block.
struct BodyNestedCollector<'a> {
    body_nested: &'a mut Vec<(Imports, usize)>,
    non_terminal_locals: &'a mut HashSet<String>,
    depth: usize,
}

impl Visit<'_> for BodyNestedCollector<'_> {
    fn visit_block(&mut self, block: &syn::Block) {
        // Collect use statements from nested blocks only (depth > 0),
        // one Imports entry per block scope with its nesting depth.
        if self.depth > 0 {
            let mut scope_imports = Imports::new();
            for stmt in &block.stmts {
                if let syn::Stmt::Item(Item::Use(use_item)) = stmt {
                    let absolute = use_item.leading_colon.is_some();
                    collect_use_tree(&use_item.tree, String::new(), &mut scope_imports, absolute);
                }
            }
            if !scope_imports.named.is_empty() || !scope_imports.globs.is_empty() {
                self.body_nested.push((scope_imports, self.depth));
            }
        }
        visit::visit_block(self, block);
    }

    fn visit_expr_block(&mut self, e: &syn::ExprBlock) {
        self.depth += 1;
        visit::visit_expr_block(self, e);
        self.depth -= 1;
    }

    fn visit_expr_if(&mut self, e: &syn::ExprIf) {
        self.visit_expr(&e.cond);
        self.depth += 1;
        self.visit_block(&e.then_branch);
        self.depth -= 1;
        if let Some((_, else_branch)) = &e.else_branch {
            self.visit_expr(else_branch);
        }
    }

    fn visit_expr_loop(&mut self, e: &syn::ExprLoop) {
        self.depth += 1;
        self.visit_block(&e.body);
        self.depth -= 1;
    }

    fn visit_expr_for_loop(&mut self, e: &syn::ExprForLoop) {
        PatIdents {
            names: self.non_terminal_locals,
        }
        .visit_pat(&e.pat);
        self.visit_expr(&e.expr);
        self.depth += 1;
        self.visit_block(&e.body);
        self.depth -= 1;
    }

    fn visit_expr_while(&mut self, e: &syn::ExprWhile) {
        self.visit_expr(&e.cond);
        self.depth += 1;
        self.visit_block(&e.body);
        self.depth -= 1;
    }

    fn visit_expr_async(&mut self, e: &syn::ExprAsync) {
        self.depth += 1;
        self.visit_block(&e.block);
        self.depth -= 1;
    }

    fn visit_expr_try_block(&mut self, e: &syn::ExprTryBlock) {
        self.depth += 1;
        self.visit_block(&e.block);
        self.depth -= 1;
    }

    fn visit_expr_unsafe(&mut self, e: &syn::ExprUnsafe) {
        self.depth += 1;
        self.visit_block(&e.block);
        self.depth -= 1;
    }

    fn visit_expr_const(&mut self, e: &syn::ExprConst) {
        self.depth += 1;
        self.visit_block(&e.block);
        self.depth -= 1;
    }

    fn visit_local(&mut self, local: &syn::Local) {
        PatIdents {
            names: self.non_terminal_locals,
        }
        .visit_pat(&local.pat);
        visit::visit_local(self, local);
    }

    fn visit_expr_closure(&mut self, c: &syn::ExprClosure) {
        for arg in &c.inputs {
            PatIdents {
                names: self.non_terminal_locals,
            }
            .visit_pat(arg);
        }
        // Bump depth so closures count as nesting (use statements inside
        // closures reach body_nested, matching the over-report direction).
        self.depth += 1;
        visit::visit_expr_closure(self, c);
        self.depth -= 1;
    }

    fn visit_expr_let(&mut self, e: &syn::ExprLet) {
        PatIdents {
            names: self.non_terminal_locals,
        }
        .visit_pat(&e.pat);
        visit::visit_expr_let(self, e);
    }

    fn visit_arm(&mut self, arm: &syn::Arm) {
        PatIdents {
            names: self.non_terminal_locals,
        }
        .visit_pat(&arm.pat);
        visit::visit_arm(self, arm);
    }

    fn visit_item(&mut self, item: &Item) {
        if self.depth > 0
            && let Some(name) = item_name(item)
        {
            self.non_terminal_locals.insert(name);
        }
        match item {
            Item::Fn(f) => {
                self.depth += 1;
                visit::visit_item_fn(self, f);
                self.depth -= 1;
            }
            Item::Mod(m) => {
                if let Some(content) = &m.content {
                    self.depth += 1;
                    for item in &content.1 {
                        self.visit_item(item);
                    }
                    self.depth -= 1;
                }
            }
            _ => {}
        }
    }
}

fn scan_fn_body(f: &ItemFn, chain: &[Imports], lines: &[&str], findings: &mut Vec<Finding>) {
    // Collect body_top from direct statements via collect_item
    let mut body_top = Imports::new();
    for stmt in &f.block.stmts {
        if let syn::Stmt::Item(item) = stmt {
            collect_item(item, &mut body_top);
        }
    }

    // Collect body_nested (per-block-scope) and non_terminal_locals
    let mut body_nested: Vec<(Imports, usize)> = Vec::new();
    let mut non_terminal_locals = HashSet::new();
    BodyNestedCollector {
        body_nested: &mut body_nested,
        non_terminal_locals: &mut non_terminal_locals,
        depth: 0,
    }
    .visit_block(f.block.as_ref());

    // Sole-binding provenance for the binding-indirection maps: count
    // every pattern-bound ident in the signature and body; a
    // closure-ish binding name must be its only pattern occurrence to
    // stay tracked — a same-named parameter already shadows it.
    let mut pat_counts: HashMap<String, usize> = HashMap::new();
    PatIdentCounts {
        counts: &mut pat_counts,
    }
    .visit_item_fn(f);

    // Pass 0: BindingIndirectionCollector — provenance maps for
    // let-bound IIFE futures and let-bound closures. The third tuple
    // field is the binding's start line: locals shadow outer names
    // only from the binding onward, so a use at or before that line is
    // provably not the binding and must neither mark nor report.
    let mut iife_futures: HashMap<String, (Span, IifeTail, usize)> = HashMap::new();
    let mut bound_closures: HashMap<String, (Span, bool, usize)> = HashMap::new();
    BindingIndirectionCollector {
        chain,
        body_top: &body_top,
        body_nested: &body_nested,
        non_terminal_locals: &non_terminal_locals,
        pat_counts: &pat_counts,
        iife_futures: &mut iife_futures,
        bound_closures: &mut bound_closures,
    }
    .visit_block(f.block.as_ref());

    // Pass 1: InlineClosureCollector — mark closures that execute in
    // the test body (directly invoked and awaited, or sync and
    // directly invoked, or driven through a let-bound binding)
    let mut inline_marks: HashSet<Span> = HashSet::new();
    InlineClosureCollector {
        marks: &mut inline_marks,
        iife_futures: &iife_futures,
        bound_closures: &bound_closures,
    }
    .visit_block(f.block.as_ref());

    // Pass 2: SpawnCollector — the binding ledger (bd rc-twowa). Every
    // pattern-bound ident of the signature and body becomes a record
    // {name, is_spawn, intro, scope}; the consumer resolves an await
    // site to the innermost visible binding, so a non-spawn re-binding
    // suppresses only the awaits it lexically dominates. No
    // sole-binding gate, unlike pass 0 (bd rc-eow0s): multi-binding
    // names stay tracked so the collect-and-await idiom (spawn loop →
    // handle vec → drain loop) keeps reporting — a deliberate
    // asymmetry, conservatism in the reporting direction here, in the
    // suppressing direction there.
    let mut ledger: Vec<BindingRecord> = Vec::new();
    SpawnCollector {
        chain,
        body_top: &body_top,
        body_nested: &body_nested,
        non_terminal_locals: &non_terminal_locals,
        ledger: &mut ledger,
        blocks: Vec::new(),
    }
    .collect_fn(f);

    // Pass 3: TimeoutCollector — collect deadline regions
    let mut regions = Vec::new();
    TimeoutCollector {
        chain,
        body_top: &body_top,
        body_nested: &body_nested,
        non_terminal_locals: &non_terminal_locals,
        future_regions: &mut regions,
    }
    .visit_block(f.block.as_ref());

    // Pass 4: WaitFinder — report unbounded waits
    let mut finder = WaitFinder {
        chain,
        body_top: &body_top,
        body_nested: &body_nested,
        non_terminal_locals: &non_terminal_locals,
        spawned: &ledger,
        future_regions: &regions,
        loop_spans: Vec::new(),
        lines,
        findings: Vec::new(),
        inline: &inline_marks,
        iife_futures: &iife_futures,
    };
    finder.visit_block(f.block.as_ref());
    findings.append(&mut finder.findings);
}

/// Recursively walk items, descending into inline modules with a
/// per-module import chain (root module first, innermost last). Fns
/// enter the body scan when test-attributed, when under a `tests/`
/// path component, or when inside an inline `#[cfg(test)]` subtree.
fn scan_items(
    items: &[Item],
    chain: &[Imports],
    lines: &[&str],
    findings: &mut Vec<Finding>,
    ctx: ScanCtx,
) {
    for item in items {
        match item {
            Item::Fn(f) if is_test_fn(f) || ctx.under_tests_dir || ctx.in_cfg_test => {
                scan_fn_body(f, chain, lines, findings)
            }
            Item::Mod(m) => {
                if let Some(content) = &m.content {
                    let mut map = Imports::new();
                    collect_imports(&content.1, &mut map);
                    let mut sub_chain = chain.to_vec();
                    sub_chain.push(map);
                    let sub_ctx = ScanCtx {
                        under_tests_dir: ctx.under_tests_dir,
                        in_cfg_test: ctx.in_cfg_test || is_cfg_test_mod(m),
                    };
                    scan_items(&content.1, &sub_chain, lines, findings, sub_ctx);
                }
            }
            _ => {}
        }
    }
}

/// Binding ledger (bd rc-twowa): every pattern-bound ident of the test
/// fn becomes a [`BindingRecord`] with its visibility scope and spawn
/// provenance. Collection covers the fn signature (parameters bind for
/// the body block) and the body: `let` patterns (spawn flag from the
/// initializer via [`SpawnCollector::is_spawn_expr`]), closure
/// parameters (scope = closure body), for-loop patterns (scope = loop
/// body), match-arm patterns (scope = the arm body expression span,
/// which equals the block span when the body is a block), and
/// let-conditions of `if`/`while` (scope = then/body block — later
/// let-chain segments are an accepted approximation). The consumer
/// ([`spawned_await_reports`]) resolves an await site to the innermost
/// visible binding instead of matching on a name-only earliest-line
/// map, so a non-spawn re-binding of a spawned name suppresses only
/// the awaits it lexically dominates.
struct SpawnCollector<'a> {
    chain: &'a [Imports],
    body_top: &'a Imports,
    body_nested: &'a [(Imports, usize)],
    non_terminal_locals: &'a HashSet<String>,
    ledger: &'a mut Vec<BindingRecord>,
    /// Enclosing-block stack: the top span is the immediately
    /// enclosing block for `let` bindings (the fn body block is pushed
    /// by [`SpawnCollector::collect_fn`], nested blocks by the default
    /// traversal below).
    blocks: Vec<Span>,
}

impl ResolvesPaths for SpawnCollector<'_> {
    fn chain(&self) -> &[Imports] {
        self.chain
    }
    fn body_top(&self) -> &Imports {
        self.body_top
    }
    fn body_nested(&self) -> &[(Imports, usize)] {
        self.body_nested
    }
    fn non_terminal_locals(&self) -> &HashSet<String> {
        self.non_terminal_locals
    }
}

impl SpawnCollector<'_> {
    /// Approximation: only direct call/method `spawn` initializers are
    /// spawn-classified — a tuple-structured initializer (`let (a, h) =
    /// (x, tokio::spawn(b()));`) is not, so the binding awaits are
    /// suppressed (destructure first, or await the tuple field
    /// expression, which resolves as a call/await base instead).
    fn is_spawn_expr(&self, e: &syn::Expr) -> bool {
        match strip_parens(e) {
            syn::Expr::Call(c) => {
                let syn::Expr::Path(pe) = c.func.as_ref() else {
                    return false;
                };
                self.is_wait_path(&pe.path)
            }
            syn::Expr::MethodCall(mc) => mc.method == "spawn",
            _ => false,
        }
    }

    /// Entry point: record the fn parameters (non-spawn, visible for
    /// the body block), then walk the body with the block stack
    /// primed. Nested fn items are pruned (mirroring [`WaitFinder`]) —
    /// separate functions whose lets never enter the ledger; keeping
    /// them out also closes the Pattern-fallback surface, which checks
    /// name and binding line only.
    fn collect_fn(&mut self, f: &ItemFn) {
        let body_scope = span_of(f.block.as_ref());
        for input in &f.sig.inputs {
            if let syn::FnArg::Typed(pt) = input {
                self.record(&pt.pat, body_scope, BindingKind::Param, false);
            }
        }
        self.visit_block(f.block.as_ref());
    }

    fn record(&mut self, pat: &syn::Pat, scope: Span, kind: BindingKind, is_spawn: bool) {
        PatBindings {
            ledger: &mut *self.ledger,
            scope,
            kind,
            is_spawn,
        }
        .visit_pat(pat);
    }

    /// Record the patterns of every let-condition segment of an
    /// `if`/`while` condition (a let-chain nests one `ExprLet` per
    /// segment). Scope is the then/body block; awaits in later chain
    /// segments resolving to an earlier segment's binding is an
    /// accepted approximation (nightly-only shape).
    fn record_cond_binds(&mut self, cond: &syn::Expr, scope: Span) {
        let mut pats = Vec::new();
        let_cond_pats(cond, &mut pats);
        for pat in pats {
            self.record(pat, scope, BindingKind::Pattern, false);
        }
    }
}

/// Collect the patterns of `ExprLet` nodes reachable in a condition:
/// the let itself, a let-chain (`&&` of let segments), and grouping.
fn let_cond_pats<'a>(e: &'a syn::Expr, pats: &mut Vec<&'a syn::Pat>) {
    match e {
        syn::Expr::Let(el) => {
            pats.push(&el.pat);
            let_cond_pats(&el.expr, pats);
        }
        syn::Expr::Binary(b) => {
            let_cond_pats(&b.left, pats);
            let_cond_pats(&b.right, pats);
        }
        syn::Expr::Paren(p) => let_cond_pats(&p.expr, pats),
        syn::Expr::Group(g) => let_cond_pats(&g.expr, pats),
        _ => {}
    }
}

impl Visit<'_> for SpawnCollector<'_> {
    fn visit_item_fn(&mut self, _f: &ItemFn) {
        // Nested fn items are separate functions, out of scope.
    }

    fn visit_impl_item_fn(&mut self, _f: &syn::ImplItemFn) {
        // Associated fns in impl blocks are separate functions, out of scope.
    }

    fn visit_trait_item_fn(&mut self, _f: &syn::TraitItemFn) {
        // Trait fns are separate functions, out of scope.
    }

    fn visit_block(&mut self, block: &syn::Block) {
        self.blocks.push(span_of(block));
        visit::visit_block(self, block);
        self.blocks.pop();
    }

    fn visit_local(&mut self, local: &syn::Local) {
        // The collector only enters through collect_fn's body visit, so
        // the block stack is never empty here; the guard keeps that
        // invariant non-panicking.
        if let Some(scope) = self.blocks.last().copied() {
            let is_spawn = local
                .init
                .as_ref()
                .is_some_and(|init| self.is_spawn_expr(&init.expr));
            self.record(&local.pat, scope, BindingKind::Let, is_spawn);
        }
        visit::visit_local(self, local);
    }

    /// Closure parameters bind for the closure body.
    fn visit_expr_closure(&mut self, c: &syn::ExprClosure) {
        let scope = span_of(c.body.as_ref());
        for arg in &c.inputs {
            self.record(arg, scope, BindingKind::ClosureParam, false);
        }
        visit::visit_expr_closure(self, c);
    }

    /// A for-loop pattern binds for the loop body only.
    fn visit_expr_for_loop(&mut self, f: &syn::ExprForLoop) {
        self.record(&f.pat, span_of(&f.body), BindingKind::Pattern, false);
        visit::visit_expr_for_loop(self, f);
    }

    /// A match-arm pattern binds for the arm body; the body expression
    /// span equals the block span when the arm is a block.
    fn visit_arm(&mut self, arm: &syn::Arm) {
        self.record(
            &arm.pat,
            span_of(arm.body.as_ref()),
            BindingKind::Pattern,
            false,
        );
        visit::visit_arm(self, arm);
    }

    /// `if let` patterns bind for the then-block.
    fn visit_expr_if(&mut self, e: &syn::ExprIf) {
        self.record_cond_binds(&e.cond, span_of(&e.then_branch));
        visit::visit_expr_if(self, e);
    }

    /// `while let` patterns bind for the loop body.
    fn visit_expr_while(&mut self, e: &syn::ExprWhile) {
        self.record_cond_binds(&e.cond, span_of(&e.body));
        visit::visit_expr_while(self, e);
    }
}

/// Pattern-bound ident occurrence counts across a fn signature and
/// body — every fn parameter, `let` pattern, closure parameter,
/// for-loop pattern, match-arm pattern, and let-condition mention,
/// nested fn items included.
/// Feeds sole-binding provenance: a tracked binding-indirection name
/// must occur exactly once.
struct PatIdentCounts<'a> {
    counts: &'a mut HashMap<String, usize>,
}

impl Visit<'_> for PatIdentCounts<'_> {
    fn visit_pat(&mut self, pat: &syn::Pat) {
        if let syn::Pat::Ident(pi) = pat {
            *self.counts.entry(pi.ident.to_string()).or_insert(0) += 1;
        }
        visit::visit_pat(self, pat);
    }
}

/// Provenance maps for binding-indirection detection (bd rc-eow0s):
/// `let`-bound futures built by a directly-invoked closure
/// (`let f = (|| async { .. })();`, awaited later) and `let`-bound
/// closures (`let c = || { .. };`, called or awaited later). Sole
/// binding provenance keeps the maps conservative: a name is tracked
/// only when its closure-ish `let` is the only pattern occurrence in
/// the fn body — any other binding (second `let`, for-loop pattern,
/// match arm, let-condition, destructuring mention) drops it, a false
/// negative by design. Tail classification and wait resolution go
/// through the full candidate-set walk, so aliased/globbed wait paths
/// resolve per the same rules as inline sites (mission 267).
struct BindingIndirectionCollector<'a> {
    chain: &'a [Imports],
    body_top: &'a Imports,
    body_nested: &'a [(Imports, usize)],
    non_terminal_locals: &'a HashSet<String>,
    pat_counts: &'a HashMap<String, usize>,
    iife_futures: &'a mut HashMap<String, (Span, IifeTail, usize)>,
    bound_closures: &'a mut HashMap<String, (Span, bool, usize)>,
}

impl ResolvesPaths for BindingIndirectionCollector<'_> {
    fn chain(&self) -> &[Imports] {
        self.chain
    }
    fn body_top(&self) -> &Imports {
        self.body_top
    }
    fn body_nested(&self) -> &[(Imports, usize)] {
        self.body_nested
    }
    fn non_terminal_locals(&self) -> &HashSet<String> {
        self.non_terminal_locals
    }
}

impl Visit<'_> for BindingIndirectionCollector<'_> {
    fn visit_local(&mut self, local: &syn::Local) {
        if let Some(init) = &local.init
            && let syn::Pat::Ident(pi) = &local.pat
            && self.pat_counts.get(&pi.ident.to_string()).copied() == Some(1)
        {
            let name = pi.ident.to_string();
            match strip_parens(&init.expr) {
                // `let f = (|| async { .. })();` — IIFE future; the
                // stored class decides what its binding await reports.
                syn::Expr::Call(c) => {
                    if let syn::Expr::Closure(cl) = strip_parens(&c.func) {
                        let tail = classify_iife_tail(self, c);
                        self.iife_futures
                            .insert(name, (span_of(cl), tail, span_of(local).0.line));
                    }
                }
                // `let c = || { .. };` — bound closure. Sync-executable
                // mirrors the InlineClosureCollector direct-call rule:
                // not `async ||`, body neither an async nor a try
                // block.
                syn::Expr::Closure(cl) => {
                    let sync_exec = cl.asyncness.is_none()
                        && !matches!(
                            strip_parens(&cl.body),
                            syn::Expr::Async(_) | syn::Expr::TryBlock(_)
                        );
                    self.bound_closures
                        .insert(name, (span_of(cl), sync_exec, span_of(local).0.line));
                }
                _ => {}
            }
        }
        visit::visit_local(self, local);
    }
}

/// Mark closures that execute in the test body: a closure is marked
/// when it is the callee of a directly-awaited call (the await drives
/// the closure body inline, regardless of closure kind), or when it is
/// synchronous — not `async ||`, body neither an async block nor a try
/// block — and directly invoked, so its statements run at call time.
/// An async-block body on a sync closure only builds a future at call
/// time, so it is not marked by the direct-call rule; a try-block body
/// is a nightly-only shape, excluded conservatively. Two
/// binding-indirection sources extend the same rule (bd rc-eow0s):
/// `.await` on a let-bound IIFE future, and `.await` on a call of a
/// let-bound closure (the await drives the built future inline) or a
/// direct call of a let-bound sync-executable closure — future-builder
/// closures called bare stay unmarked until awaited. Traversal is the
/// default one on purpose: marks are collected body-wide, and the
/// consumers ([`WaitFinder`], [`LoopAwaitCollector`]) decide at their
/// own prune points which marked closures to unroll.
struct InlineClosureCollector<'a> {
    marks: &'a mut HashSet<Span>,
    iife_futures: &'a HashMap<String, (Span, IifeTail, usize)>,
    bound_closures: &'a HashMap<String, (Span, bool, usize)>,
}

impl Visit<'_> for InlineClosureCollector<'_> {
    fn visit_expr_await(&mut self, e: &syn::ExprAwait) {
        let base = strip_parens(&e.base);
        let use_line = span_of(e).0.line;
        if let syn::Expr::Call(c) = base
            && let syn::Expr::Closure(cl) = strip_parens(&c.func)
        {
            self.marks.insert(span_of(cl));
        }
        // Binding-driven marks require the use site to lie strictly
        // after the binding line: a local shadows outer names only
        // from its binding onward, so an earlier same-name await
        // targets something else (parameter, import, static).
        match base {
            // `f.await` on a let-bound IIFE future.
            syn::Expr::Path(pe) if pe.path.segments.len() == 1 => {
                if let Some((sp, _, bind_line)) = self
                    .iife_futures
                    .get(&pe.path.segments[0].ident.to_string())
                    && use_line > *bind_line
                {
                    self.marks.insert(*sp);
                }
            }
            // `c().await` driving a let-bound closure-built future.
            syn::Expr::Call(c) => {
                if let syn::Expr::Path(pe) = strip_parens(&c.func)
                    && pe.path.segments.len() == 1
                    && let Some((sp, _, bind_line)) = self
                        .bound_closures
                        .get(&pe.path.segments[0].ident.to_string())
                    && use_line > *bind_line
                {
                    self.marks.insert(*sp);
                }
            }
            _ => {}
        }
        visit::visit_expr_await(self, e);
    }

    fn visit_expr_call(&mut self, call: &syn::ExprCall) {
        if let syn::Expr::Closure(cl) = strip_parens(&call.func)
            && cl.asyncness.is_none()
            && !matches!(
                strip_parens(&cl.body),
                syn::Expr::Async(_) | syn::Expr::TryBlock(_)
            )
        {
            self.marks.insert(span_of(cl));
        }
        // `c()` on a let-bound sync-executable closure executes its
        // body at call time; a future-builder closure called bare gets
        // no mark here — only its `.await` marks it. The same
        // strictly-after-binding positional guard as above applies.
        if let syn::Expr::Path(pe) = strip_parens(&call.func)
            && pe.path.segments.len() == 1
            && let Some((sp, true, bind_line)) = self
                .bound_closures
                .get(&pe.path.segments[0].ident.to_string())
            && span_of(call).0.line > *bind_line
        {
            self.marks.insert(*sp);
        }
        visit::visit_expr_call(self, call);
    }
}

/// Collect deadline regions: the future (2nd) argument subtree of every
/// `tokio::time::timeout` / `timeout_at` call.
struct TimeoutCollector<'a> {
    chain: &'a [Imports],
    body_top: &'a Imports,
    body_nested: &'a [(Imports, usize)],
    non_terminal_locals: &'a HashSet<String>,
    future_regions: &'a mut Vec<Span>,
}

impl ResolvesPaths for TimeoutCollector<'_> {
    fn chain(&self) -> &[Imports] {
        self.chain
    }
    fn body_top(&self) -> &Imports {
        self.body_top
    }
    fn body_nested(&self) -> &[(Imports, usize)] {
        self.body_nested
    }
    fn non_terminal_locals(&self) -> &HashSet<String> {
        self.non_terminal_locals
    }
}

impl Visit<'_> for TimeoutCollector<'_> {
    fn visit_expr_call(&mut self, call: &syn::ExprCall) {
        if let syn::Expr::Path(pe) = call.func.as_ref()
            && self.is_bounding_path(&pe.path)
            && let Some(future_arg) = call.args.iter().nth(1)
        {
            self.future_regions.push(span_of(future_arg));
        }
        visit::visit_expr_call(self, call);
    }
}

/// Base expression classification of an await site inside a loop body,
/// used for per-site loop boundedness.
enum SiteBase {
    /// The awaited expression is itself a bounding timeout call
    /// (`tokio::time::timeout(..).await` — per-iteration deadline).
    TimeoutCall,
    /// The awaited expression is a bare local (`f.await`).
    Ident(String),
    /// Any other base expression shape.
    Other,
}

/// Classification of an awaited directly-invoked closure by what the
/// await drives.
enum IifeTail {
    /// The closure body is an async block or try block without a
    /// wait-class tail: the call only builds a future; inner awaits
    /// report via the unroll rule.
    AsyncBody,
    /// The closure's tail expression is a wait-class call: the outer
    /// await drives that future inline while the body contains no
    /// inner await to unroll.
    WaitTail,
    /// Any other shape.
    Other,
}

/// Wait-class tail check of an async block: the block's tail
/// expression — the expression of its final statement when that
/// statement is an expression statement — strips to a wait-class call
/// (a method in `WAIT_METHODS` or named `spawn`, or a call whose path
/// resolves to a wait-call target). Shared by the awaited-IIFE
/// classification and the bare async-block await base rule (bd
/// rc-w4p8l).
fn async_block_tail_is_wait<R: ResolvesPaths>(r: &R, block: &syn::ExprAsync) -> bool {
    match block.block.stmts.last() {
        Some(syn::Stmt::Expr(last, _)) => match strip_parens(last) {
            syn::Expr::MethodCall(mc) => is_wait_method(mc),
            syn::Expr::Call(c) => matches!(
                c.func.as_ref(),
                syn::Expr::Path(pe) if r.is_wait_path(&pe.path)
            ),
            _ => false,
        },
        _ => false,
    }
}

/// Classify an awaited directly-invoked closure call ([`IifeTail`]): a
/// closure body stripping to a try block, or to an async block without
/// a wait-class tail, is [`IifeTail::AsyncBody`]; an async block whose
/// tail expression is a wait-class call is [`IifeTail::WaitTail`] (bd
/// rc-w4p8l — the outer await polls that bare tail inline, and inner
/// awaits, when present alongside it, still report via the unroll
/// rule); otherwise the tail expression — the stripped body itself, or,
/// for a block body, the expression of its final statement when that
/// statement is an expression statement — is [`IifeTail::WaitTail`]
/// when it strips to a wait-class call (a method in `WAIT_METHODS` or
/// named `spawn`, or a call whose path resolves to a wait-call target),
/// and [`IifeTail::Other`] in every other shape.
fn classify_iife_tail<R: ResolvesPaths>(r: &R, call: &syn::ExprCall) -> IifeTail {
    let syn::Expr::Closure(cl) = strip_parens(&call.func) else {
        return IifeTail::Other;
    };
    let body = strip_parens(&cl.body);
    match body {
        // Try-block bodies stay conservatively excluded (nightly-only
        // shape). An async block with a wait-class tail is driven
        // inline by the outer await, so it classifies as WaitTail.
        syn::Expr::TryBlock(_) => return IifeTail::AsyncBody,
        syn::Expr::Async(block) => {
            return if async_block_tail_is_wait(r, block) {
                IifeTail::WaitTail
            } else {
                IifeTail::AsyncBody
            };
        }
        _ => {}
    }
    let tail = if let syn::Expr::Block(b) = body {
        match b.block.stmts.last() {
            Some(syn::Stmt::Expr(last, _)) => strip_parens(last),
            _ => return IifeTail::Other,
        }
    } else {
        body
    };
    match strip_parens(tail) {
        syn::Expr::MethodCall(mc) => {
            if is_wait_method(mc) {
                IifeTail::WaitTail
            } else {
                IifeTail::Other
            }
        }
        syn::Expr::Call(c) => match c.func.as_ref() {
            syn::Expr::Path(pe) if r.is_wait_path(&pe.path) => IifeTail::WaitTail,
            _ => IifeTail::Other,
        },
        _ => IifeTail::Other,
    }
}

/// Collect the await sites of a loop body with their base classification,
/// plus the local bindings needed for sole-binding provenance: a
/// `let x = <bounding call>` local whose pattern is a single ident marks
/// that ident bounded; any other binding of the same ident in the loop
/// subtree marks it shadowed, so a later `x.await` can no longer prove a
/// timeout base. Shadowing sources beyond `let` statements: for-loop
/// patterns (`for f in ys`), match-arm patterns (`Some(f) => ..`), and
/// let-conditions of `if`/`while` including every segment of a let-chain
/// (`if let Some(f) = n && go()`). Scope pruning as in the test-body
/// rule — closures that do not execute in the test body, nested fn
/// items, and associated fns are pruned (their awaits run in another
/// scope); inline closures (directly invoked and awaited, or sync and
/// directly invoked) unroll, and async blocks and nested loops are
/// traversed (their sites belong to the loop subtree).
struct LoopAwaitCollector<'a> {
    chain: &'a [Imports],
    body_top: &'a Imports,
    body_nested: &'a [(Imports, usize)],
    non_terminal_locals: &'a HashSet<String>,
    inline: &'a HashSet<Span>,
    sites: Vec<(Span, SiteBase)>,
    bound_idents: HashSet<String>,
    shadowed_idents: HashSet<String>,
}

impl ResolvesPaths for LoopAwaitCollector<'_> {
    fn chain(&self) -> &[Imports] {
        self.chain
    }
    fn body_top(&self) -> &Imports {
        self.body_top
    }
    fn body_nested(&self) -> &[(Imports, usize)] {
        self.body_nested
    }
    fn non_terminal_locals(&self) -> &HashSet<String> {
        self.non_terminal_locals
    }
}

impl Visit<'_> for LoopAwaitCollector<'_> {
    fn visit_expr_closure(&mut self, c: &syn::ExprClosure) {
        // Closures that do not execute in the test body run elsewhere
        // (route builders, spawned work); inline closures (directly
        // invoked and awaited, or sync and directly invoked) unroll.
        if self.inline.contains(&span_of(c)) {
            visit::visit_expr_closure(self, c);
        }
    }
    fn visit_item_fn(&mut self, _f: &ItemFn) {}
    fn visit_impl_item_fn(&mut self, _f: &syn::ImplItemFn) {}
    fn visit_trait_item_fn(&mut self, _f: &syn::TraitItemFn) {}

    /// `for f in ys`: the loop pattern rebinds `f` without any bounding
    /// call, so its idents shadow any outer `let f = <bounding call>`.
    fn visit_expr_for_loop(&mut self, f: &syn::ExprForLoop) {
        let mut names = HashSet::new();
        PatIdents { names: &mut names }.visit_pat(&f.pat);
        self.shadowed_idents.extend(names);
        visit::visit_expr_for_loop(self, f);
    }

    /// `match n { Some(f) => .. }`: arm patterns rebind without any
    /// bounding call.
    fn visit_arm(&mut self, arm: &syn::Arm) {
        let mut names = HashSet::new();
        PatIdents { names: &mut names }.visit_pat(&arm.pat);
        self.shadowed_idents.extend(names);
        visit::visit_arm(self, arm);
    }

    /// `if let Some(f) = n` / `while let Some(f) = it.next()` / let-chain
    /// segments: the condition pattern rebinds without any bounding call.
    /// syn 2 represents each segment of a let-chain as its own `ExprLet`
    /// node nested inside the chain's binary structure, so the default
    /// traversal reaches every segment.
    fn visit_expr_let(&mut self, e: &syn::ExprLet) {
        let mut names = HashSet::new();
        PatIdents { names: &mut names }.visit_pat(&e.pat);
        self.shadowed_idents.extend(names);
        visit::visit_expr_let(self, e);
    }

    fn visit_expr_await(&mut self, e: &syn::ExprAwait) {
        // Method-call bases are class-checked: `send`/`notified`-style
        // awaits are outside the wait class (same class the standalone
        // rule reports) and never make a site. Call bases are bounding
        // (timeout), finite by contract (`tokio::time::sleep`,
        // `yield_now`), or opaque — a free fn can await arbitrarily
        // inside, so it stays a candidate site. Single-ident bases are
        // opaque (spawned handle, bound future, oneshot receiver —
        // unknowable) and always stay candidates.
        let base = match strip_parens(&e.base) {
            syn::Expr::MethodCall(mc) => {
                if is_wait_method(mc) {
                    Some(SiteBase::Other)
                } else {
                    None
                }
            }
            syn::Expr::Call(c) => match c.func.as_ref() {
                syn::Expr::Path(pe) if self.is_bounding_path(&pe.path) => {
                    Some(SiteBase::TimeoutCall)
                }
                // `tokio::time::sleep(..)` / `yield_now()` are finite by
                // contract — awaiting them never blocks indefinitely.
                syn::Expr::Path(pe) if self.is_finite_call_path(&pe.path) => None,
                // Awaited directly-invoked closure: a wait-class tail
                // makes the await a candidate site; async-block bodies
                // and non-wait tails are not sites. The IIFE
                // classification mirrors WaitFinder.
                _ if matches!(strip_parens(&c.func), syn::Expr::Closure(_)) => {
                    match classify_iife_tail(self, c) {
                        IifeTail::WaitTail => Some(SiteBase::Other),
                        IifeTail::AsyncBody | IifeTail::Other => None,
                    }
                }
                _ => Some(SiteBase::Other),
            },
            syn::Expr::Path(pe) if pe.path.segments.len() == 1 => {
                Some(SiteBase::Ident(pe.path.segments[0].ident.to_string()))
            }
            _ => Some(SiteBase::Other),
        };
        if let Some(base) = base {
            self.sites.push((span_of(e), base));
        }
        visit::visit_expr_await(self, e);
    }

    fn visit_local(&mut self, local: &syn::Local) {
        let mut names = HashSet::new();
        PatIdents { names: &mut names }.visit_pat(&local.pat);
        let bounding_init =
            local
                .init
                .as_ref()
                .is_some_and(|init| match strip_parens(&init.expr) {
                    syn::Expr::Call(c) => match c.func.as_ref() {
                        syn::Expr::Path(pe) => self.is_bounding_path(&pe.path),
                        _ => false,
                    },
                    _ => false,
                });
        // Spec rule (c) requires a single-ident local `let x = <bounding
        // call>`; destructuring patterns (`let S { x } = ..`,
        // `let Ok(x) = ..`) bind but do not bound — their idents are
        // shadowed like any non-bounding binding. `@`-subpats
        // (`let x @ Some(y) = ..`) bind more than one ident and are
        // likewise excluded: only a plain single-ident pattern bounds.
        if matches!(local.pat, syn::Pat::Ident(_)) && names.len() == 1 && bounding_init {
            self.bound_idents.extend(names);
        } else {
            self.shadowed_idents.extend(names);
        }
        visit::visit_local(self, local);
    }
}

/// True when `outer` encloses `inner` with margin on both ends —
/// equal spans (two bindings in the same block) are not nested.
fn strictly_contains(outer: Span, inner: Span) -> bool {
    outer.0 < inner.0 && outer.1 > inner.1
}

/// Nesting depth of a scope: the number of distinct ledger scopes that
/// strictly contain it. Derived by containment among the collected
/// records, so no separate block tree needs to be maintained; two
/// bindings in the same block share the same depth and fall through to
/// the source-order tie-break.
fn scope_depth(ledger: &[BindingRecord], scope: Span) -> usize {
    let mut levels: Vec<Span> = Vec::new();
    for rec in ledger {
        if strictly_contains(rec.scope, scope) && !levels.contains(&rec.scope) {
            levels.push(rec.scope);
        }
    }
    levels.len()
}

/// Innermost-wins comparison: deeper scope beats shallower; equal
/// depth (same block) is tie-broken by the latest intro position — a
/// re-binding of the name shadows an earlier binding of the same scope
/// from its intro onward.
fn innermost_of(ledger: &[BindingRecord], a: &BindingRecord, b: &BindingRecord) -> bool {
    let (da, db) = (scope_depth(ledger, a.scope), scope_depth(ledger, b.scope));
    da > db || (da == db && a.intro.0 > b.intro.0)
}

/// Spawn-ledger resolution at a single-ident await site (bd rc-twowa).
/// Candidates are the ledger entries of `name` whose scope contains
/// `site` and whose intro position is at or before the site start —
/// span ordering, not line numbers, so a one-liner
/// `for h in hs { h.await; }` binds before the await on the same line.
/// The innermost candidate (max [`scope_depth`], then latest intro) is
/// the binding the await targets, mirroring a lexical scope resolver.
///
/// Reporting keeps the conservatism direction of the rejected
/// sole-binding gate (mission 285):
///
/// - innermost spawn binding → report;
/// - innermost non-spawn binding with a spawn binding of the name
///   lexically enclosing the site → suppress (the re-bind FP class
///   this resolver kills);
/// - innermost non-spawn *pattern* re-binding (for/match/if-let/
///   while-let) with no enclosing spawn binding but a spawn binding
///   introduced at or before the site → report (the collect-and-await
///   drain idiom: handles spawned in one block, drained through a
///   pattern binding in another);
/// - every other shape (plain non-spawn `let` or parameter innermost,
///   or no spawn binding of the name at all) → no report.
fn spawned_await_reports(ledger: &[BindingRecord], name: &str, site: Span) -> bool {
    let mut chosen: Option<&BindingRecord> = None;
    for rec in ledger {
        if rec.name != name || !span_contains(rec.scope, site) || !(rec.intro.0 <= site.0) {
            continue;
        }
        chosen = Some(match chosen {
            None => rec,
            Some(cur) if innermost_of(ledger, rec, cur) => rec,
            Some(cur) => cur,
        });
    }
    let spawn_encloses = ledger
        .iter()
        .any(|b| b.is_spawn && b.name == name && span_contains(b.scope, site));
    let spawn_precedes = ledger
        .iter()
        .any(|b| b.is_spawn && b.name == name && b.intro.0 <= site.0);
    match chosen {
        Some(c) if c.is_spawn => true,
        Some(_) if spawn_encloses => false,
        Some(c) => matches!(c.kind, BindingKind::Pattern) && spawn_precedes,
        None => spawn_precedes,
    }
}

struct WaitFinder<'a> {
    chain: &'a [Imports],
    body_top: &'a Imports,
    body_nested: &'a [(Imports, usize)],
    non_terminal_locals: &'a HashSet<String>,
    /// Binding ledger for spawned-handle provenance (bd rc-twowa):
    /// every pattern-bound ident of the signature and body with its
    /// visibility scope and spawn provenance. An await on a
    /// single-ident base resolves to the innermost visible binding of
    /// the name ([`spawned_await_reports`]) — a non-spawn re-binding
    /// (plain `let`, parameter, for/match/if-let pattern) suppresses
    /// exactly the awaits it lexically dominates, while the
    /// collect-and-await idiom (spawn in one block, drain loop with a
    /// pattern re-bind elsewhere) keeps reporting. No sole-binding
    /// gate, unlike `iife_futures` — conservatism points the reporting
    /// way on purpose.
    spawned: &'a [BindingRecord],
    future_regions: &'a [Span],
    /// Spans of already-reported unbounded loops, for subsumption of the
    /// wait findings they contain.
    loop_spans: Vec<Span>,
    lines: &'a [&'a str],
    findings: Vec<Finding>,
    /// Spans of closures that execute in the test body (directly
    /// invoked and awaited, or sync and directly invoked), collected by
    /// the pass-0 mark collector; marked closures unroll instead of
    /// pruning.
    inline: &'a HashSet<Span>,
    /// Let-bound IIFE futures by binding name, with the closure span,
    /// stored tail class, and binding line (bd rc-eow0s). A WaitTail
    /// class makes the binding await itself a report site, but only
    /// strictly after the binding line — earlier same-name awaits
    /// target an outer binding; AsyncBody/Other report nothing there —
    /// the inline mark unrolls inner sites at their own lines instead.
    iife_futures: &'a HashMap<String, (Span, IifeTail, usize)>,
}

impl ResolvesPaths for WaitFinder<'_> {
    fn chain(&self) -> &[Imports] {
        self.chain
    }
    fn body_top(&self) -> &Imports {
        self.body_top
    }
    fn body_nested(&self) -> &[(Imports, usize)] {
        self.body_nested
    }
    fn non_terminal_locals(&self) -> &HashSet<String> {
        self.non_terminal_locals
    }
}

impl WaitFinder<'_> {
    /// Bounded: the span lies inside some timeout future region.
    fn bounded(&self, sp: Span) -> bool {
        self.future_regions.iter().any(|r| span_contains(*r, sp))
    }

    /// Already covered by a reported unbounded loop.
    fn subsumed(&self, sp: Span) -> bool {
        self.loop_spans.iter().any(|l| span_contains(*l, sp))
    }

    /// Suppress when any source line spanned by the finding carries
    /// `// allow-test-wait:` with non-whitespace reason text (ADR-0069
    /// R1 normative escape hatch).
    fn suppressed(&self, start: usize, end: usize) -> bool {
        const MARKER: &str = "// allow-test-wait:";
        (start..=end).any(|line| {
            self.lines.get(line.saturating_sub(1)).is_some_and(|text| {
                text.find(MARKER)
                    .is_some_and(|idx| !text[idx + MARKER.len()..].trim().is_empty())
            })
        })
    }

    fn maybe_report(&mut self, sp: Span) {
        if self.bounded(sp) || self.subsumed(sp) {
            return;
        }
        if self.suppressed(sp.0.line, sp.1.line) {
            return;
        }
        self.findings.push(Finding { line: sp.0.line });
    }
}

impl Visit<'_> for WaitFinder<'_> {
    fn visit_expr_closure(&mut self, c: &syn::ExprClosure) {
        // Closures that do not execute in the test body run elsewhere
        // (route builders, spawned work); inline closures (directly
        // invoked and awaited, or sync and directly invoked) unroll.
        if self.inline.contains(&span_of(c)) {
            visit::visit_expr_closure(self, c);
        }
    }

    fn visit_item_fn(&mut self, _f: &ItemFn) {
        // Nested fn items are separate functions, out of scope.
    }

    fn visit_impl_item_fn(&mut self, _f: &syn::ImplItemFn) {
        // Associated fns in impl blocks are separate functions, out of scope.
    }

    fn visit_trait_item_fn(&mut self, _f: &syn::TraitItemFn) {
        // Associated fns in trait definitions are out of scope.
    }

    fn visit_expr_loop(&mut self, e: &syn::ExprLoop) {
        let sp = span_of(e);
        if !self.bounded(sp) && !self.subsumed(sp) {
            let mut collector = LoopAwaitCollector {
                chain: self.chain,
                body_top: self.body_top,
                body_nested: self.body_nested,
                non_terminal_locals: self.non_terminal_locals,
                inline: self.inline,
                sites: Vec::new(),
                bound_idents: HashSet::new(),
                shadowed_idents: HashSet::new(),
            };
            collector.visit_block(&e.body);
            // Per-site boundedness: every wait-class await site in the
            // loop body must be individually bounded — region enclosure
            // (a), an await-on-timeout base (b), or sole-binding
            // provenance (c). A timeout call that wraps none of the
            // sites — sibling statement, disjoint branch, spawned
            // closure — bounds nothing. Awaits on wait-class methods
            // only: `sleep`/`send`-style method calls are finite by
            // contract and never unbound a loop; opaque call and ident
            // bases stay candidate sites.
            let all_bounded = collector.sites.iter().all(|(site_sp, base)| {
                self.bounded(*site_sp)
                    || match base {
                        SiteBase::TimeoutCall => true,
                        SiteBase::Ident(n) => {
                            collector.bound_idents.contains(n)
                                && !collector.shadowed_idents.contains(n)
                        }
                        SiteBase::Other => false,
                    }
            });
            if !all_bounded {
                // The loop is one unbounded-wait defect whether or not
                // a marker suppresses its own finding: contained waits
                // are subsumed either way.
                self.loop_spans.push(sp);
                if !self.suppressed(sp.0.line, sp.1.line) {
                    self.findings.push(Finding { line: sp.0.line });
                }
            }
        }
        visit::visit_expr_loop(self, e);
    }

    fn visit_expr_await(&mut self, e: &syn::ExprAwait) {
        let sp = span_of(e);
        match strip_parens(&e.base) {
            syn::Expr::MethodCall(mc) => {
                if is_wait_method(mc) {
                    self.maybe_report(sp);
                }
            }
            syn::Expr::Call(c) => {
                // Path funcs resolve against the wait-call targets; a
                // directly-invoked closure callee reports at this await
                // when its tail is a wait-class call (AsyncBody and
                // Other report nothing here — inner sites report via
                // the unroll rule).
                let wait = match c.func.as_ref() {
                    syn::Expr::Path(pe) => self.is_wait_path(&pe.path),
                    _ => matches!(classify_iife_tail(self, c), IifeTail::WaitTail),
                };
                if wait {
                    self.maybe_report(sp);
                }
            }
            syn::Expr::Path(pe) if pe.path.segments.len() == 1 => {
                // A spawned-handle binding (innermost-visible, per the
                // ledger resolution), or a let-bound IIFE future whose
                // stored class is WaitTail: the binding await is
                // itself the blocking site (bd rc-eow0s, rc-twowa).
                // The IIFE map keeps its strictly-after-binding-line
                // guard — earlier same-name awaits target an outer
                // binding (parameter, import, static).
                let name = pe.path.segments[0].ident.to_string();
                let spawned_hit = spawned_await_reports(self.spawned, &name, sp);
                if spawned_hit
                    || matches!(
                        self.iife_futures.get(&name),
                        Some((_, IifeTail::WaitTail, bind_line)) if sp.0.line > *bind_line
                    )
                {
                    self.maybe_report(sp);
                }
            }
            // Bare async-block await base: a wait-class tail is polled
            // inline by this await, so it is a site (bd rc-w4p8l);
            // tails whose expression is an inner await report via the
            // unroll rule instead.
            syn::Expr::Async(block) if async_block_tail_is_wait(self, block) => {
                self.maybe_report(sp);
            }
            _ => {}
        }
        visit::visit_expr_await(self, e);
    }

    fn visit_expr_method_call(&mut self, mc: &syn::ExprMethodCall) {
        if BLOCKING_METHODS.contains(&mc.method.to_string().as_str()) {
            self.maybe_report(span_of(mc));
        }
        visit::visit_expr_method_call(self, mc);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Candidate, EXPAND_CALLS, Imports, Provenance, RATCHET_FILE, Report, ScanError,
        dedup_candidates, expand_readings, run, scan_source,
    };
    use std::cell::Cell;
    use std::path::Path;

    fn findings(src: &str) -> Vec<usize> {
        scan_source(src, Path::new("fixture.rs"))
            .expect("parse ok")
            .into_iter()
            .map(|f| f.line)
            .collect()
    }

    // ---- detector classes --------------------------------------------

    #[test]
    fn recv_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let v = rx.recv().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn lock_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let g = m.lock().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn acquire_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let p = sem.acquire().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn child_wait_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let s = child.wait().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn join_next_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    while let Some(j) = set.join_next().await {\n        drop(j);\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn connect_method_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let s = peer.connect().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn tcp_stream_connect_free_fn_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let s = tokio::net::TcpStream::connect(a).await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn blocking_recv_reported_in_sync_test() {
        let src = "#[test]\nfn t() {\n    let v = rx.blocking_recv();\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn spawn_call_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let r = tokio::spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn spawn_blocking_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let r = tokio::task::spawn_blocking(f).await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn joinset_spawn_method_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let h = set.spawn(task).await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn spawned_handle_binding_await_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(work());\n    let r = h.await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn spawned_handle_from_method_spawn_await_reported() {
        let src =
            "#[tokio::test]\nasync fn t() {\n    let h = set.spawn(t1);\n    let r = h.await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn spawned_handle_pre_binding_await_not_reported() {
        // bd rc-hivh9: the param await precedes the spawn binding, so
        // it targets the outer parameter — without binding-line
        // provenance it false-positives.
        let src = "#[tokio::test]\nasync fn t(s: tokio::task::JoinHandle<()>) {\n    let _ = s.await;\n    let s = tokio::spawn(work());\n    s.await;\n}\n";
        let f = findings(src);
        assert!(!f.contains(&3), "pre-binding param await reported: {f:?}");
    }

    #[test]
    fn spawned_handle_await_reports_after_binding() {
        // Control for the provenance guards: a sole spawn binding
        // awaited strictly after its binding line still reports.
        let src =
            "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(work());\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn spawned_await_before_binding_not_reported() {
        // A same-named outer `let` shadowed by a later spawn binding:
        // the await strictly precedes the earliest spawn binding line,
        // so it targets the outer handle and must not report
        // (strictly-after guard, bd rc-hivh9 FP class). Only the
        // before-shape is pinned here — a same-line await cannot coexist
        // with its binding under rustfmt.
        let src = "#[tokio::test]\nasync fn t() {\n    let s = handle;\n    s.await;\n    let s = tokio::spawn(work());\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn spawned_post_binding_await_reports_despite_param_shadow() {
        // bd rc-hivh9 fix round: the trailing `s.await` targets the
        // spawn binding (post-binding, earliest line 4), so it reports
        // even though the parameter shadows the name earlier — unlike
        // the iife/bound-closure maps there is no sole-binding gate;
        // conservatism points the reporting way on purpose.
        let src = "#[tokio::test]\nasync fn t(s: tokio::task::JoinHandle<()>) {\n    let _ = s.await;\n    let s = tokio::spawn(work());\n    s.await;\n}\n";
        let f = findings(src);
        assert!(
            f.contains(&5),
            "post-binding spawn await not reported: {f:?}"
        );
    }

    #[test]
    fn loop_collect_await_still_reported() {
        // The corpus-dominant idiom: spawn in a loop, collect handles,
        // await in a second loop whose for pattern re-binds the name.
        // The re-binding must not silence the post-binding await.
        let src = "#[tokio::test]\nasync fn t() {\n    let mut handles = Vec::new();\n    for _ in 0..3 {\n        let handle = tokio::spawn(async { work().await; });\n        handles.push(handle);\n    }\n    for handle in handles {\n        handle.await;\n    }\n}\n";
        assert_eq!(findings(src), vec![9]);
    }

    #[test]
    fn nested_fn_spawn_binding_not_in_ledger() {
        // bd rc-twowa (r_glm review): a nested fn's `let h =
        // tokio::spawn(..)` must not enter the ledger — the
        // Pattern-fallback rule matches on name and binding line only,
        // so the record would otherwise feed a rule-3 report at the
        // outer drain loop.
        let src = "#[tokio::test]\nasync fn t() {\n    fn inner() {\n        let h = tokio::spawn(a());\n    }\n    for h in non_handles {\n        h.await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn spawned_two_sequential_same_name_awaits_both_reported() {
        // A second spawn binding of the same name must not push the
        // earliest binding line later: both post-binding awaits report.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    h.await;\n    let h = tokio::spawn(b());\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![4, 6]);
    }

    #[test]
    fn spawned_non_spawn_rebind_await_not_reported() {
        // bd rc-twowa: a NON-spawn re-binding of the name after the
        // spawn line is the innermost binding at the await — the await
        // targets `other`, not the spawned handle, so it must not
        // report (the residual FP the earliest-line map produced).
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    let h = other;\n    h.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn spawned_rebind_in_nested_block_outer_await_still_reported() {
        // Block-aware resolution: the re-bind inside the nested block
        // suppresses only the await inside that block; the outer await
        // still resolves to the spawn binding and reports. Line-order
        // resolution would suppress both.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    {\n        let h = other;\n        h.await;\n    }\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![8]);
    }

    #[test]
    fn spawned_match_arm_rebind_not_reported_outer_reported() {
        // A match-arm pattern re-binds the name for the arm body only:
        // the arm await resolves to the (non-spawn) arm binding and is
        // suppressed; the trailing await resolves to the spawn let.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    match x {\n        Some(h) => { h.await; }\n        None => {}\n    }\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![8]);
    }

    #[test]
    fn spawned_if_let_rebind_not_reported() {
        // An `if let` pattern binds for the then-block only: the body
        // await is suppressed, the trailing await reports.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    if let Some(h) = opt {\n        h.await;\n    }\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn spawned_for_pattern_rebind_not_reported_outer_reported() {
        // A for-loop pattern binds for the loop body only: the body
        // await resolves to the (non-spawn) pattern binding and is
        // suppressed; the trailing await resolves to the spawn let and
        // reports. The for-loop line is cleanly pinnable: for-loops are
        // not loop-report sites (only `loop {}` is), so the body line's
        // absence comes solely from the ledger resolution.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    for h in items {\n        h.await;\n    }\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn spawned_rebind_then_second_spawn_await_reported() {
        // Multi-rebind chain: the first await resolves to the non-spawn
        // re-bind (suppressed); the second re-spawn becomes the latest
        // same-scope binding, so the trailing await reports.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(a());\n    let h = other;\n    h.await;\n    let h = tokio::spawn(b());\n    h.await;\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn loop_with_await_reported_and_subsumes_waits() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let v = rx.recv().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn nested_loop_subsumed_by_outer_loop_finding() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        loop {\n            rx.recv().await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    // ---- boundedness --------------------------------------------------

    #[test]
    fn recv_inside_timeout_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let r = tokio::time::timeout(d, rx.recv()).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn recv_inside_aliased_timeout_not_reported() {
        let src = "use tokio::time::timeout as with_deadline;\n\n#[tokio::test]\nasync fn t() {\n    let r = with_deadline(d, rx.recv()).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn timeout_region_does_not_leak_to_later_waits() {
        let src = "#[tokio::test]\nasync fn t() {\n    let a = tokio::time::timeout(d, first.recv()).await;\n    let v = rx.recv().await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn glob_imported_timeout_bounds_no_inner_awaits() {
        // A resolved glob import now bounds the inner await (flip is
        // deliberate per the blessed spec).
        let src = "use tokio::time::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn spawned_handle_inside_timeout_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(work());\n    let r = tokio::time::timeout(d, h).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_inside_timeout_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let r = tokio::time::timeout(d, async {\n        loop {\n            rx.recv().await;\n        }\n    }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_with_per_iteration_timeout_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        match tokio::time::timeout(d, rx.recv()).await {\n            Ok(v) => { drop(v); }\n            Err(_) => break,\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn dropped_sibling_timeout_does_not_bound_loop_waits() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let _ = tokio::time::timeout(d, async { tick(); });\n        rx.recv().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn timeout_in_disjoint_branch_does_not_bound_loop_waits() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        if go() {\n            tokio::time::timeout(d, a()).await;\n        } else {\n            rx.recv().await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn inner_timeout_not_enclosing_loop_waits_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let _ = tokio::time::timeout(d, other()).await;\n        rx.recv().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn rebound_local_timeout_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let f = tokio::time::timeout(d, rx.recv());\n        let f = other();\n        f.await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn loop_awaits_timeout_local_binding_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let f = tokio::time::timeout(d, rx.recv());\n        match f.await {\n            Ok(v) => { drop(v); }\n            Err(_) => break,\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn for_loop_rebinding_of_timeout_local_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let f = tokio::time::timeout(d, x());\n        for f in ys {\n            f.await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn match_arm_rebinding_of_timeout_local_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let f = tokio::time::timeout(d, x());\n        match n {\n            Some(f) => {\n                f.await;\n            }\n            None => {}\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn destructured_timeout_binding_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let S { f } = tokio::time::timeout(d, x());\n        f.await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn at_subpat_timeout_binding_reported() {
        // `let x @ Some(f) = <bounding call>` is a `Pat::Ident` with a
        // subpat: it binds two idents, so neither is a plain
        // single-ident bound and `f.await` stays reported.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let x @ Some(f) = tokio::time::timeout(d, x());\n        f.await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn loop_sleep_beside_timeout_recv_not_reported() {
        // `sleep` is outside the wait class: the per-iteration check
        // evaluates only wait-class method bases, and the recv is
        // timeout-bound.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        match tokio::time::timeout(d, rx.recv()).await {\n            Ok(Some(v)) => { tokio::time::sleep(d).await; }\n            _ => break,\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_yield_now_beside_timeout_recv_not_reported() {
        // `yield_now` is outside the wait class: the per-iteration check
        // evaluates only wait-class awaits, and the recv is timeout-bound.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        match tokio::time::timeout(d, rx.recv()).await {\n            Ok(Some(v)) => { tokio::task::yield_now().await; }\n            _ => break,\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_send_beside_timeout_recv_not_reported() {
        // `send` on a bounded channel is outside the wait class (same as
        // the standalone rule).
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        match tokio::time::timeout(d, rx.recv()).await {\n            Ok(Some(v)) => { tx.send(v).await; }\n            _ => break,\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_opaque_ident_await_still_reported() {
        // An ident-base await is opaque (oneshot receiver, bound future,
        // spawned handle — unknowable), so it stays a candidate site.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        match tokio::time::timeout(d, rx.recv()).await {\n            Ok(Some(v)) => { let _ = gate.await; }\n            _ => break,\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn loop_spawned_handle_ident_still_reported() {
        // An awaited spawned-handle binding by ident IS wait-class: with
        // no timeout wrapping it, the loop stays a finding.
        let src = "#[tokio::test]\nasync fn t() {\n    let h = tokio::spawn(async { x().await });\n    loop {\n        h.await;\n    }\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn loop_only_out_of_class_awaits_not_reported() {
        // A loop whose every await is outside the wait class (`accept`,
        // stream `read`/`write`) has no site at all: the per-site rule
        // is vacuously satisfied. Stream I/O stays a documented blind
        // spot (module doc), not a loop-level defect.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        if let Ok((mut s, _)) = l.accept().await {\n            let _ = s.read(&mut b).await;\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn if_let_chain_rebinding_of_timeout_local_reported() {
        // syn 2 represents each segment of a let-chain as its own
        // `ExprLet` node (`Binary { left: Let(P1, a), op: &&, right: ... }`),
        // so the `visit_expr_let` collector reaches every chain segment.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let f = tokio::time::timeout(d, x());\n        if let Some(f) = n && go() {\n            f.await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn timeout_inside_spawned_closure_does_not_bound_loop() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        tokio::spawn(async {\n            let _ = tokio::time::timeout(d, tick()).await;\n        });\n        rx.recv().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn await_in_unenclosed_async_block_in_loop_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        let b = async {\n            rx.recv().await;\n        };\n        b;\n        tokio::time::timeout(d, other()).await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn loop_without_await_not_reported() {
        let src =
            "#[tokio::test]\nasync fn t() {\n    loop {\n        if done() { break; }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn recv_timeout_and_try_recv_not_reported() {
        let bounded = "#[tokio::test]\nasync fn t() {\n    let v = rx.recv_timeout(d).await;\n}\n";
        assert!(findings(bounded).is_empty());
        let nonblocking = "#[tokio::test]\nasync fn t() {\n    let v = rx.try_recv().await;\n}\n";
        assert!(findings(nonblocking).is_empty());
    }

    // ---- V1 boundary: stream I/O deferred ------------------------------

    #[test]
    fn stream_io_reads_writes_not_reported_in_v1() {
        let src = "#[tokio::test]\nasync fn t() {\n    let n = s.read(&mut b).await;\n    let w = s.write(b).await;\n    s.flush().await;\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- scope rules ---------------------------------------------------

    #[test]
    fn waits_in_closure_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = |r: Rx| async move { r.recv().await };\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn waits_in_nested_fn_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    async fn helper(rx: Rx) {\n        rx.recv().await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn non_test_fn_ignored() {
        let src = "fn not_a_test() {\n    let v = rx.recv().await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn cfg_test_mod_depth_reported() {
        let src = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t() {\n        rx.recv().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn shadowed_spawn_fn_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    fn spawn<T>(f: T) -> Result<T, ()> { Ok(f) }\n    let r = spawn(work()).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- inline closures (unrolled scope) -------------------------------

    #[test]
    fn awaited_iife_closure_body_reported() {
        // bd rc-q2l8u repro: the await drives the closure body inline,
        // so the inner receive await reports once unrolled.
        let src = "#[tokio::test]\nasync fn t() {\n    let v = (|| async { rx.recv().await })().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn iife_call_not_awaited_not_reported() {
        // The future is never polled; let-bound future boundaries are
        // out of scope this change.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv().await })();\n    drop(f);\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn closure_passed_as_argument_stays_pruned() {
        let src = "#[tokio::test]\nasync fn t() {\n    helper(|r: Rx| async move { r.recv().await });\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn nested_awaited_iife_reports_once() {
        // Both bodies unroll; wrapper awaits are not sites.
        let src = "#[tokio::test]\nasync fn t() {\n    (|| async { (|| async { rx.recv().await })().await })().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn sync_direct_call_blocking_reported() {
        // The sync body executes at call time, so the blocking receive
        // inside it is a finding in the test body.
        let src = "#[test]\nfn t() {\n    let v = (|| { rx.blocking_recv() })();\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn iife_in_timeout_future_argument_stays_pruned() {
        // The closure call is an argument, never directly awaited.
        let src = "#[tokio::test]\nasync fn t() {\n    let _ = tokio::time::timeout(d, (|| async { rx.recv().await })()).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn unrolled_iife_inside_timeout_region_bounded() {
        // The directly-awaited IIFE unrolls inside the timeout future
        // region; the inner site is region-bounded.
        let src = "#[tokio::test]\nasync fn t() {\n    let _ = tokio::time::timeout(d, async { (|| async { rx.recv().await })().await }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn timeout_inside_awaited_iife_bounds_body() {
        // The unrolled body's only await is on the bounding timeout call.
        let src = "#[tokio::test]\nasync fn t() {\n    (|| async { let _ = tokio::time::timeout(d, rx.recv()).await; })().await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_inside_spawned_closure_stays_pruned() {
        // The mark exists body-wide, but the spawn closure prunes
        // before the IIFE is reachable.
        let src = "#[tokio::test]\nasync fn t() {\n    tokio::spawn(|| { (|| async { rx.recv().await })().await; });\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- awaited-IIFE tail classification -------------------------------

    #[test]
    fn bare_future_tail_iife_awaited_reported() {
        // The closure body builds the receive future and the outer
        // await drives it inline; the body has no inner await to unroll.
        let src = "#[tokio::test]\nasync fn t() {\n    let v = (|| rx.recv())().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn async_closure_tail_reported() {
        // Async-closure syntax, bare tail, no inner await.
        let src = "#[tokio::test]\nasync fn t() {\n    let v = (async || rx.recv())().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn block_tail_final_expr_stmt_reported() {
        // The tail is read through the final expression statement.
        let src =
            "#[tokio::test]\nasync fn t() {\n    let v = (|| { prep(); rx.recv() })().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn finite_tail_iife_awaited_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    (|| tokio::time::sleep(d))().await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn awaited_iife_in_loop_reported_once() {
        // Loop line once; inner site subsumed.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        (|| async { rx.recv().await })().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn finite_tail_iife_in_loop_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        (|| tokio::time::sleep(d))().await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- async-block bare-wait tails (bd rc-w4p8l) ----------------------

    #[test]
    fn iife_async_block_bare_wait_tail_awaited_reported() {
        // The async block's bare wait tail is driven inline by the
        // outer await; no inner await exists to unroll.
        let src =
            "#[tokio::test]\nasync fn t() {\n    let v = (|| async { rx.recv() })().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn bare_async_block_bare_wait_tail_awaited_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    async { rx.recv() }.await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn parenthesized_async_block_bare_wait_tail_awaited_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    (async { rx.recv() }).await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn async_block_inner_awaits_report_at_inner_line_only() {
        // The outer await stays silent (its tail is an await, not a
        // wait-class call); the unrolled inner site reports once.
        let src = "#[tokio::test]\nasync fn t() {\n    async {\n        rx.recv().await;\n    }\n    .await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn async_block_bare_wait_tail_in_timeout_region_not_reported() {
        // The await on the async block lies inside the timeout future
        // region, so the site is bounded.
        let src = "#[tokio::test]\nasync fn t() {\n    let _ = tokio::time::timeout(d, async {\n        rx.recv()\n    }.await).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn marker_suppresses_async_block_bare_wait_tail() {
        let src = "#[tokio::test]\nasync fn t() {\n    async { rx.recv() }.await; // allow-test-wait: bounded by contract\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn try_block_bare_wait_tail_still_not_reported() {
        // Try-block bodies stay conservatively excluded (nightly-only
        // shape, same treatment as before rc-w4p8l).
        let src =
            "#[tokio::test]\nasync fn t() {\n    let v = (|| try { rx.recv() })().await;\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- binding-indirection closures (bd rc-eow0s) ---------------------

    #[test]
    fn iife_future_let_bound_inner_await_reported_at_inner_line() {
        // `f.await` drives the closure body inline (unroll); the
        // AsyncBody tail class reports nothing at the binding await.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv().await })();\n    f.await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn iife_future_let_bound_wait_tail_reported_at_binding_await() {
        // Wait-tail body: no inner await to unroll, so the binding
        // await itself is the finding.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    f.await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn iife_future_let_bound_never_awaited_not_reported() {
        // The future is never polled.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    drop(f);\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_let_bound_shadowed_not_reported() {
        // A second pattern binding of the same name drops it from the
        // binding-indirection map (sole-binding provenance).
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    let f = async { 1 };\n    f.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_let_bound_in_timeout_region_suppressed() {
        // The binding await happens inside the deadline region, so the
        // WaitTail site it creates is bounded.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    let _ = tokio::time::timeout(d, async { f.await });\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn marker_suppresses_iife_future_binding_await() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    f.await; // allow-test-wait: bounded by contract\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn bound_closure_sync_direct_call_reported() {
        // The let-bound sync closure executes at call time, so the
        // blocking receive inside it is a test-body finding.
        let src = "#[test]\nfn t() {\n    let c = || { rx.blocking_recv() };\n    c();\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn bound_closure_passed_as_argument_stays_pruned() {
        // Never directly invoked: no execution in the test body.
        let src = "#[test]\nfn t() {\n    let c = || { rx.blocking_recv() };\n    helper(c);\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn bound_future_builder_closure_called_bare_not_reported() {
        // Async-block body: `c()` only builds a future; without an
        // await the body never runs in the test scope.
        let src = "#[tokio::test]\nasync fn t() {\n    let c = || async { rx.recv().await };\n    c();\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn bound_future_builder_closure_call_awaited_reports_inner() {
        // `c().await` drives the built future inline; the inner site
        // reports at its own line, not at the call await.
        let src = "#[tokio::test]\nasync fn t() {\n    let c = || async { rx.recv().await };\n    c().await;\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn bound_closure_never_invoked_still_pruned() {
        let src = "#[test]\nfn t() {\n    let c = || { rx.blocking_recv() };\n    drop(c);\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn bound_closure_inside_spawned_closure_stays_pruned() {
        // The mark is body-wide, but the spawned closure prunes before
        // the binding's closure is reachable.
        let src = "#[tokio::test]\nasync fn t() {\n    tokio::spawn(|| {\n        let c = || { rx.blocking_recv() };\n        c();\n    });\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_awaiting_let_bound_iife_future_reported() {
        // `f.await` is a candidate site (opaque ident base); no
        // per-site boundedness applies, so the loop is the finding.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    loop {\n        f.await;\n    }\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn loop_timeout_wrapped_let_bound_iife_future_not_reported() {
        // Per-iteration deadline: the awaited call is the bounding
        // timeout itself.
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    loop {\n        let _ = tokio::time::timeout(d, f).await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn aliased_wait_tail_let_bound_iife_future_reported() {
        // Mission-267 alias resolution must reach the
        // binding-indirection classification: the wait tail resolves
        // through the module alias.
        let src = "use tokio::task as task;\n\n#[tokio::test]\nasync fn t() {\n    let f = (|| async { task::spawn_blocking(work()) })();\n    f.await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn glob_import_wait_tail_let_bound_iife_future_reported() {
        // Mission-267 glob resolution must also reach the
        // binding-indirection classification: `spawn` resolves through
        // the `tokio::task::*` glob to a wait-call target.
        let src = "use tokio::task::*;\n\n#[tokio::test]\nasync fn t() {\n    let f = (|| async { spawn(work()) })();\n    f.await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    // ---- binding provenance (r_glm fix round) ---------------------------

    #[test]
    fn iife_future_binding_shadowed_by_fn_param_not_reported() {
        // The fn parameter is a pattern occurrence of `f`, so the
        // sole-binding guard drops the binding entirely; neither the
        // pre-binding param await nor the post-binding await reports.
        let src = "#[cfg(test)]\nmod m {\n    async fn helper(f: F, rx: Rx) {\n        let _ = f.await;\n        let f = (|| async { rx.recv() })();\n        f.await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_binding_awaited_before_let_not_reported() {
        // `g` has exactly one pattern occurrence (the tracked let), so
        // the map tracks it — but the first await lies at/before the
        // binding line and targets an outer binding of the same name;
        // only the post-binding await reports.
        let src = "#[tokio::test]\nasync fn t() {\n    let _ = g.await;\n    let g = (|| async { rx.recv() })();\n    g.await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn iife_future_binding_shadowed_by_for_pattern_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    for f in 0..2 {\n        let _ = f;\n    }\n    f.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_binding_shadowed_by_match_arm_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    match n {\n        f => drop(f),\n    }\n    f.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_binding_shadowed_by_if_let_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    if let f = n {}\n    f.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_binding_shadowed_by_closure_param_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    let k = |f: i32| drop(f);\n    k(1);\n    f.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn iife_future_binding_shadowed_by_nested_fn_param_not_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    let f = (|| async { rx.recv() })();\n    fn inner(f: i32) {\n        drop(f);\n    }\n    inner(1);\n    f.await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn loop_bare_wait_tail_iife_reported_once() {
        // The WaitTail flip makes the bare-tail IIFE a loop site; the
        // loop reports once and the inner await is subsumed.
        let src = "#[tokio::test]\nasync fn t() {\n    loop {\n        (|| async { rx.recv() })().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    // ---- escape hatch ---------------------------------------------------

    #[test]
    fn allow_test_wait_marker_suppresses() {
        let src = "#[tokio::test]\nasync fn t() {\n    let v = rx.recv().await; // allow-test-wait: bounded by caller contract\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn empty_allow_marker_does_not_suppress() {
        let src =
            "#[tokio::test]\nasync fn t() {\n    let v = rx.recv().await; // allow-test-wait:\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn marker_on_loop_line_suppresses_loop() {
        let src = "#[tokio::test]\nasync fn t() {\n    loop { // allow-test-wait: service loop, teardown-bounded below\n        rx.recv().await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn multiline_wait_marker_on_last_line_suppresses() {
        let src = "#[tokio::test]\nasync fn t() {\n    let v = rx\n        .recv()\n        .await; // allow-test-wait: handshake completes or test hangs by design\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- scan scope widening ----------------------------------------------

    fn findings_under(src: &str, path: &Path) -> Vec<usize> {
        scan_source(src, path)
            .expect("parse ok")
            .into_iter()
            .map(|f| f.line)
            .collect()
    }

    #[test]
    fn helper_fn_under_tests_dir_reported() {
        let src = "async fn helper() {\n    let v = rx.recv().await;\n}\n";
        assert_eq!(findings_under(src, Path::new("tests/fixture.rs")), vec![2]);
    }

    #[test]
    fn helper_fn_in_src_not_reported() {
        let src = "async fn helper() {\n    let v = rx.recv().await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn helper_fn_in_cfg_test_module_reported() {
        let src = "#[cfg(test)] mod t {\n    async fn helper() {\n        let v = rx.recv().await;\n    }\n}\n";
        assert_eq!(findings(src), vec![3]);
    }

    #[test]
    fn cfg_test_submodule_helper_reported() {
        let src = "#[cfg(test)] mod outer {\n    mod inner {\n        async fn helper() {\n            let v = rx.recv().await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    #[test]
    fn helper_fn_in_plain_module_not_reported() {
        let src = "mod t {\n    async fn helper() {\n        let v = rx.recv().await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn test_fn_findings_identical_under_both_scopes() {
        let src = "#[tokio::test]\nasync fn t() {\n    let v = rx.recv().await;\n}\n";
        assert_eq!(findings_under(src, Path::new("fixture.rs")), vec![3]);
        assert_eq!(findings_under(src, Path::new("tests/fixture.rs")), vec![3]);
    }

    #[test]
    fn spawned_closure_in_helper_fn_not_reported() {
        // Closure-kind spawn (the shape D3 names): the wait runs in the
        // spawned task's scope and stays pruned inside the helper scan.
        // An `async move` block argument is NOT pruned — the existing
        // prune point is `visit_expr_closure`, and the same shape in a
        // `#[tokio::test]` body reports today.
        let src = "async fn helper() {\n    tokio::spawn(|| {\n        let v = rx.recv().await;\n    });\n}\n";
        assert!(findings_under(src, Path::new("tests/fixture.rs")).is_empty());
    }

    #[test]
    fn main_fn_under_tests_dir_reported() {
        let src = "async fn main() {\n    let v = rx.recv().await;\n}\n";
        assert_eq!(findings_under(src, Path::new("tests/fixture.rs")), vec![2]);
    }

    #[test]
    fn helper_fn_in_tests_rs_file_not_reported() {
        let src = "async fn helper() {\n    let v = rx.recv().await;\n}\n";
        assert!(findings_under(src, Path::new("src/tests.rs")).is_empty());
    }

    #[test]
    fn helper_fn_in_cfg_all_test_module_not_reported() {
        let src = "#[cfg(all(test, feature = \"x\"))] mod t {\n    async fn helper() {\n        let v = rx.recv().await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- error propagation ----------------------------------------------

    #[test]
    fn parse_error_propagates() {
        let err = match scan_source("fn broken( {", Path::new("fixture.rs")) {
            Err(ScanError::Parse { .. }) => "parse",
            _ => panic!("expected parse error"),
        };
        assert_eq!(err, "parse");
    }

    // ---- run() integration ----------------------------------------------

    /// Write a ratchet ceiling file into a throwaway workspace root
    /// (mirrors `seed_ratchet` in lint_test_sleep.rs).
    fn seed_ratchet(root: &Path, max: usize) {
        let xtask = root.join("scripts").join("xtask");
        std::fs::create_dir_all(&xtask).unwrap(); // allow-unwrap
        std::fs::write(xtask.join(RATCHET_FILE), format!("# ratchet\n{max}\n")).unwrap(); // allow-unwrap
    }

    #[test]
    fn run_walks_member_trees_and_counts_findings() {
        let dir = std::env::temp_dir().join(format!(
            "xtask-lint-unbounded-wait-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap() // allow-unwrap
                .subsec_nanos()
        ));
        let src_dir = dir.join("crates/foo/tests");
        std::fs::create_dir_all(&src_dir).unwrap(); // allow-unwrap
        std::fs::write(
            src_dir.join("t.rs"),
            "#[tokio::test]\nasync fn t() {\n    rx.recv().await;\n}\n",
        )
        .unwrap(); // allow-unwrap
        seed_ratchet(&dir, 5);
        let Report { findings, max } = run(&dir).expect("scan ok");
        assert_eq!(max, 5);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].1.line, 3);
        std::fs::remove_dir_all(&dir).unwrap(); // allow-unwrap
    }

    #[test]
    fn run_missing_ratchet_fails_closed() {
        let dir = std::env::temp_dir().join("xtask-lint-unbounded-wait-none");
        std::fs::create_dir_all(&dir).unwrap(); // allow-unwrap
        let err = run(&dir).expect_err("missing ratchet must fail");
        assert!(err.to_string().contains(RATCHET_FILE));
        std::fs::remove_dir_all(&dir).unwrap(); // allow-unwrap
    }

    #[test]
    fn run_malformed_ratchet_fails_closed() {
        let dir = std::env::temp_dir().join("xtask-lint-unbounded-wait-bad");
        std::fs::create_dir_all(&dir).unwrap(); // allow-unwrap
        seed_ratchet_raw(&dir, "# only comments\n");
        let err = run(&dir).expect_err("malformed ratchet must fail");
        assert!(err.to_string().contains("one integer line"));
        std::fs::remove_dir_all(&dir).unwrap(); // allow-unwrap
    }

    fn seed_ratchet_raw(root: &Path, content: &str) {
        let xtask = root.join("scripts").join("xtask");
        std::fs::create_dir_all(&xtask).unwrap(); // allow-unwrap
        std::fs::write(xtask.join(RATCHET_FILE), content).unwrap(); // allow-unwrap
    }

    #[test]
    fn run_skips_absent_member_roots() {
        let dir = std::env::temp_dir().join(format!(
            "xtask-lint-unbounded-wait-absent-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap() // allow-unwrap
                .subsec_nanos()
        ));
        seed_ratchet(&dir, 3);
        let Report { findings, max } = run(&dir).expect("scan ok");
        assert_eq!(max, 3);
        assert!(findings.is_empty());
        std::fs::remove_dir_all(&dir).unwrap(); // allow-unwrap
    }

    // ---- alias and glob resolution (new tests) -------------------------

    #[test]
    fn module_alias_timeout_bounds_inner_await() {
        let src = "use tokio::time as clock;\n\n#[tokio::test]\nasync fn t() {\n    let r = clock::timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn module_alias_timeout_at_bounds_inner_await() {
        let src = "use tokio::time as clock;\n\n#[tokio::test]\nasync fn t() {\n    let r = clock::timeout_at(deadline, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn module_alias_spawn_await_reported() {
        let src = "use tokio::task as task;\n\n#[tokio::test]\nasync fn t() {\n    let r = task::spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn module_alias_spawn_blocking_await_reported() {
        let src = "use tokio::task as task;\n\n#[tokio::test]\nasync fn t() {\n    let r = task::spawn_blocking(work()).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn module_alias_tcp_connect_await_reported() {
        let src = "use tokio::net as net;\n\n#[tokio::test]\nasync fn t() {\n    let s = net::TcpStream::connect(addr).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn transitive_alias_timeout_bounds_inner_await() {
        let src = "use tokio::time as clock;\nuse clock::timeout as t;\n\n#[tokio::test]\nasync fn f() {\n    let r = t(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn alias_cycle_terminates_and_reports() {
        let src = "use beta::x as alpha;\nuse alpha::y as beta;\n\n#[tokio::test]\nasync fn t() {\n    let r = alpha(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn glob_prefix_qualified_spawn_await_reported() {
        let src = "use tokio::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = task::spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn glob_imported_timeout_bounds_await_loop() {
        let src = "use tokio::time::*;\n\n#[tokio::test]\nasync fn t() {\n    loop {\n        let r = timeout(d, q.recv()).await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn recv_inside_aliased_timeout_block_not_reported() {
        let src = "use tokio::time::timeout as with_deadline;\n\n#[tokio::test]\nasync fn t() {\n    let r = with_deadline(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn leading_colon_path_bypasses_alias() {
        let src = "use crate::fake as tokio;\n\n#[tokio::test]\nasync fn t() {\n    let r = ::tokio::time::timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn aliased_extern_name_cannot_bypass_resolution() {
        let src = "use crate::fake as tokio;\n\n#[tokio::test]\nasync fn t() {\n    let r = tokio::time::timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn absolute_import_target_immune_to_alias_rewrite() {
        let src = "use crate::fake as tokio;\nuse ::tokio::time::timeout as t;\n\n#[tokio::test]\nasync fn f() {\n    let r = t(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn extern_crate_alias_spawn_await_reported() {
        let src = "extern crate tokio as runtime;\n\n#[tokio::test]\nasync fn t() {\n    let r = runtime::task::spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn glob_prefix_inside_alias_target_spawn_reported() {
        let src = "use tokio::*;\nuse task::spawn as s;\n\n#[tokio::test]\nasync fn t() {\n    let r = s(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn nested_block_glob_spawn_reported() {
        let src = "#[tokio::test]\nasync fn t() {\n    {\n        use tokio::task::*;\n        let r = spawn(work()).await;\n    }\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    // ---- glob self-referential regression tests ------------------------

    #[test]
    fn glob_in_scope_qualified_spawn_still_reported() {
        let src = "use tokio::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = tokio::spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn glob_in_scope_qualified_timeout_still_bounds() {
        let src = "use tokio::time::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = tokio::time::timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    // ---- namespace / scope / shadow adversarial battery -----------------

    #[test]
    fn local_shadow_fn_beats_glob_import() {
        let src = "use tokio::time::*;\n\n#[tokio::test]\nasync fn t() {\n    fn timeout<T>(d: T, f: T) -> T { f }\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn same_scope_explicit_and_glob_stay_ambiguous() {
        let src = "use my::timeout;\nuse tokio::time::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn type_only_import_does_not_mask_glob_spawn() {
        let src = "use types::spawn;\nuse tokio::task::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn scope_local_fn_item_beats_glob_import() {
        let src = "mod m {\n    use tokio::time::*;\n    fn timeout<T>(d: T, f: T) -> T { f }\n    #[tokio::test]\n    async fn t() {\n        let r = timeout(d, async { rx.recv().await; }).await;\n    }\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn inner_glob_does_not_suppress_outer_spawn_import() {
        let src = "use tokio::task::spawn;\nmod inner {\n    use super::*;\n    use crate::helpers::*;\n    #[tokio::test]\n    async fn t() {\n        let r = spawn(work()).await;\n    }\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn nested_block_import_cannot_wrongly_bound() {
        let src = "use my::timeout;\n\n#[tokio::test]\nasync fn t() {\n    { use tokio::time::timeout; }\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn conflicting_sibling_block_imports_stay_ambiguous() {
        let src = "#[tokio::test]\nasync fn t() {\n    { use tokio::time::timeout; }\n    { use crate::helpers::timeout; }\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    #[test]
    fn qualified_alias_immune_to_value_shadow() {
        let src = "use tokio::time as clock;\n\n#[tokio::test]\nasync fn t() {\n    let clock = 5;\n    let r = clock::timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn tuple_struct_ctor_beats_glob_import() {
        let src = "struct timeout<D, F>(D, F);\nuse tokio::time::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn top_level_body_import_and_outer_import_ambiguous() {
        let src = "use tokio::task::spawn;\n\n#[tokio::test]\nasync fn t() {\n    use crate::helpers::spawn;\n    let r = spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn dual_namespace_imports_keep_both_readings() {
        let src = "use tokio::task::spawn;\nuse types::spawn;\n\n#[tokio::test]\nasync fn t() {\n    let r = spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn enum_name_does_not_suppress_spawn_call() {
        let src = "enum spawn { A }\nuse tokio::task::spawn;\n\n#[tokio::test]\nasync fn t() {\n    let r = spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn named_field_struct_does_not_suppress_spawn_call() {
        let src = "struct spawn { x: u32 }\nuse tokio::task::spawn;\n\n#[tokio::test]\nasync fn t() {\n    let r = spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn type_alias_does_not_suppress_spawn_call() {
        let src = "type spawn = ();\nuse tokio::task::spawn;\n\n#[tokio::test]\nasync fn t() {\n    let r = spawn(work()).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn late_local_binding_does_not_suppress_earlier_detection() {
        let src = "use tokio::task::spawn;\n\n#[tokio::test]\nasync fn t() {\n    let r = spawn(work()).await;\n    let spawn = helper;\n}\n";
        assert_eq!(findings(src), vec![5]);
    }

    // ---- precedence-rule bounding (Task 1.4) ---------------------------

    #[test]
    fn named_import_bounds_despite_same_scope_glob() {
        // Rule 1: explicit named import from body_top beats same-scope glob
        let src = "use tokio::time::timeout;\nuse super::*;\n\n#[tokio::test]\nasync fn t() {\n    loop {\n        let r = timeout(d, q.recv()).await;\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn qualified_timeout_bounds_despite_glob() {
        // Rule 2: literal qualified path bounds; globs do not block
        let src = "use streaming::*;\n\n#[tokio::test]\nasync fn t() {\n    let r = tokio::time::timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn inner_glob_blocks_named_rule() {
        // Rule 1 blocked: inner-scope glob is strictly deeper than named import
        let src = "use tokio::time::timeout;\nmod inner {\n    use super::*;\n    use crate::helpers::*;\n    #[tokio::test]\n    async fn t() {\n        let r = timeout(d, async { rx.recv().await; }).await;\n    }\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn local_binding_blocks_bounding_beside_named_import() {
        // Local reading blocks all rules
        let src = "use tokio::time::timeout;\n\n#[tokio::test]\nasync fn t() {\n    let timeout = helper;\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![6]);
    }

    #[test]
    fn deeper_nested_glob_blocks_named_rule() {
        // Rule 1 blocked: body_nested Named (origin restriction) + deeper glob
        let src = "#[tokio::test]\nasync fn t() {\n    {\n        use tokio::time::timeout;\n        {\n            use crate::helpers::*;\n            let r = timeout(d, async { rx.recv().await; }).await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn nested_block_named_import_alone_does_not_bound() {
        // Rule 1 blocked: Named from body_nested (origin restriction)
        let src = "#[tokio::test]\nasync fn t() {\n    { use tokio::time::timeout; }\n    let r = timeout(d, async { rx.recv().await; }).await;\n}\n";
        assert_eq!(findings(src), vec![4]);
    }

    // ---- alias-expansion memo (Task 1.1) -------------------------------

    #[test]
    fn expand_memo_serves_repeated_states_linear() {
        let mut top = Imports::new();
        for i in 1..=11 {
            let from = format!("a{i}");
            let to = format!("a{}", i + 1);
            top.named.insert(from, vec![to.clone(), to]);
        }
        top.named.insert(
            "a12".to_string(),
            vec![
                "tokio::time::timeout".to_string(),
                "tokio::time::timeout".to_string(),
            ],
        );
        let result = expand_readings("a1", &[], &top, &[]);
        let calls = EXPAND_CALLS.with(Cell::get);
        assert!(
            calls <= 4 * 12 + 32,
            "expand_inner calls {calls} exceeded linear bound"
        );

        let mut control = Imports::new();
        control.named.insert(
            "a1".to_string(),
            vec![
                "tokio::time::timeout".to_string(),
                "tokio::time::timeout".to_string(),
            ],
        );
        let control_result = expand_readings("a1", &[], &control, &[]);
        assert_eq!(
            result,
            vec![("tokio::time::timeout".to_string(), None)],
            "12-edge alias chain reading"
        );
        assert_eq!(result, control_result);
    }

    #[test]
    fn expand_memo_reconvergence_yields_both_readings() {
        let mut top = Imports::new();
        top.named
            .insert("r".to_string(), vec!["a".to_string(), "x".to_string()]);
        top.named.insert("a".to_string(), vec!["x".to_string()]);
        top.named.insert("x".to_string(), vec!["a".to_string()]);
        let mut readings = expand_readings("r::t", &[], &top, &[]);
        readings.sort();
        assert_eq!(
            readings,
            vec![("a::t".to_string(), None), ("x::t".to_string(), None)]
        );
    }

    // ---- candidate dedup (Task 1.2) -------------------------------------

    #[test]
    fn shadow_duplicate_alias_bounds_without_overreport() {
        let src = "mod tests {\n    use tokio::time::timeout as tt;\n    mod deep {\n        use tokio::time::timeout as tt;\n        #[tokio::test]\n        async fn t() {\n            let v = tt(d, async { rx.recv().await }).await;\n        }\n    }\n}\n";
        assert!(findings(src).is_empty());
    }

    #[test]
    fn conflicting_duplicate_alias_still_reports() {
        let src = "mod tests {\n    use tokio::time::timeout as tt;\n    mod deep {\n        use std::fake::timeout as tt;\n        #[tokio::test]\n        async fn t() {\n            let v = tt(d, async { rx.recv().await }).await;\n        }\n    }\n}\n";
        assert_eq!(findings(src), vec![7]);
    }

    #[test]
    fn dedup_keeps_greatest_depth_for_identical_readings() {
        let first = Candidate {
            path: "tokio::time::timeout".to_string(),
            provenance: Provenance::Named {
                depth: 1,
                from_body_top_or_chain: true,
            },
        };
        let second = Candidate {
            path: "tokio::time::timeout".to_string(),
            provenance: Provenance::Named {
                depth: 2,
                from_body_top_or_chain: true,
            },
        };
        let deduped = dedup_candidates(vec![first, second]);
        assert_eq!(deduped.len(), 1, "identical readings dedup to one");
        match deduped[0].provenance {
            Provenance::Named { depth, .. } => {
                assert_eq!(depth, 2, "innermost depth retained");
            }
            other => panic!("expected Named provenance, got {other:?}"),
        }
    }

    // ---- mod-in-fn imports do not leak (Task 1.3) -----------------------

    #[test]
    fn mod_local_alias_does_not_leak_into_enclosing_resolution() {
        let src = "#[tokio::test]\nasync fn t() {\n    use helpers::timeout as tt;\n    mod inner {\n        use tokio::time as helpers;\n    }\n    let v = tt(d, async { rx.recv().await }).await;\n}\n";
        assert_eq!(findings(src), vec![7]);
    }
}
