//! Binding-plan analysis for the mutating rhai path (change `rhai-binding-plan`).
//!
//! A [`BindingPlan`] states, per exchange container (`properties`, `headers`,
//! `body`), how much of the container the script can reach, so the mutating
//! evaluation only converts, binds, and compares what the script can observe.
//!
//! The decision is computed from exactly THREE inputs (design.md, AMENDMENT 4):
//!
//! 1. `Expr::Variable` nodes carrying a container name — the only way a script
//!    touches the container value. A literal first-link read on an unwritable
//!    container prunes to that key; every other use binds in full.
//! 2. Binders of the container name (`let`/`const`, both `for` binds, function
//!    and closure parameters, closure captures, `Share`, catch binders) — the
//!    transaction commits a scope rebinding, so an unbound rebinding would
//!    silently lose a write.
//! 3. `is_def_var` — its argument can be computed, and the call answers
//!    `scope.contains`, which the plan would change.
//!
//! Reader calls (`property`/`header`/`has_property`/`has_header`) are NOT
//! binding inputs: the mutating readers are JSON-backed and answer from the
//! pre-run state under any plan, so reader reachability (literal, aliased,
//! computed, or through rhai's string→`FnPtr` coercion) never forces a bind.
//!
//! `Skip` — no variable use, no binder, and no `is_def_var` call. Anything the
//! walk does not expressly classify — unknown AST shapes — binds in full
//! (when in doubt: `Full`; a wrong `Full` costs time, a wrong `Skip` breaks
//! user scripts).
//!
//! The same walk also decides `may_mutate`, the write-back compare gate: a
//! container is compare-skippable only when it shows no binder, no assignment
//! rooted at it, no method call on a chain rooted at it, no chain rooted at it
//! passed to a call, no `for`-in source chain rooted at it, and no `is_def_var`
//! call anywhere — or the walk cannot rule those out. A binder is
//! mutation-capable regardless of the binding choice; pure read chains are not
//! mutation-capable.
//!
//! ASSUMPTION: leaving a plain `Read` chain out of `may_mutate` relies on
//! rhai's copy-on-assign semantics for scope values — maps and arrays are
//! cloned on plain assignment, so a read-only alias can never write back
//! through the original. A future rhai upgrade that shares on plain assignment
//! must revisit the compare skip.
//!
//! The module also holds [`ReaderView`], the per-evaluation JSON-backed view
//! the mutating path registers `property()`/`header()`/`has_property()`/
//! `has_header()` against (Task 1.2).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use camel_language_api::{LanguageError, Value};
use rhai::{AST, Expr, Stmt};

use crate::converter::json_to_dynamic;

/// How much of one exchange container the script can reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ContainerPlan {
    /// The script cannot touch the container: no conversion, no scope binding,
    /// no write-back compare.
    Skip,
    /// The script only reads these literal first-link keys; bind and compare
    /// exactly this key set.
    Pruned(BTreeSet<String>),
    /// The script can reach the whole container: today's full behaviour.
    Full,
}

/// The three containers the binding plan covers.
///
/// `properties` and `headers` are keyed maps and can be pruned; `body` is a
/// single value, so it takes [`ContainerPlan::Skip`] or [`ContainerPlan::Full`]
/// only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Properties,
    Headers,
    Body,
}

impl Container {
    /// Every container, in slot order (the order of the per-container fact
    /// arrays; it matches `BindingPlan`'s field order, not the inbound
    /// conversion order).
    const ALL: [Container; 3] = [Container::Properties, Container::Headers, Container::Body];

    /// Internal slot index for the per-container fact arrays.
    const fn index(self) -> usize {
        match self {
            Container::Properties => 0,
            Container::Headers => 1,
            Container::Body => 2,
        }
    }

    /// Map a script identifier to the container it names, if any.
    fn from_name(name: &str) -> Option<Container> {
        match name {
            "properties" => Some(Container::Properties),
            "headers" => Some(Container::Headers),
            "body" => Some(Container::Body),
            _ => None,
        }
    }
}

/// Per-container "the script might mutate this" flags consumed by the
/// write-back gate.
///
/// The strict proof is the same conservative fact set the binding walk
/// consumes: a container is compare-skippable only when the script shows no
/// binder of its name, no assignment rooted at it, no method call on any chain
/// rooted at it, no chain rooted at it passed to any call, no `for`-in source
/// chain rooted at it, and no `is_def_var` call anywhere. Any of those — or any
/// doubt, such as an unclassified node touching the container — keeps the flag
/// `true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContainerFlags {
    pub properties: bool,
    pub headers: bool,
    pub body: bool,
}

impl ContainerFlags {
    /// Conservative value: every container may be mutated, so the compare
    /// runs. Test-only once [`BindingPlan::compute`] produces the strict
    /// proof; the forced all-`Full` oracle leg restores it to distinguish the
    /// compare-skip from the compare.
    #[cfg(test)]
    pub(crate) const ALL_TRUE: ContainerFlags = ContainerFlags {
        properties: true,
        headers: true,
        body: true,
    };

    /// Flag for one container. Unknown containers report `true` (never skip a
    /// compare on doubt).
    pub(crate) fn get(&self, container: Container) -> bool {
        match container {
            Container::Properties => self.properties,
            Container::Headers => self.headers,
            Container::Body => self.body,
        }
    }
}

/// The per-script binding decision for the mutating path.
///
/// Not `Copy`: a pruned plan owns its key set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BindingPlan {
    pub properties: ContainerPlan,
    pub headers: ContainerPlan,
    pub body: ContainerPlan,
    pub may_mutate: ContainerFlags,
}

impl BindingPlan {
    /// The conservative plan: every container bound in full.
    ///
    /// Test-only until a production caller appears; the equivalence oracle and
    /// the size-limit tests compare a computed plan against this one.
    #[cfg(test)]
    pub(crate) fn all_full() -> BindingPlan {
        BindingPlan {
            properties: ContainerPlan::Full,
            headers: ContainerPlan::Full,
            body: ContainerPlan::Full,
            may_mutate: ContainerFlags::ALL_TRUE,
        }
    }

    /// Analyse the exec AST and return the binding plan.
    ///
    /// The walk runs on the exec AST (the one the mutating path evaluates), so
    /// the plan describes exactly the surfaces that will execute.
    pub(crate) fn compute(ast: &AST) -> BindingPlan {
        let mut walk = SurfaceWalk::default();
        // Binder evidence first (hoisted function/closure metadata and bodies),
        // then the statement tree. Both directions are monotone: a `Full` fact
        // is never undone.
        walk.scan_hoisted_functions(ast);
        walk.visit_statements(ast.statements());
        walk.finish()
    }
}

/// Per-evaluation JSON-backed reader view for one map container.
///
/// The mutating path backs `property()`/`header()` (values) and
/// `has_property()`/`has_header()` (presence) with one view per container. A
/// lookup answers from, in order:
///
/// 1. the `materialised` pre-run rhai map — the values the bind converted once
///    (the full snapshot for `Full`, the pruned keys for `Pruned`, empty for
///    `Skip`);
/// 2. the retained `fallback` map — conversions already served for keys the
///    bind did not materialise;
/// 3. the pre-run JSON map, converted on demand through the single inbound
///    converter and retained in `fallback` for the rest of the evaluation.
///
/// Every value therefore converts at most once per evaluation and always comes
/// from the pre-run JSON, never from the post-write scope: a write earlier in
/// the same script is not visible to the readers. An absent key reads as unit;
/// a stored `null` converts to unit while `has_*` still reports `true` from the
/// `json` containment map.
pub(super) struct ReaderView {
    json: Arc<HashMap<String, Value>>,
    materialised: Arc<rhai::Map>,
    fallback: Mutex<HashMap<String, rhai::Dynamic>>,
}

impl ReaderView {
    pub(super) fn new(
        json: Arc<HashMap<String, Value>>,
        materialised: Arc<rhai::Map>,
    ) -> ReaderView {
        ReaderView {
            json,
            materialised,
            fallback: Mutex::new(HashMap::new()),
        }
    }

    /// Resolve `key` against the pre-run state, converting at most once.
    ///
    /// `target` is the generic converter label (`"header entry"` /
    /// `"property entry"`), never runtime data.
    pub(super) fn lookup(&self, key: &str, target: &str) -> Result<rhai::Dynamic, LanguageError> {
        if let Some(value) = self.materialised.get(key) {
            return Ok(value.clone());
        }
        {
            let fallback = self
                .fallback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(value) = fallback.get(key) {
                return Ok(value.clone());
            }
        }
        let Some(value) = self.json.get(key) else {
            // Absent key: unit, matching the snapshot readers' contract.
            return Ok(rhai::Dynamic::UNIT);
        };
        let converted = json_to_dynamic(value, target)?;
        self.fallback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.to_string(), converted.clone());
        Ok(converted)
    }

    /// Pre-run containment test for `has_*`; never converts.
    pub(super) fn contains(&self, key: &str) -> bool {
        self.json.contains_key(key)
    }
}

/// The callee whose presence forces every container to `Full` (input (c)).
///
/// Its argument can be computed, and the call answers `scope.contains`, which a
/// pruned or skipped binding would change.
const IS_DEF_VAR: &str = "is_def_var";

/// The role an expression plays at its parent.
///
/// Only read positions can keep a container prunable; every other role binds
/// the container in full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// A read whose value the script observes — the only prunable role.
    Read,
    /// An argument of any call (`FnCall`/`MethodCall`/bare `Stmt::FnCall`;
    /// rhai operators are `FnCall`s, so an operator operand is a call argument).
    CallArgument,
    /// The source expression of a `for` loop (iteration aliases elements
    /// through shared handles).
    ForSource,
    /// The root of an assignment target (`properties.a = ...`, `properties["a"] += ...`).
    AssignmentTarget,
}

/// One link of a `Dot`/`Index` chain, in evaluation order.
struct ChainLink<'a> {
    expr: &'a Expr,
    /// `true` for the operand of a `[...]` link, `false` for a `.` link.
    index: bool,
}

/// Conservative facts about one chain rooted at a (possible) container.
#[derive(Default)]
struct ChainFacts {
    /// The literal key of the first link, when the first link is a literal read.
    first_key: Option<String>,
    /// The first link was not a literal read (dynamic subscript, unclassified).
    dynamic_first: bool,
    /// A method call appears anywhere on the chain.
    has_method: bool,
    /// A link shape the walk does not expressly classify.
    unclassified: bool,
}

/// One walk over the exec AST; accumulates per-container facts.
#[derive(Default)]
struct SurfaceWalk {
    forced_full: [bool; 3],
    pruned: [BTreeSet<String>; 3],
    may_mutate: [bool; 3],
}

impl SurfaceWalk {
    /// Mark a container as fully bound.
    fn force(&mut self, container: Container) {
        self.forced_full[container.index()] = true;
    }

    /// Mark a container as mutation-capable (the write-back compare must run).
    fn mark_mutable(&mut self, container: Container) {
        self.may_mutate[container.index()] = true;
    }

    /// A binder both binds the container in full and may mutate it: the
    /// transaction commits the rebinding (AMENDMENT 2), so the compare must
    /// run regardless of the binding choice.
    fn force_mutable(&mut self, container: Container) {
        self.force(container);
        self.mark_mutable(container);
    }

    /// Mark every container as fully bound and mutation-capable (unclassified
    /// shape or `is_def_var`).
    fn force_all(&mut self) {
        for container in Container::ALL {
            self.force_mutable(container);
        }
    }

    /// A binder of `name` forces `name`'s container to `Full` and marks it
    /// mutation-capable.
    fn bind_name(&mut self, name: &str) {
        if let Some(container) = Container::from_name(name) {
            self.force_mutable(container);
        }
    }

    /// Record one literal first-link key.
    ///
    /// `body` is a single value, not a keyed map: key pruning would change the
    /// type the script observes, so a `body` read clamps to `Full`.
    fn record_key(&mut self, container: Container, key: String) {
        if container == Container::Body {
            self.force(container);
            return;
        }
        self.pruned[container.index()].insert(key);
    }

    /// Final per-container decision from the accumulated facts.
    fn plan(&self, container: Container) -> ContainerPlan {
        if self.forced_full[container.index()] {
            return ContainerPlan::Full;
        }
        let keys = &self.pruned[container.index()];
        if keys.is_empty() {
            return ContainerPlan::Skip;
        }
        if container == Container::Body {
            return ContainerPlan::Full;
        }
        ContainerPlan::Pruned(keys.clone())
    }

    fn finish(self) -> BindingPlan {
        BindingPlan {
            properties: self.plan(Container::Properties),
            headers: self.plan(Container::Headers),
            body: self.plan(Container::Body),
            // The write-back compare is skipped only when the same conservative
            // facts show the container cannot be mutated.
            may_mutate: ContainerFlags {
                properties: self.may_mutate[Container::Properties.index()],
                headers: self.may_mutate[Container::Headers.index()],
                body: self.may_mutate[Container::Body.index()],
            },
        }
    }

    /// Scan the hoisted function and closure definitions.
    ///
    /// Parameters are binders of the container name (input (b)). Script
    /// functions cannot read the caller's scope and closures reach captured
    /// variables only through a `Stmt::Share` binder, so a hoisted body can
    /// never keep a chain prunable: any container variable inside a body binds
    /// the container in full. A body can also mutate the container through
    /// surfaces the statement walk does not classify (assignments, method
    /// calls, call arguments), so any container variable in a hoisted body is
    /// likewise mutation-capable — when in doubt, run the compare.
    ///
    /// `is_def_var` is detected inside hoisted bodies too: rhai only dispatches
    /// it on the direct call path, but recording the callee name keeps the
    /// "anywhere" rule genuinely enforced. `ScriptFuncPayload` is not nameable
    /// from outside rhai, so body scanning reuses the internals walker on a
    /// clone whose top-level statements are cleared: every node the walk then
    /// reaches comes from a hoisted body.
    fn scan_hoisted_functions(&mut self, ast: &AST) {
        for function in ast.iter_functions() {
            for param in function.params {
                self.bind_name(param);
            }
        }

        if !ast.has_functions() {
            return;
        }
        let mut bodies = ast.clone();
        bodies.clear_statements();
        bodies.walk(&mut |path: &[rhai::ASTNode]| {
            let node = path.last();
            if let Some(rhai::ASTNode::Expr(Expr::Variable(var, ..))) = node
                && let Some(container) = Container::from_name(var.1.as_str())
            {
                self.force_mutable(container);
            }
            let callee = match node {
                Some(rhai::ASTNode::Expr(Expr::FnCall(call, ..)))
                | Some(rhai::ASTNode::Stmt(Stmt::FnCall(call, ..))) => Some(call.name.as_str()),
                _ => None,
            };
            if callee == Some(IS_DEF_VAR) {
                self.force_all();
            }
            true
        });
    }

    fn visit_statements(&mut self, statements: &[Stmt]) {
        for stmt in statements {
            self.visit_stmt(stmt);
        }
    }

    fn visit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Noop(..) => {}
            Stmt::If(flow, ..) => {
                self.visit_expr(&flow.expr, Role::Read);
                self.visit_statements(flow.body.statements());
                self.visit_statements(flow.branch.statements());
            }
            Stmt::While(flow, ..) => {
                self.visit_expr(&flow.expr, Role::Read);
                self.visit_statements(flow.body.statements());
            }
            Stmt::Do(flow, ..) => {
                self.visit_statements(flow.body.statements());
                self.visit_expr(&flow.expr, Role::Read);
            }
            Stmt::For(binds, ..) => {
                let (var, counter, flow) = &**binds;
                // BOTH binds of a `for` loop are binders (input (b)).
                self.bind_name(var.name.as_str());
                if let Some(counter) = counter {
                    self.bind_name(counter.name.as_str());
                }
                self.visit_expr(&flow.expr, Role::ForSource);
                self.visit_statements(flow.body.statements());
            }
            Stmt::Var(binding, _options, ..) => {
                // `let` and `const` (`ASTFlags::CONSTANT`) are both binders of
                // the name; the flag does not change the classification.
                let (name, value, _) = &**binding;
                self.bind_name(name.name.as_str());
                self.visit_expr(value, Role::Read);
            }
            Stmt::Assignment(assign) => {
                let (_, binary) = &**assign;
                self.visit_expr(&binary.lhs, Role::AssignmentTarget);
                self.visit_expr(&binary.rhs, Role::Read);
            }
            Stmt::FnCall(call, ..) => {
                self.visit_callee(call.name.as_str());
                self.visit_call_args(&call.args);
            }
            Stmt::Block(block) => self.visit_statements(block.statements()),
            Stmt::TryCatch(flow, ..) => {
                // The catch binder lives in the flow expression (`()` when the
                // catch binds nothing).
                if let Expr::Variable(var, ..) = &flow.expr {
                    self.bind_name(var.1.as_str());
                }
                self.visit_statements(flow.body.statements());
                self.visit_statements(flow.branch.statements());
            }
            Stmt::Expr(expr) => self.visit_expr(expr, Role::Read),
            Stmt::BreakLoop(expr, ..) => {
                if let Some(expr) = expr {
                    self.visit_expr(expr, Role::Read);
                }
            }
            Stmt::Return(expr, ..) => {
                if let Some(expr) = expr {
                    self.visit_expr(expr, Role::Read);
                }
            }
            Stmt::Share(names) => {
                for (name, _) in names.iter() {
                    self.bind_name(name.name.as_str());
                }
            }
            // Unknown / unclassified statement shape: when in doubt, `Full`.
            _ => self.force_all(),
        }
    }

    fn visit_call_args(&mut self, args: &[Expr]) {
        for arg in args {
            self.visit_expr(arg, Role::CallArgument);
        }
    }

    /// A call by name: `is_def_var` binds every container (input (c)).
    fn visit_callee(&mut self, name: &str) {
        if name == IS_DEF_VAR {
            self.force_all();
        }
    }

    fn visit_expr(&mut self, expr: &Expr, role: Role) {
        match expr {
            // A bare container variable exposes the whole container. Passing it
            // to a call, assigning it, or iterating over it is mutation-capable
            // indirection; a plain read is not.
            Expr::Variable(var, ..) => {
                if let Some(container) = Container::from_name(var.1.as_str()) {
                    self.force(container);
                    if role != Role::Read {
                        self.mark_mutable(container);
                    }
                }
            }
            Expr::Dot(..) | Expr::Index(..) => self.visit_chain(expr, role),
            // Composite literals are classified element-by-element.
            Expr::Array(items, ..) => {
                for item in items.iter() {
                    self.visit_expr(item, Role::Read);
                }
            }
            Expr::Map(entries, ..) => {
                for (_, value) in entries.0.iter() {
                    self.visit_expr(value, Role::Read);
                }
            }
            // Deliberately NOT descended: interpolated strings are the
            // unclassified fallthrough anchor.
            Expr::InterpolatedString(..) => self.force_all(),
            Expr::FnCall(call, ..) => {
                self.visit_callee(call.name.as_str());
                self.visit_call_args(&call.args);
            }
            // A method call outside a `Dot` chain has no visible receiver; the
            // parser never produces one, so treat it as unclassified.
            Expr::MethodCall(call, ..) => {
                self.visit_callee(call.name.as_str());
                self.visit_call_args(&call.args);
                self.force_all();
            }
            Expr::Stmt(block) => self.visit_statements(block.statements()),
            Expr::And(items, ..) | Expr::Or(items, ..) | Expr::Coalesce(items, ..) => {
                for item in items.iter() {
                    self.visit_expr(item, Role::Read);
                }
            }
            Expr::DynamicConstant(..)
            | Expr::BoolConstant(..)
            | Expr::IntegerConstant(..)
            | Expr::FloatConstant(..)
            | Expr::CharConstant(..)
            | Expr::StringConstant(..)
            | Expr::Unit(..)
            | Expr::ThisPtr(..)
            | Expr::Property(..) => {}
            // Unknown / unclassified expression shape: when in doubt, `Full`.
            _ => self.force_all(),
        }
    }

    /// Classify a `Dot`/`Index` chain rooted at (possibly) a container.
    fn visit_chain(&mut self, expr: &Expr, role: Role) {
        let mut links = Vec::new();
        let base = collect_links(expr, &mut links);
        let mut facts = ChainFacts::default();

        let mut first_seen = false;
        for link in &links {
            let is_first = !first_seen;
            first_seen = true;
            self.visit_link(link, is_first, &mut facts);
        }

        let container = match base {
            Expr::Variable(var, ..) => Container::from_name(var.1.as_str()),
            // Not container-rooted: the base is an ordinary expression whose
            // own sub-expressions still need classifying.
            other => {
                self.visit_expr(other, Role::Read);
                None
            }
        };

        let Some(container) = container else {
            return;
        };
        // Mutation-capable indirection: a write role (assignment target, call
        // argument, `for`-in source), a method call anywhere on the chain, or a
        // dynamic/unclassified shape the walk cannot rule out. A plain literal
        // read needs no compare.
        if role != Role::Read || facts.has_method || facts.unclassified || facts.dynamic_first {
            self.mark_mutable(container);
        }
        // Only a read position can keep a key set. Any write, call argument,
        // or iteration source exposes the whole container, as does a method
        // call, a dynamic first link, an unclassified link, or a chain with no
        // literal first link.
        let prunable =
            role == Role::Read && !facts.has_method && !facts.unclassified && !facts.dynamic_first;
        match facts.first_key {
            Some(key) if prunable => self.record_key(container, key),
            _ => self.force(container),
        }
    }

    /// Fold one chain link into the chain facts, visiting its sub-expressions.
    fn visit_link(&mut self, link: &ChainLink<'_>, is_first: bool, facts: &mut ChainFacts) {
        match link.expr {
            // `lhs.prop` — a literal dot read (the parser lowers `.id` to
            // `Property`).
            Expr::Property(property, ..) => {
                if is_first {
                    facts.first_key = Some(property.2.to_string());
                }
            }
            // `lhs["k"]` — a literal subscript read.
            Expr::StringConstant(key, ..) if link.index => {
                if is_first {
                    facts.first_key = Some(key.to_string());
                }
                // The operand is visited separately below; a string constant
                // carries no expression.
            }
            Expr::MethodCall(call, ..) => {
                // A method call anywhere on the chain rules out pruning.
                facts.has_method = true;
                self.visit_callee(call.name.as_str());
                self.visit_call_args(&call.args);
            }
            // A dynamic subscript or a surviving variable link.
            Expr::Variable(..) | Expr::Index(..) | Expr::Dot(..) => {
                if is_first {
                    facts.dynamic_first = true;
                }
            }
            other => {
                // An unclassified link shape (e.g. a constant subscript operand
                // below the first link) keeps the value complete only when the
                // first link is a literal read; anything else binds in full.
                if is_first {
                    facts.dynamic_first = true;
                } else if matches!(
                    other,
                    Expr::IntegerConstant(..)
                        | Expr::BoolConstant(..)
                        | Expr::FloatConstant(..)
                        | Expr::CharConstant(..)
                        | Expr::Unit(..)
                        | Expr::DynamicConstant(..)
                ) {
                    // A constant link below the first literal link: the value
                    // bound for the first key is still complete.
                } else {
                    facts.unclassified = true;
                }
            }
        }

        // A subscript operand is visited separately as its own chain: both
        // containers of `properties.a[headers.k]` classify independently.
        if link.index {
            self.visit_expr(link.expr, Role::Read);
        }
    }
}

/// Collect a chain's links in evaluation order and return its base expression.
fn collect_links<'a>(expr: &'a Expr, links: &mut Vec<ChainLink<'a>>) -> &'a Expr {
    match expr {
        Expr::Dot(binary, ..) => {
            let base = collect_links(&binary.lhs, links);
            push_rhs_links(&binary.rhs, links);
            base
        }
        // A bracket operand is ONE link, except for a right-bound indexing
        // chain (`base[i1][i2]` parses as `Index { lhs: base, rhs:
        // Index { lhs: i1, rhs: i2 } }`): each operand is its own link.
        // The subscript expression is not a chain of the indexed container:
        // it is re-visited as its own chain, so `properties[headers.k]`
        // classifies both containers independently (`properties` by the
        // dynamic subscript, `headers` by its own read).
        Expr::Index(binary, ..) => {
            let base = collect_links(&binary.lhs, links);
            push_index_links(&binary.rhs, links);
            base
        }
        other => other,
    }
}

/// Push the index operands encoded in an `Index` right-hand side.
///
/// `base[i1][i2]` is right-bound: the outer node is
/// `Index { lhs: base, rhs: Index { lhs: i1, rhs: i2 } }`. Each operand is one
/// chain link in evaluation order.
fn push_index_links<'a>(expr: &'a Expr, links: &mut Vec<ChainLink<'a>>) {
    match expr {
        Expr::Index(binary, ..) => {
            links.push(ChainLink {
                expr: &binary.lhs,
                index: true,
            });
            push_index_links(&binary.rhs, links);
        }
        other => links.push(ChainLink {
            expr: other,
            index: true,
        }),
    }
}

/// Push the links encoded in a `Dot` right-hand side.
///
/// `Dot`/`Index` chains are binary trees, not flat lists: the right-hand side
/// of a `Dot` can itself be a chain (`lhs.method().prop`, and the rewritten
/// `a.b[c].d` combinations), so this recurses through both sides. A bracket
/// link found here is pushed whole, exactly like its left-nested counterpart.
fn push_rhs_links<'a>(expr: &'a Expr, links: &mut Vec<ChainLink<'a>>) {
    match expr {
        Expr::Dot(binary, ..) => {
            push_rhs_links(&binary.lhs, links);
            push_rhs_links(&binary.rhs, links);
        }
        Expr::Index(binary, ..) => {
            push_rhs_links(&binary.lhs, links);
            push_index_links(&binary.rhs, links);
        }
        other => links.push(ChainLink {
            expr: other,
            index: false,
        }),
    }
}

/// Compile `script` exactly like the mutating path and analyse the exec AST.
///
/// Test-only helper: production code computes the plan from the cached exec AST
/// in `create_mutating_expression` (Task 1.2).
#[cfg(test)]
pub(crate) fn plan_for(script: &str) -> BindingPlan {
    use camel_language_api::RhaiLimitsConfig;

    let limits = RhaiLimitsConfig::default();
    let engine = crate::RhaiLanguage::create_base_engine(&limits);
    let ast = engine
        .compile(script)
        .expect("binding-plan test scripts must compile");
    BindingPlan::compute(&ast)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{ContainerPlan, plan_for};

    fn pruned(keys: &[&str]) -> ContainerPlan {
        ContainerPlan::Pruned(
            keys.iter()
                .map(|k| (*k).to_string())
                .collect::<BTreeSet<String>>(),
        )
    }

    #[test]
    fn binding_plan_skips_an_unreferenced_container() {
        let plan = plan_for("headers[\"h\"] = 1;");
        assert_eq!(plan.headers, ContainerPlan::Full, "headers is written");
        assert_eq!(plan.properties, ContainerPlan::Skip, "properties untouched");
        assert_eq!(plan.body, ContainerPlan::Skip, "body untouched");
    }

    #[test]
    fn binding_plan_prunes_to_literal_keys() {
        let plan = plan_for("let x = properties.a; let y = properties[\"b\"]; x + y");
        assert_eq!(plan.properties, pruned(&["a", "b"]));
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_dynamic_access() {
        let plan = plan_for("let k = \"a\"; let x = properties[k];");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_bare_container_use() {
        let plan = plan_for("let p = properties;");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_dot_write() {
        let plan = plan_for("properties.a = 1;");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_index_write() {
        let plan = plan_for("properties[\"a\"] += 1;");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_when_a_chain_is_passed_to_a_call() {
        let plan = plan_for("let v = to_string(properties.a.b);");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_when_a_method_call_targets_the_container() {
        let plan = plan_for("let n = properties.keys().len();");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn is_def_var_forces_full_on_every_container() {
        let plan = plan_for("let d = is_def_var(\"properties\");");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Full);
        assert_eq!(plan.body, ContainerPlan::Full);
    }

    #[test]
    fn is_def_var_computed_argument_forces_full() {
        let plan = plan_for("let n = \"properties\"; let d = is_def_var(n);");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Full);
        assert_eq!(plan.body, ContainerPlan::Full);
    }

    #[test]
    fn coerced_string_reader_keeps_containers_skip() {
        let plan = plan_for("[\"k\"].map(\"property\")");
        assert_eq!(plan.properties, ContainerPlan::Skip);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);

        let twin = plan_for("[\"k\"].some(\"has_property\")");
        assert_eq!(twin.properties, ContainerPlan::Skip);
        assert_eq!(twin.headers, ContainerPlan::Skip);
        assert_eq!(twin.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_visits_subscript_operators_as_own_chains() {
        let plan = plan_for("let x = properties.a[headers.k]; x");
        assert_eq!(plan.properties, pruned(&["a"]));
        assert_eq!(plan.headers, pruned(&["k"]));
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_subscript_operand_visited_properties_full_headers_pruned() {
        let plan = plan_for("properties[headers.k]");
        assert_eq!(
            plan.properties,
            ContainerPlan::Full,
            "a dynamic first-link subscript binds properties in full"
        );
        assert_eq!(
            plan.headers,
            pruned(&["k"]),
            "the bracket operand is visited as its own chain"
        );
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_nested_subscript_operand_forces_full() {
        let plan = plan_for("properties[headers[k2]]");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(
            plan.headers,
            ContainerPlan::Full,
            "the operand's own first link is a dynamic subscript"
        );
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_subscript_suffix_chain_keeps_operand_pruned() {
        let plan = plan_for("properties[headers.k].a");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(
            plan.headers,
            pruned(&["k"]),
            "the suffix link does not decompose the bracket operand"
        );
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_operator_operand() {
        let plan = plan_for("let z = properties.a + 1; z");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_let_rebinding() {
        let plan = plan_for("let properties = #{a: 1};");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_const_binder() {
        let plan = plan_for("const properties = 1;");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_for_variable_binder() {
        let plan = plan_for("for properties in [1,2] { print(\"loop\"); }");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_for_counter_binder() {
        let plan = plan_for("for (x, properties) in \"ab\" { let y = x; }");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_function_parameter_binder() {
        let plan = plan_for("fn f(headers) { headers }  f(1)");
        assert_eq!(plan.headers, ContainerPlan::Full);
        assert_eq!(plan.properties, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_closure_parameter_binder() {
        let plan = plan_for("let f = |properties| 7;");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_closure_capture() {
        let plan = plan_for("let f = || properties.a; f()");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_catch_binder() {
        let plan = plan_for("try { throw 1; } catch (properties) { }");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_falls_back_on_unclassified_node() {
        let plan = plan_for("`v=${properties.a}`");
        assert_eq!(plan.properties, ContainerPlan::Full);
        assert_eq!(plan.headers, ContainerPlan::Full);
        assert_eq!(plan.body, ContainerPlan::Full);
    }

    #[test]
    fn mutating_has_property_tests_containment_without_binding() {
        let plan = plan_for("let p = has_property(\"k\");");
        assert_eq!(plan.properties, ContainerPlan::Skip);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn binding_plan_prunes_chained_literal_subscripts() {
        // Right-bound indexing chains: `properties["a"]["x"]` parses as
        // `Index { lhs: properties, rhs: Index { lhs: "a", rhs: "x" } }`.
        let plan = plan_for(r#"let s = [properties["a"]["x"], properties.b.y]; s"#);
        assert_eq!(plan.properties, pruned(&["a", "b"]));
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);
    }

    #[test]
    fn for_in_source_keeps_may_mutate() {
        // Iteration aliases elements through shared handles: the compare must
        // still run even though the source chain is only read.
        let plan = plan_for("let s = 0; for e in properties.a { s += e; } s");
        assert!(
            plan.may_mutate.properties,
            "a for-in source chain rooted at the container may mutate it"
        );
        assert_eq!(
            plan.properties,
            ContainerPlan::Full,
            "an iteration source binds the container in full"
        );
    }

    #[test]
    fn hoisted_body_is_def_var_keeps_may_mutate() {
        // `is_def_var` inside a hoisted function body still answers
        // `scope.contains`; the plan must run every compare.
        let plan = plan_for(r#"fn f() { is_def_var("properties"); } f()"#);
        assert!(
            plan.may_mutate.properties,
            "a hoisted-body is_def_var may observe the binding"
        );
        assert_eq!(plan.properties, ContainerPlan::Full);
    }

    #[test]
    fn unmutated_literal_read_keeps_may_mutate_false() {
        let plan = plan_for("let v = properties.a; v");
        assert!(
            !plan.may_mutate.properties,
            "a literal read cannot mutate the container"
        );
        assert_eq!(plan.properties, pruned(&["a"]));
    }

    #[test]
    fn reader_fallback_conversion_is_retained() {
        use std::collections::HashMap;
        use std::sync::Arc;

        use camel_language_api::Value;

        use super::ReaderView;

        let mut object = serde_json::Map::new();
        object.insert("x".to_string(), Value::from(1));
        object.insert("y".to_string(), Value::from(2));
        object.insert("z".to_string(), Value::from(3));

        let mut json = HashMap::new();
        json.insert("k".to_string(), Value::Object(object));

        let view = ReaderView::new(Arc::new(json), Arc::new(rhai::Map::new()));

        let before = crate::converter::convert_node_visits();
        let first = view.lookup("k", "property entry").expect("lookup converts");
        let first_delta = crate::converter::convert_node_visits() - before;

        let before = crate::converter::convert_node_visits();
        let second = view.lookup("k", "property entry").expect("lookup retained");
        let second_delta = crate::converter::convert_node_visits() - before;

        assert_eq!(first_delta, 4, "map node + three scalars convert once");
        assert_eq!(
            second_delta, 0,
            "the retained fallback answers the second read"
        );
        assert_eq!(
            crate::converter::dynamic_to_value(first, "property entry")
                .expect("first lookup converts outbound"),
            crate::converter::dynamic_to_value(second, "property entry")
                .expect("second lookup converts outbound"),
            "both reads return the same value"
        );
        assert!(
            view.lookup("absent", "property entry")
                .expect("absent lookup")
                .is_unit(),
            "an absent key reads as unit"
        );
    }
}
