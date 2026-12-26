//! What the host that will run the routes provides.
//!
//! A route is a plan; the host that runs it may lack things the plan assumes.
//! A [`HostProfile`] answers, for every host capability, whether this host has
//! it. Two kinds exist:
//!
//! - [`HostProfile::native`] is the open-world default: every host capability
//!   is available, code nobody classified is accepted, and endpoint schemes
//!   are left to the registry. Validation against it never rejects.
//! - [`HostProfile::restricted`] is the opposite: an allowlist that provides
//!   nothing until the host lists it, so a host capability added later stays
//!   unavailable until a host provides it on purpose.
//!
//! A restricted host is built through [`RestrictedProfile`], which owns the
//! restricting mutators. The native profile exposes none of them, so native
//! admission cannot be restricted after the fact.
//!
//! Named extensions (beans, custom languages) are not held here: a name is not
//! an object. They resolve through a [`NamedExtensions`] lookup at admission
//! time, so the declaration travels with the registered object.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

use camel_api::HostCapability;
use camel_api::HostCapabilityError;
use camel_api::HostCapabilityViolation;
use camel_api::HostRequirement;
use camel_api::HostRequirements;
use camel_api::LanguageExpressionDef;
use camel_api::Unavailability;
use camel_api::aggregator::CompletionCondition;
use camel_api::aggregator::CompletionMode;
use camel_api::aggregator::CorrelationStrategy;
use camel_api::declarative::ValueSourceDef;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::loop_eip::LoopMode;
use camel_bean::BeanRegistry;
use camel_processor::aggregator::{EngineLanguageKind, LanguageOrigin, SharedLanguageRegistry};

use crate::lifecycle::application::route_definition::BuilderStep;
use crate::lifecycle::application::route_definition::RouteDefinition;

/// The kind of a named extension point registered by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ExtensionKind {
    /// A bean registered in the bean registry (`bean:` steps).
    Bean,
    /// A language registered under a name.
    Language,
    /// An idempotent repository registered under a name.
    IdempotentRepository,
}

impl ExtensionKind {
    /// The label diagnostics use for this kind.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Bean => "bean",
            Self::Language => "language",
            Self::IdempotentRepository => "idempotent repository",
        }
    }
}

/// A language the engine itself provides, classified by the engine rather
/// than by a registry entry.
///
/// A custom implementation registered under a built-in spelling is not this:
/// it resolves through its own registry entry, so the spelling grants nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EngineLanguage {
    /// The `simple` language.
    Simple,
    /// The `jsonpath` language.
    JsonPath,
    /// The `xpath` language.
    XPath,
    /// The `rhai` language.
    Rhai,
    /// The `js` and `javascript` languages.
    JavaScript,
    /// The `minijinja` language.
    MiniJinja,
}

/// What a named extension point resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedExtension {
    /// An engine-provided built-in language: the engine supplies its
    /// classification.
    EngineBuiltIn(EngineLanguage),
    /// A registered entry, carrying the declaration recorded with it.
    Registered(HostRequirements),
    /// Nothing is registered under that name: unknown.
    Unresolved,
}

/// Resolves a named extension point to the object registered under that name.
///
/// The declaration travels with the registered object, never with the name:
/// the same profile checked against two registries can classify the same name
/// differently, which is the point of keeping names out of the profile.
pub trait NamedExtensions: std::fmt::Debug + Send + Sync {
    /// What `name` resolves to for `kind`.
    #[must_use]
    fn resolve(&self, kind: ExtensionKind, name: &str) -> ResolvedExtension;
}

/// The empty lookup: every name is unresolved.
///
/// A restricted profile rejects what it cannot resolve, so this is the lookup
/// a host without a registry uses.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoExtensions;

impl NamedExtensions for NoExtensions {
    fn resolve(&self, _kind: ExtensionKind, _name: &str) -> ResolvedExtension {
        ResolvedExtension::Unresolved
    }
}

/// A shared bean registry handle: the live source of bean declarations.
pub(crate) type SharedBeanRegistry = Arc<std::sync::Mutex<BeanRegistry>>;

/// The live registry-backed named-extension lookup.
///
/// Holds registry handles, never a snapshot: an entry registered after the
/// context is built is visible to the next admission. The implementation,
/// origin and declaration are read from the one registry entry record, so a
/// name alone never carries a claim.
#[derive(Clone)]
pub struct RegistryExtensions {
    languages: SharedLanguageRegistry,
    beans: SharedBeanRegistry,
    /// Live idempotent repository registry handle cell.
    ///
    /// `Arc<RwLock<..>>` so clones share the cell: a handle swapped by
    /// [`Self::set_idempotent_repositories`] after construction is observed by
    /// every clone (live handles, never a snapshot).
    idempotent: Arc<std::sync::RwLock<crate::SharedIdempotentRegistry>>,
}

impl std::fmt::Debug for RegistryExtensions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The registries are live handles, not a snapshot; printing their
        // contents would hold both locks and could not be ordered stably.
        f.debug_struct("RegistryExtensions").finish_non_exhaustive()
    }
}

impl RegistryExtensions {
    /// Build a lookup over the given language and bean registry handles.
    #[must_use]
    pub fn new(languages: SharedLanguageRegistry, beans: SharedBeanRegistry) -> Self {
        Self {
            languages,
            beans,
            idempotent: Arc::new(std::sync::RwLock::new(Arc::new(
                crate::IdempotentRegistry::new(),
            ))),
        }
    }

    /// Install the shared idempotent repository registry handle.
    ///
    /// Swaps the cell contents under the write lock; a poisoned lock is
    /// ignored (fail closed on read, never panic).
    pub(crate) fn set_idempotent_repositories(
        &self,
        repositories: crate::SharedIdempotentRegistry,
    ) {
        if let Ok(mut cell) = self.idempotent.write() {
            *cell = repositories;
        }
    }
}

impl NamedExtensions for RegistryExtensions {
    fn resolve(&self, kind: ExtensionKind, name: &str) -> ResolvedExtension {
        match kind {
            ExtensionKind::IdempotentRepository => {
                let Ok(cell) = self.idempotent.read() else {
                    // An unreadable handle is not a resolvable name: fail closed.
                    return ResolvedExtension::Unresolved;
                };
                resolve_idempotent_entry(&cell, name)
            }
            ExtensionKind::Bean | ExtensionKind::Language => {
                resolve_named_extension(&self.languages, &self.beans, kind, name)
            }
        }
    }
}

/// Resolve a named extension point through the live registries.
///
/// The single implementation both [`NamedExtensions`] lookups delegate to for
/// bean and language kinds, so those rules exist once. Idempotent repositories
/// resolve through [`resolve_idempotent_entry`]; this function returns
/// [`ResolvedExtension::Unresolved`] for them defensively because it holds no
/// repository registry.
pub(crate) fn resolve_named_extension(
    languages: &SharedLanguageRegistry,
    beans: &SharedBeanRegistry,
    kind: ExtensionKind,
    name: &str,
) -> ResolvedExtension {
    match kind {
        ExtensionKind::Bean => resolve_bean_extension(beans, name),
        ExtensionKind::Language => resolve_language_extension(languages, name),
        ExtensionKind::IdempotentRepository => ResolvedExtension::Unresolved,
    }
}

/// Resolve an idempotent repository name through the live registry entry.
///
/// A registered entry carries the declaration recorded with it; an absent
/// name is unresolved. The name alone never carries a claim.
pub(crate) fn resolve_idempotent_entry(
    repositories: &crate::SharedIdempotentRegistry,
    name: &str,
) -> ResolvedExtension {
    if repositories.get(name).is_none() {
        return ResolvedExtension::Unresolved;
    }
    ResolvedExtension::Registered(repositories.declared_requirements(name))
}

/// Resolve a bean name through the live registry entry.
///
/// A registered bean carries the declaration recorded with it; an absent name
/// is unresolved. The name alone never carries a claim.
fn resolve_bean_extension(beans: &SharedBeanRegistry, name: &str) -> ResolvedExtension {
    let Ok(registry) = beans.lock() else {
        // An unreadable registry is not a resolvable name: fail closed.
        return ResolvedExtension::Unresolved;
    };
    if registry.get(name).is_none() {
        return ResolvedExtension::Unresolved;
    }
    ResolvedExtension::Registered(registry.declared_requirements(name))
}

/// Resolve a language name through the live registry entry.
///
/// An engine-origin entry keeps the engine's classification; a registered
/// entry carries its own declaration; an absent name is unresolved.
pub(crate) fn resolve_language_extension(
    languages: &SharedLanguageRegistry,
    name: &str,
) -> ResolvedExtension {
    let Ok(registry) = languages.lock() else {
        // An unreadable registry is not a resolvable name: fail closed.
        return ResolvedExtension::Unresolved;
    };
    let Some(entry) = registry.get(name) else {
        return ResolvedExtension::Unresolved;
    };
    match entry.origin() {
        LanguageOrigin::Engine(kind) => match engine_language(kind) {
            Some(language) => ResolvedExtension::EngineBuiltIn(language),
            // A future engine kind this build does not classify: fail closed
            // as an unknown registered entry.
            None => ResolvedExtension::Registered(HostRequirements::Unknown),
        },
        LanguageOrigin::Registered => ResolvedExtension::Registered(entry.declaration().clone()),
    }
}

/// Translate the processor-owned engine identity into the admission vocabulary.
fn engine_language(kind: EngineLanguageKind) -> Option<EngineLanguage> {
    match kind {
        EngineLanguageKind::Simple => Some(EngineLanguage::Simple),
        EngineLanguageKind::JsonPath => Some(EngineLanguage::JsonPath),
        EngineLanguageKind::XPath => Some(EngineLanguage::XPath),
        EngineLanguageKind::Rhai => Some(EngineLanguage::Rhai),
        EngineLanguageKind::JavaScript => Some(EngineLanguage::JavaScript),
        EngineLanguageKind::MiniJinja => Some(EngineLanguage::MiniJinja),
        _ => None,
    }
}

/// What the host that will run the routes provides.
#[derive(Debug, Clone)]
pub struct HostProfile {
    name: String,
    inner: ProfileInner,
}

/// The crate-private shape of a profile: open-world or allowlist.
#[derive(Debug, Clone)]
pub(crate) enum ProfileInner {
    /// Everything is available unless removed (native hosts).
    Native,
    /// Only what is listed is available (restricted hosts).
    Restricted {
        provided: BTreeSet<HostCapability>,
        absent: BTreeMap<HostCapability, (Unavailability, String)>,
        accept_unclassified: bool,
        consumer_schemes: Option<BTreeSet<String>>,
        component_schemes: Option<BTreeSet<String>>,
    },
}

impl HostProfile {
    /// The open-world default: every host capability available, code nobody
    /// classified accepted, endpoint schemes left to the registry.
    ///
    /// Validation against this profile never rejects, and it exposes no
    /// mutator that could change that.
    #[must_use]
    pub fn native() -> Self {
        Self {
            name: "native".to_string(),
            inner: ProfileInner::Native,
        }
    }

    /// A restricted host: no host capability available, no endpoint scheme
    /// allowed, code nobody classified rejected.
    ///
    /// Returns the construction chain; convert it into a [`HostProfile`] with
    /// `HostProfile::from` (or `Into`) once the host has listed what it
    /// provides.
    #[must_use]
    pub fn restricted(name: impl Into<String>) -> RestrictedProfile {
        RestrictedProfile {
            name: name.into(),
            provided: BTreeSet::new(),
            absent: BTreeMap::new(),
            accept_unclassified: false,
            consumer_schemes: Some(BTreeSet::new()),
            component_schemes: Some(BTreeSet::new()),
        }
    }

    /// The profile name diagnostics use.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether `capability` is available, and if not, whose limit it is and
    /// the reason this profile states.
    pub fn availability(&self, capability: HostCapability) -> Result<(), (Unavailability, String)> {
        match &self.inner {
            ProfileInner::Native => Ok(()),
            ProfileInner::Restricted {
                provided, absent, ..
            } => {
                if provided.contains(&capability) {
                    Ok(())
                } else {
                    Err(absent.get(&capability).cloned().unwrap_or_else(|| {
                        (
                            Unavailability::NotConfigured,
                            "not provided by this profile".to_string(),
                        )
                    }))
                }
            }
        }
    }

    /// Whether code nobody classified is accepted.
    ///
    /// A host that accepts it takes responsibility for it. Off in a restricted
    /// profile until the host says otherwise; accepting it waives only unknown
    /// requirements, never a known unmet host capability.
    #[must_use]
    pub(crate) fn accepts_unclassified(&self) -> bool {
        match &self.inner {
            ProfileInner::Native => true,
            ProfileInner::Restricted {
                accept_unclassified,
                ..
            } => *accept_unclassified,
        }
    }

    /// Whether a consumer (the route's `from` endpoint) with this scheme is
    /// allowed.
    ///
    /// The native profile leaves endpoint resolution to the registry; a
    /// restricted profile allows only the consumer schemes its host listed.
    #[must_use]
    pub fn allows_consumer_scheme(&self, scheme: &str) -> bool {
        self.configured_consumer_schemes()
            .is_none_or(|allowed| allowed.contains(scheme))
    }

    /// Whether a producer endpoint with this scheme is allowed.
    ///
    /// Kept separate from [`Self::allows_consumer_scheme`]: serving an ingress
    /// does not also allow the same scheme as an egress.
    #[must_use]
    pub fn allows_component_scheme(&self, scheme: &str) -> bool {
        self.configured_component_schemes()
            .is_none_or(|allowed| allowed.contains(scheme))
    }

    /// The consumer schemes this profile is limited to, or `None` when it
    /// leaves endpoint resolution to the registry.
    fn configured_consumer_schemes(&self) -> Option<&BTreeSet<String>> {
        match &self.inner {
            ProfileInner::Native => None,
            ProfileInner::Restricted {
                consumer_schemes, ..
            } => consumer_schemes.as_ref(),
        }
    }

    /// The producer schemes this profile is limited to, or `None` when it
    /// leaves endpoint resolution to the registry.
    fn configured_component_schemes(&self) -> Option<&BTreeSet<String>> {
        match &self.inner {
            ProfileInner::Native => None,
            ProfileInner::Restricted {
                component_schemes, ..
            } => component_schemes.as_ref(),
        }
    }
}

impl Default for HostProfile {
    fn default() -> Self {
        Self::native()
    }
}

/// A restricted host under construction.
///
/// Only this type carries the restricting mutators, so a native [`HostProfile`]
/// cannot be restricted after the fact. Convert it with
/// `HostProfile::from(restricted)`.
#[derive(Debug, Clone)]
pub struct RestrictedProfile {
    name: String,
    provided: BTreeSet<HostCapability>,
    absent: BTreeMap<HostCapability, (Unavailability, String)>,
    accept_unclassified: bool,
    consumer_schemes: Option<BTreeSet<String>>,
    component_schemes: Option<BTreeSet<String>>,
}

impl RestrictedProfile {
    /// Make a host capability available.
    #[must_use]
    pub fn provides(mut self, capability: HostCapability) -> Self {
        self.provided.insert(capability);
        self.absent.remove(&capability);
        self
    }

    /// Make a host capability unavailable, recording whose limit it is and the
    /// reason a diagnostic will show.
    ///
    /// A restricted profile already provides nothing, so this only attaches
    /// the reason.
    #[must_use]
    pub fn without(
        mut self,
        capability: HostCapability,
        kind: Unavailability,
        reason: impl Into<String>,
    ) -> Self {
        self.provided.remove(&capability);
        self.absent.insert(capability, (kind, reason.into()));
        self
    }

    /// Accept per-instance state, and nothing more: shared and durable state
    /// stay unavailable until the host provides them explicitly.
    #[must_use]
    pub fn accepting_instance_state(self) -> Self {
        self.provides(HostCapability::InstanceLocalState)
    }

    /// Accept code nobody classified. Off until this is called.
    #[must_use]
    pub fn accepting_unclassified(mut self) -> Self {
        self.accept_unclassified = true;
        self
    }

    /// Allow these consumer (`from`) endpoint schemes, replacing the list.
    #[must_use]
    pub fn with_consumer_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.consumer_schemes = Some(schemes.into_iter().map(Into::into).collect());
        self
    }

    /// Allow these producer endpoint schemes, replacing the list.
    #[must_use]
    pub fn with_component_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.component_schemes = Some(schemes.into_iter().map(Into::into).collect());
        self
    }
}

impl From<RestrictedProfile> for HostProfile {
    fn from(profile: RestrictedProfile) -> Self {
        Self {
            name: profile.name,
            inner: ProfileInner::Restricted {
                provided: profile.provided,
                absent: profile.absent,
                accept_unclassified: profile.accept_unclassified,
                consumer_schemes: profile.consumer_schemes,
                component_schemes: profile.component_schemes,
            },
        }
    }
}

// ───────────────────────────── the collector ─────────────────────────────

/// What one place in a route needs from the host that runs it.
#[derive(Debug, Clone)]
pub struct Need {
    /// Where the need sits, as a path from the route root (`steps[0].to`).
    pub location: String,
    /// What is needed there.
    pub kind: NeedKind,
    /// What the location does, for diagnostics.
    pub needed_for: &'static str,
}

/// The kind of need at a [`Need`] location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeedKind {
    /// A host capability the code at this location needs.
    Capability(HostCapability),
    /// A producer endpoint scheme that must be registered.
    Component(String),
    /// A consumer endpoint scheme that must be registered.
    Consumer(String),
    /// Code nobody classified; a restricted host rejects it.
    Unclassified(String),
    /// A named extension point, resolved through a [`NamedExtensions`] lookup.
    Named {
        /// Whether the name is a bean or a language.
        kind: ExtensionKind,
        /// The name the route uses.
        name: String,
        /// The expression text for named languages, so engine rules can see
        /// the actual call rather than a substring.
        source: Option<String>,
    },
}

/// Whether a splitter aggregation strategy carries code nobody classified.
///
/// `AggregationStrategy` is `#[non_exhaustive]`: an unknown strategy may carry
/// a closure, so only the fixed built-in set is classified and everything
/// else fails closed.
fn aggregation_is_unclassified(strategy: &camel_api::AggregationStrategy) -> bool {
    !matches!(
        strategy,
        camel_api::AggregationStrategy::LastWins
            | camel_api::AggregationStrategy::CollectAll
            | camel_api::AggregationStrategy::Original
    )
}

struct Collect {
    needs: Vec<Need>,
}

impl Collect {
    fn cap(
        &mut self,
        location: &str,
        step: &str,
        capability: HostCapability,
        needed_for: &'static str,
    ) {
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Capability(capability),
            needed_for,
        });
    }

    fn unclassified(&mut self, location: &str, step: &str, what: &str, needed_for: &'static str) {
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Unclassified(what.to_string()),
            needed_for,
        });
    }

    fn named(
        &mut self,
        location: &str,
        step: &str,
        kind: ExtensionKind,
        name: &str,
        source: Option<String>,
    ) {
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Named {
                kind,
                name: name.to_string(),
                source,
            },
            needed_for: "named extension",
        });
    }

    fn declared(
        &mut self,
        location: &str,
        step: &str,
        requirements: &HostRequirements,
        what: &str,
        needed_for: &'static str,
    ) {
        match requirements {
            HostRequirements::Declared(capabilities) => {
                for capability in capabilities {
                    self.cap(location, step, *capability, needed_for);
                }
            }
            // `HostRequirements` is `#[non_exhaustive]`: a shape added later
            // is unknown here until the collector learns to inspect it.
            _ => self.unclassified(location, step, what, needed_for),
        }
    }

    fn uri(&mut self, location: &str, step: &str, uri: &str, needed_for: &'static str) {
        let scheme = uri.split([':', '?']).next().unwrap_or_default();
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Component(scheme.to_string()),
            needed_for,
        });
    }

    fn consumer(&mut self, uri: &str) {
        let scheme = uri.split([':', '?']).next().unwrap_or_default();
        self.needs.push(Need {
            location: "from".to_string(),
            kind: NeedKind::Consumer(scheme.to_string()),
            needed_for: "route consumer",
        });
    }

    fn consumer_need(&mut self, location: &str, step: &str, uri: &str, needed_for: &'static str) {
        let scheme = uri.split([':', '?']).next().unwrap_or_default();
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Consumer(scheme.to_string()),
            needed_for,
        });
    }

    /// Record a named language need for every language name, built-in or not.
    ///
    /// The collector does not decide whether a name is an engine built-in or
    /// a registered extension: that resolution (and what it needs) belongs to
    /// the checker, which holds the [`NamedExtensions`] lookup.
    fn expression(&mut self, location: &str, step: &str, expression: &LanguageExpressionDef) {
        self.named(
            location,
            step,
            ExtensionKind::Language,
            &expression.language,
            Some(expression.source.clone()),
        );
    }

    fn value(&mut self, location: &str, step: &str, value: &ValueSourceDef) {
        if let ValueSourceDef::Expression(expression) = value {
            self.expression(location, step, expression);
        }
    }

    /// Walk a throw `data` document the way its compiler does.
    ///
    /// `compile_throw_data` compiles every string leaf as a `simple` template
    /// (only non-string JSON nodes are constants), so each leaf is a named
    /// language need carrying its own text.
    fn throw_data(&mut self, location: &str, document: &serde_json::Value) {
        match document {
            serde_json::Value::String(source) => {
                self.needs.push(Need {
                    location: location.to_string(),
                    kind: NeedKind::Named {
                        kind: ExtensionKind::Language,
                        name: "simple".to_string(),
                        source: Some(source.clone()),
                    },
                    needed_for: "throw data template",
                });
            }
            serde_json::Value::Object(fields) => {
                for (key, value) in fields {
                    self.throw_data(&format!("{location}.{key}"), value);
                }
            }
            serde_json::Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    self.throw_data(&format!("{location}[{i}]"), item);
                }
            }
            // Numbers, booleans and null are constants: no expression.
            _ => {}
        }
    }

    fn error_handler(&mut self, handler: &ErrorHandlerConfig, location: &str) {
        if let Some(uri) = &handler.dlc_uri {
            self.uri(location, "dead_letter_channel", uri, "dead letter channel");
        }
        for (i, policy) in handler.policies.iter().enumerate() {
            let at = format!("{location}.policies[{i}]");
            if policy.retry.is_some() {
                self.cap(
                    &at,
                    "retry",
                    HostCapability::AsyncSleep,
                    "redelivery backoff",
                );
            }
            if let Some(uri) = &policy.handled_by {
                self.uri(&at, "handled_by", uri, "exception handler endpoint");
            }
        }
    }

    fn steps(&mut self, steps: &[BuilderStep], location: &str) {
        for (i, step) in steps.iter().enumerate() {
            self.step(step, &format!("{location}[{i}]"));
        }
    }

    /// The normative step table (SPEC R3), exhaustively matched over every
    /// [`BuilderStep`] variant.
    ///
    /// The match deliberately has no catch-all arm: adding a [`BuilderStep`]
    /// variant must fail compilation here until it is classified.
    fn step(&mut self, step: &BuilderStep, at: &str) {
        match step {
            // ── No host requirement ──
            BuilderStep::Stop
            | BuilderStep::Log { .. }
            | BuilderStep::DeclarativeRemoveHeader { .. }
            | BuilderStep::Metric { .. } => {}

            // ── Message expressions: the language decides ──
            BuilderStep::DeclarativeLog { message, .. } => self.value(at, "log", message),
            BuilderStep::DeclarativeThrow { message, data, .. } => {
                if let Some(message) = message {
                    self.value(at, "throw", message);
                }
                if let Some(data) = data {
                    self.throw_data(&format!("{at}.throw.data"), data);
                }
            }
            BuilderStep::DeclarativeSetHeader { value, .. }
            | BuilderStep::DeclarativeSetHeaderIfAbsent { value, .. }
            | BuilderStep::DeclarativeSetBody { value }
            | BuilderStep::DeclarativeSetProperty {
                value_source: value,
                ..
            } => self.value(at, "set", value),

            // ── Per-instance counters ──
            BuilderStep::Sampling { .. } => self.cap(
                at,
                "sampling",
                HostCapability::InstanceLocalState,
                "sample counter",
            ),

            // ── Pre-built processors ──
            BuilderStep::Processor(_) => self.unclassified(
                at,
                "processor",
                "pre-built processor",
                "pre-built processor",
            ),
            BuilderStep::Classified(processor) => self.declared(
                at,
                "processor",
                processor.requirements(),
                "pre-built processor",
                "classified processor",
            ),
            BuilderStep::LayeredTo { uri, .. } => {
                self.unclassified(at, "layered_to", "layer factory", "layer factory");
                self.uri(at, "layered_to", uri, "send");
            }
            BuilderStep::Layered { steps, .. } => {
                self.unclassified(at, "layered", "layer factory", "layer factory");
                self.steps(steps, &format!("{at}.layered.steps"));
            }

            // ── Endpoints ──
            BuilderStep::To(uri) => self.uri(at, "to", uri, "send"),
            BuilderStep::WireTap { uri } => {
                self.cap(
                    at,
                    "wire_tap",
                    HostCapability::DetachedTasks,
                    "detached tap",
                );
                self.cap(
                    at,
                    "wire_tap",
                    HostCapability::AsyncSleep,
                    "shutdown drain grace timeout",
                );
                self.uri(at, "wire_tap", uri, "tap target");
            }
            // The main loop discards `timeout_ms`, so enrich claims no timer;
            // its strategy comes from the fixed engine built-in set.
            BuilderStep::Enrich { uri, .. } => self.uri(at, "enrich", uri, "enrich resource"),
            BuilderStep::PollEnrich { uri, .. } => {
                self.consumer_need(at, "poll_enrich", uri, "poll consumer");
                self.cap(
                    at,
                    "poll_enrich",
                    HostCapability::AsyncSleep,
                    "poll timeout",
                );
            }

            // ── Dynamic dispatch: the target is computed per exchange ──
            BuilderStep::DynamicRouter { .. } => {
                self.cap(
                    at,
                    "dynamic_router",
                    HostCapability::DynamicDispatch,
                    "run-time target",
                );
                self.cap(
                    at,
                    "dynamic_router",
                    HostCapability::MonotonicClock,
                    "iteration timing",
                );
                self.unclassified(at, "dynamic_router", "target closure", "target expression");
            }
            BuilderStep::DeclarativeDynamicRouter { expression, .. } => {
                self.cap(
                    at,
                    "dynamic_router",
                    HostCapability::DynamicDispatch,
                    "run-time target",
                );
                self.cap(
                    at,
                    "dynamic_router",
                    HostCapability::MonotonicClock,
                    "iteration timing",
                );
                self.expression(at, "dynamic_router", expression);
            }
            BuilderStep::RoutingSlip { .. } => {
                self.cap(
                    at,
                    "routing_slip",
                    HostCapability::DynamicDispatch,
                    "run-time target",
                );
                self.unclassified(at, "routing_slip", "target closure", "target expression");
            }
            BuilderStep::DeclarativeRoutingSlip { expression, .. } => {
                self.cap(
                    at,
                    "routing_slip",
                    HostCapability::DynamicDispatch,
                    "run-time target",
                );
                self.expression(at, "routing_slip", expression);
            }
            BuilderStep::RecipientList { config } => {
                self.cap(
                    at,
                    "recipient_list",
                    HostCapability::DynamicDispatch,
                    "run-time targets",
                );
                self.unclassified(
                    at,
                    "recipient_list",
                    "target closure",
                    "recipient expression",
                );
                if config.parallel {
                    self.cap(
                        at,
                        "recipient_list",
                        HostCapability::ParallelBranches,
                        "parallel",
                    );
                }
                // `MulticastStrategy` is `#[non_exhaustive]`: an unknown
                // strategy may carry a closure, so it is treated like
                // `Custom` (fail closed).
                if !matches!(
                    config.strategy,
                    camel_api::MulticastStrategy::LastWins
                        | camel_api::MulticastStrategy::CollectAll
                        | camel_api::MulticastStrategy::Original
                ) {
                    self.unclassified(at, "recipient_list", "aggregation closure", "aggregation");
                }
            }
            BuilderStep::DeclarativeRecipientList {
                expression,
                parallel,
                ..
            } => {
                // The declarative `aggregation` field is a name that
                // `step_compilers/routing.rs` ignores today, so only the
                // programmatic `MulticastStrategy::Custom` form has an
                // aggregation closure to classify.
                self.cap(
                    at,
                    "recipient_list",
                    HostCapability::DynamicDispatch,
                    "run-time targets",
                );
                self.expression(at, "recipient_list", expression);
                if *parallel {
                    self.cap(
                        at,
                        "recipient_list",
                        HostCapability::ParallelBranches,
                        "parallel",
                    );
                }
            }

            // ── Time ──
            BuilderStep::Delay { .. } => {
                self.cap(at, "delay", HostCapability::AsyncSleep, "delay");
            }
            BuilderStep::Throttle { config, steps } => {
                self.cap(
                    at,
                    "throttle",
                    HostCapability::MonotonicClock,
                    "token refill",
                );
                match config.strategy {
                    camel_api::ThrottleStrategy::Delay => {
                        self.cap(at, "throttle", HostCapability::AsyncSleep, "delay strategy");
                    }
                    camel_api::ThrottleStrategy::Reject | camel_api::ThrottleStrategy::Drop => {}
                    // `ThrottleStrategy` is `#[non_exhaustive]`: an unknown
                    // strategy may wait for capacity, and this walk cannot
                    // classify it.
                    _ => self.unclassified(
                        at,
                        "throttle",
                        "unknown throttle strategy",
                        "throttle strategy",
                    ),
                }
                self.cap(
                    at,
                    "throttle",
                    HostCapability::InstanceLocalState,
                    "token bucket (a rate limit per instance, not per deployment)",
                );
                self.steps(steps, &format!("{at}.throttle.steps"));
            }
            BuilderStep::LoadBalance { config, steps } => {
                if !matches!(config.strategy, camel_api::LoadBalanceStrategy::Random) {
                    self.cap(
                        at,
                        "load_balance",
                        HostCapability::InstanceLocalState,
                        "rotation counter",
                    );
                }
                self.steps(steps, &format!("{at}.load_balance.steps"));
            }

            // ── Parallel fan-out ──
            // The programmatic split expression is a closure, so it is only
            // classified when the code that built the `SplitterConfig`
            // vouched for the expression it holds now. A built-in splitter
            // (`body_lines`, `body_json_array`) does; anything else reports
            // unknown and stays unclassified here.
            BuilderStep::Split { config, steps } => {
                self.declared(
                    at,
                    "split",
                    config.expression_requirements(),
                    "split expression closure",
                    "split expression",
                );
                if aggregation_is_unclassified(&config.aggregation) {
                    self.unclassified(at, "split", "aggregation closure", "aggregation");
                }
                if config.parallel {
                    self.cap(at, "split", HostCapability::ParallelBranches, "parallel");
                }
                self.steps(steps, &format!("{at}.split.steps"));
            }
            BuilderStep::DeclarativeSplit {
                expression,
                aggregation,
                parallel,
                steps,
                ..
            } => {
                self.expression(at, "split", expression);
                if aggregation_is_unclassified(aggregation) {
                    self.unclassified(at, "split", "aggregation closure", "aggregation");
                }
                if *parallel {
                    self.cap(at, "split", HostCapability::ParallelBranches, "parallel");
                }
                self.steps(steps, &format!("{at}.split.steps"));
            }
            BuilderStep::DeclarativeStreamSplit {
                stream_config,
                aggregation,
                steps,
                ..
            } => {
                match stream_config.format {
                    camel_api::StreamSplitFormat::Zip
                    | camel_api::StreamSplitFormat::Tar
                    | camel_api::StreamSplitFormat::TarGz => {
                        self.cap(
                            at,
                            "stream_split",
                            HostCapability::BlockingExecution,
                            "archive decoding on a blocking worker",
                        );
                    }
                    camel_api::StreamSplitFormat::Auto
                    | camel_api::StreamSplitFormat::Ndjson
                    | camel_api::StreamSplitFormat::Lines
                    | camel_api::StreamSplitFormat::Chunks
                    | camel_api::StreamSplitFormat::Mime => {}
                    // `StreamSplitFormat` is `#[non_exhaustive]`: an unknown
                    // format may need a blocking archive decoder.
                    _ => self.unclassified(
                        at,
                        "stream_split",
                        "unknown stream format",
                        "stream format",
                    ),
                }
                if aggregation_is_unclassified(aggregation) {
                    self.unclassified(at, "stream_split", "aggregation closure", "aggregation");
                }
                self.steps(steps, &format!("{at}.stream_split.steps"));
            }
            BuilderStep::StreamSplit {
                aggregation, steps, ..
            } => {
                self.unclassified(
                    at,
                    "stream_split",
                    "split expression closure",
                    "split expression",
                );
                if aggregation_is_unclassified(aggregation) {
                    self.unclassified(at, "stream_split", "aggregation closure", "aggregation");
                }
                self.steps(steps, &format!("{at}.stream_split.steps"));
            }
            BuilderStep::Multicast { steps, config } => {
                if config.parallel {
                    self.cap(
                        at,
                        "multicast",
                        HostCapability::ParallelBranches,
                        "parallel",
                    );
                }
                if config.timeout.is_some() {
                    self.cap(
                        at,
                        "multicast",
                        HostCapability::AsyncSleep,
                        "branch timeout",
                    );
                }
                // Fail closed for `#[non_exhaustive]`: an unknown strategy
                // may carry a closure.
                if !matches!(
                    config.aggregation,
                    camel_api::MulticastStrategy::LastWins
                        | camel_api::MulticastStrategy::CollectAll
                        | camel_api::MulticastStrategy::Original
                ) {
                    self.unclassified(at, "multicast", "aggregation closure", "aggregation");
                }
                self.steps(steps, &format!("{at}.multicast.steps"));
            }

            // ── Stateful across exchanges ──
            BuilderStep::Aggregate { config } => {
                self.cap(
                    at,
                    "aggregate",
                    HostCapability::BackgroundTasks,
                    "completion timers and queue sampling",
                );
                self.cap(
                    at,
                    "aggregate",
                    HostCapability::MonotonicClock,
                    "bucket age",
                );
                self.cap(at, "aggregate", HostCapability::SharedState, "buckets");
                self.cap(
                    at,
                    "aggregate",
                    HostCapability::AsyncSleep,
                    "timeout task sleep / shutdown handoff timeout",
                );

                // `CompletionCondition` is `#[non_exhaustive]`: a condition
                // outside the fixed built-in set may carry a closure, so it
                // fails closed.
                let closure_completion = |condition: &CompletionCondition| {
                    !matches!(
                        condition,
                        CompletionCondition::Size(_)
                            | CompletionCondition::PredicateExpr { .. }
                            | CompletionCondition::Timeout(_)
                    )
                };
                let has_closure = match &config.completion {
                    CompletionMode::Single(condition) => closure_completion(condition),
                    CompletionMode::Any(conditions) => conditions.iter().any(closure_completion),
                    // `CompletionMode` is `#[non_exhaustive]`: an unknown
                    // completion shape is not understood, so it stays
                    // unclassified.
                    _ => true,
                };

                let mut conditions: Vec<&CompletionCondition> = Vec::new();
                match &config.completion {
                    CompletionMode::Single(condition) => conditions.push(condition),
                    CompletionMode::Any(list) => conditions.extend(list.iter()),
                    _ => {}
                }

                // Language-backed correlation and completion predicates are
                // evaluated through the language registry like any other
                // expression.
                if let CorrelationStrategy::Expression { expr, language } = &config.correlation {
                    let expression = LanguageExpressionDef {
                        language: language.clone(),
                        source: expr.clone(),
                    };
                    self.expression(at, "aggregate", &expression);
                }
                for condition in conditions {
                    if let CompletionCondition::PredicateExpr { expr, language } = condition {
                        let expression = LanguageExpressionDef {
                            language: language.clone(),
                            source: expr.clone(),
                        };
                        self.expression(at, "aggregate", &expression);
                    }
                }

                // The correlation strategy and the bucket aggregation are
                // `#[non_exhaustive]`: everything outside their fixed
                // built-in sets may carry a closure and fails closed.
                if has_closure
                    || !matches!(
                        config.correlation,
                        CorrelationStrategy::HeaderName(_) | CorrelationStrategy::Expression { .. }
                    )
                    || !matches!(
                        config.strategy,
                        camel_api::aggregator::AggregationStrategy::CollectAll
                    )
                {
                    self.unclassified(
                        at,
                        "aggregate",
                        "completion, correlation or strategy closure",
                        "aggregation closures",
                    );
                }
            }
            BuilderStep::Resequence { .. } => {
                self.cap(
                    at,
                    "resequence",
                    HostCapability::BackgroundTasks,
                    "driver and gap timers",
                );
                self.cap(
                    at,
                    "resequence",
                    HostCapability::SharedState,
                    "ordering buffer",
                );
                self.cap(
                    at,
                    "resequence",
                    HostCapability::MonotonicClock,
                    "InOut warning rate limit",
                );
            }
            BuilderStep::IdempotentConsumer {
                repository,
                expression,
                steps,
                eager,
                ..
            } => {
                if *eager {
                    self.cap(
                        at,
                        "idempotent_consumer",
                        HostCapability::MonotonicClock,
                        "abandoned-token takeover deadlines",
                    );
                }
                self.named(
                    at,
                    "idempotent_consumer",
                    ExtensionKind::IdempotentRepository,
                    repository,
                    None,
                );
                self.expression(at, "idempotent_consumer", expression);
                self.steps(steps, &format!("{at}.idempotent_consumer.steps"));
            }
            BuilderStep::ClaimCheck { key, .. } => {
                self.expression(at, "claim_check", key);
                self.cap(
                    at,
                    "claim_check",
                    HostCapability::SharedState,
                    "claim repository",
                );
            }
            BuilderStep::Cache { key, on_miss, .. } => {
                self.expression(at, "cache", key);
                self.cap(at, "cache", HostCapability::SharedState, "cache repository");
                self.cap(at, "cache", HostCapability::WallClock, "entry expiry");
                self.steps(on_miss, &format!("{at}.cache.on_miss"));
            }
            BuilderStep::CachePeekStale { key, .. } => {
                self.expression(at, "cache", key);
                self.cap(at, "cache", HostCapability::SharedState, "cache repository");
                self.cap(
                    at,
                    "cache",
                    HostCapability::WallClock,
                    "stale-while-revalidate expiry check",
                );
            }
            BuilderStep::CacheInvalidate {
                key, key_prefix, ..
            } => {
                for expression in [key, key_prefix].into_iter().flatten() {
                    self.expression(at, "cache", expression);
                }
                self.cap(at, "cache", HostCapability::SharedState, "cache repository");
            }
            BuilderStep::CacheClear { .. } | BuilderStep::CacheStats { .. } => {
                self.cap(at, "cache", HostCapability::SharedState, "cache repository");
            }
            BuilderStep::Transacted { steps, .. } => {
                self.cap(
                    at,
                    "transacted",
                    HostCapability::Transactions,
                    "interactive transaction",
                );
                self.cap(
                    at,
                    "transacted",
                    HostCapability::MonotonicClock,
                    "block/open deadline clock",
                );
                self.cap(
                    at,
                    "transacted",
                    HostCapability::AsyncSleep,
                    "block/open deadline sleep",
                );
                self.steps(steps, &format!("{at}.transacted.steps"));
            }

            // ── Out of process, beans, scripts ──
            BuilderStep::DeclarativeFunction { .. } => {
                self.cap(
                    at,
                    "function",
                    HostCapability::OutOfProcess,
                    "function invoker",
                );
            }
            BuilderStep::Bean { name, .. } => {
                self.named(at, "bean", ExtensionKind::Bean, name, None);
            }
            BuilderStep::Script { language, script } => {
                let expression = LanguageExpressionDef {
                    language: language.clone(),
                    source: script.clone(),
                };
                self.expression(at, "script", &expression);
            }
            BuilderStep::DeclarativeScript { expression } => {
                self.expression(at, "script", expression);
            }
            BuilderStep::Validate { predicate } => self.expression(at, "validate", predicate),
            BuilderStep::Sort { expression, .. } => self.expression(at, "sort", expression),

            // ── Composition: check expressions, recurse ──
            BuilderStep::DeclarativeFilter { predicate, steps } => {
                self.expression(at, "filter", predicate);
                self.steps(steps, &format!("{at}.filter.steps"));
            }
            BuilderStep::Filter { steps, .. } => {
                self.unclassified(at, "filter", "predicate closure", "filter predicate");
                self.steps(steps, &format!("{at}.filter.steps"));
            }
            BuilderStep::DeclarativeChoice { whens, otherwise } => {
                for (i, when) in whens.iter().enumerate() {
                    self.expression(at, &format!("choice.when[{i}]"), &when.predicate);
                    self.steps(&when.steps, &format!("{at}.choice.when[{i}].steps"));
                }
                if let Some(steps) = otherwise {
                    self.steps(steps, &format!("{at}.choice.otherwise"));
                }
            }
            BuilderStep::Choice { whens, otherwise } => {
                for (i, when) in whens.iter().enumerate() {
                    self.unclassified(
                        at,
                        &format!("choice.when[{i}]"),
                        "predicate closure",
                        "when predicate",
                    );
                    self.steps(&when.steps, &format!("{at}.choice.when[{i}].steps"));
                }
                if let Some(steps) = otherwise {
                    self.steps(steps, &format!("{at}.choice.otherwise"));
                }
            }
            BuilderStep::Loop { config, steps } => {
                match config.mode {
                    LoopMode::Count(_) => {}
                    LoopMode::While(_) => {
                        self.unclassified(at, "loop", "while-predicate closure", "loop predicate");
                    }
                    // `LoopMode` is `#[non_exhaustive]`: an unknown mode may
                    // carry a runtime predicate.
                    _ => self.unclassified(at, "loop", "while-predicate closure", "loop predicate"),
                }
                self.steps(steps, &format!("{at}.loop.steps"));
            }
            BuilderStep::DeclarativeLoop {
                while_predicate,
                steps,
                ..
            } => {
                if let Some(predicate) = while_predicate {
                    self.expression(at, "loop", predicate);
                }
                self.steps(steps, &format!("{at}.loop.steps"));
            }
            BuilderStep::DeclarativeDoTry {
                try_steps,
                catch,
                finally,
            } => {
                self.steps(try_steps, &format!("{at}.do_try.try"));
                for (i, clause) in catch.iter().enumerate() {
                    if let Some(when) = &clause.when {
                        self.expression(at, &format!("do_try.catch[{i}].when"), when);
                    }
                    if let Some(on_when) = &clause.on_when {
                        self.expression(at, &format!("do_try.catch[{i}].on_when"), on_when);
                    }
                    self.steps(&clause.steps, &format!("{at}.do_try.catch[{i}].steps"));
                }
                if let Some(finally) = finally {
                    if let Some(on_when) = &finally.on_when {
                        self.expression(at, "do_try.finally.on_when", on_when);
                    }
                    self.steps(&finally.steps, &format!("{at}.do_try.finally"));
                }
            }
            BuilderStep::DoTry {
                try_steps,
                catches,
                finally,
            } => {
                self.steps(try_steps, &format!("{at}.do_try.try"));
                for (i, clause) in catches.iter().enumerate() {
                    if matches!(clause.matcher, camel_processor::CatchMatcher::Predicate(_))
                        || clause.on_when.is_some()
                    {
                        self.unclassified(
                            at,
                            &format!("do_try.catch[{i}]"),
                            "catch predicate closure",
                            "catch predicate",
                        );
                    }
                    self.steps(&clause.steps, &format!("{at}.do_try.catch[{i}].steps"));
                }
                if let Some(finally) = finally {
                    if finally.on_when.is_some() {
                        self.unclassified(
                            at,
                            "do_try.finally",
                            "finally predicate closure",
                            "finally predicate",
                        );
                    }
                    self.steps(&finally.steps, &format!("{at}.do_try.finally"));
                }
            }
        }
    }
}

/// Collect what a route needs from the host that runs it.
///
/// The walk is pure: it inspects the unresolved route plan and returns needs
/// without touching a profile or a registry. Named needs are resolved later
/// by the checker that holds a [`NamedExtensions`] lookup.
#[must_use]
pub fn collect_route(route: &RouteDefinition) -> Vec<Need> {
    let mut collect = Collect { needs: Vec::new() };
    collect.consumer(route.from_uri());
    if let Some(unit_of_work) = route.unit_of_work_config() {
        for uri in [&unit_of_work.on_complete, &unit_of_work.on_failure]
            .into_iter()
            .flatten()
        {
            collect.uri("unit_of_work", "hook", uri, "unit-of-work hook");
        }
    }
    collect.steps(route.steps(), "steps");

    let mut has_extension_points = false;
    if let Some(handler) = route.error_handler_config() {
        collect.error_handler(handler, "error_handler");
        // Any policy is an extension point; a policy's `on_steps` cannot exist
        // without a policy.
        has_extension_points |= !handler.policies.is_empty();
    }
    if let Some(circuit_breaker) = route.circuit_breaker_config() {
        collect.cap(
            "circuit_breaker",
            "circuit_breaker",
            HostCapability::MonotonicClock,
            "open/half-open windows",
        );
        collect.cap(
            "circuit_breaker",
            "circuit_breaker",
            HostCapability::InstanceLocalState,
            "breaker state (per instance)",
        );
        // A fallback is either an opaque pre-resolved processor or the
        // unresolved sidecar pipeline; both make the breaker an extension
        // point, but only the sidecar is a step list to walk.
        has_extension_points |=
            circuit_breaker.fallback.is_some() || !route.circuit_breaker_fallback().is_empty();
        collect.steps(route.circuit_breaker_fallback(), "circuit_breaker.fallback");
    }
    // The security policy runs on every exchange and the authenticator may do
    // I/O; both are code nobody classified unless the route declares it.
    has_extension_points |=
        route.security_policy_config().is_some() || route.security_authenticator().is_some();
    if has_extension_points {
        collect.declared(
            "extensions",
            "extension_points",
            route.extension_requirements(),
            "error-handler matchers and handler processors, a pre-resolved circuit-breaker fallback, or the security policy and authenticator",
            "error-handler, circuit-breaker and security extension points",
        );
    }
    collect.needs
}

// ───────────────────────────── the check ─────────────────────────────

/// Compare collected needs with a host profile.
///
/// Every violation is collected: the check never stops at the first, so one
/// rejection reports the whole route. Named extension points resolve through
/// `ext`, so the same profile can classify the same name differently on two
/// hosts.
fn check(
    route_id: &str,
    needs: &[Need],
    profile: &HostProfile,
    ext: &dyn NamedExtensions,
) -> Result<(), HostCapabilityError> {
    let mut violations: Vec<HostCapabilityViolation> = Vec::new();

    for need in needs {
        match &need.kind {
            NeedKind::Capability(capability) => {
                if let Err((kind, reason)) = profile.availability(*capability) {
                    violations.push(violation(
                        route_id,
                        need,
                        need.needed_for,
                        HostRequirement::Capability(*capability),
                        kind,
                        reason,
                    ));
                }
            }
            NeedKind::Component(scheme) => {
                if let Some(reason) =
                    scheme_rejection(profile.configured_component_schemes(), scheme, "components")
                {
                    violations.push(violation(
                        route_id,
                        need,
                        need.needed_for,
                        HostRequirement::Component(scheme.clone()),
                        Unavailability::NotConfigured,
                        reason,
                    ));
                }
            }
            NeedKind::Consumer(scheme) => {
                if let Some(reason) =
                    scheme_rejection(profile.configured_consumer_schemes(), scheme, "consumers")
                {
                    violations.push(violation(
                        route_id,
                        need,
                        need.needed_for,
                        HostRequirement::Component(scheme.clone()),
                        Unavailability::NotConfigured,
                        reason,
                    ));
                }
            }
            NeedKind::Unclassified(what) => {
                reject_unclassified(&mut violations, route_id, need, profile, what);
            }
            NeedKind::Named { kind, name, source } => match ext.resolve(*kind, name) {
                // An entry declared to need nothing (or some capabilities)
                // uses its own declaration: the spelling grants nothing.
                ResolvedExtension::Registered(requirements) => match requirements {
                    HostRequirements::Declared(capabilities) => {
                        for capability in capabilities {
                            if let Err((kind, reason)) = profile.availability(capability) {
                                violations.push(violation(
                                    route_id,
                                    need,
                                    need.needed_for,
                                    HostRequirement::Capability(capability),
                                    kind,
                                    reason,
                                ));
                            }
                        }
                    }
                    // `HostRequirements` is `#[non_exhaustive]`: a shape added
                    // later is unknown until this check learns to inspect it.
                    _ => reject_unclassified(
                        &mut violations,
                        route_id,
                        need,
                        profile,
                        &format!("{} '{name}'", kind.label()),
                    ),
                },
                ResolvedExtension::Unresolved => reject_unclassified(
                    &mut violations,
                    route_id,
                    need,
                    profile,
                    &format!("{} '{name}'", kind.label()),
                ),
                ResolvedExtension::EngineBuiltIn(language) => {
                    check_engine_language(
                        &mut violations,
                        route_id,
                        need,
                        language,
                        source.as_deref(),
                        profile,
                    );
                }
            },
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(HostCapabilityError {
            profile: profile.name().to_string(),
            violations,
        })
    }
}

/// One violation located at `need`, carrying the given statement.
fn violation(
    route_id: &str,
    need: &Need,
    needed_for: &'static str,
    requirement: HostRequirement,
    kind: Unavailability,
    reason: String,
) -> HostCapabilityViolation {
    HostCapabilityViolation {
        route_id: route_id.to_string(),
        location: need.location.clone(),
        requirement,
        kind,
        reason,
        needed_for,
    }
}

/// Reject code nobody classified, unless this profile accepts it.
fn reject_unclassified(
    violations: &mut Vec<HostCapabilityViolation>,
    route_id: &str,
    need: &Need,
    profile: &HostProfile,
    what: &str,
) {
    if profile.accepts_unclassified() {
        return;
    }
    violations.push(violation(
        route_id,
        need,
        need.needed_for,
        HostRequirement::Unclassified(what.to_string()),
        Unavailability::NotConfigured,
        "restricted profiles reject extension points nobody classified".to_string(),
    ));
}

/// Why `scheme` is rejected by `limit`, or `None` when it is allowed.
///
/// `None` means the profile leaves endpoint resolution to the registry; a
/// `Some` list is an allowlist, and the reason names it so a diagnostic says
/// what the host did configure.
fn scheme_rejection(limit: Option<&BTreeSet<String>>, scheme: &str, what: &str) -> Option<String> {
    let allowed = limit?;
    if allowed.contains(scheme) {
        return None;
    }
    Some(format!(
        "scheme not among the configured {what} {:?}",
        allowed.iter().collect::<Vec<_>>()
    ))
}

/// Apply the engine's classification of an engine-provided language to the
/// expression it carries.
///
/// The engine decides for the entry, never for the name: this is only reached
/// when the lookup resolved the name to an engine built-in.
fn check_engine_language(
    violations: &mut Vec<HostCapabilityViolation>,
    route_id: &str,
    need: &Need,
    language: EngineLanguage,
    source: Option<&str>,
    profile: &HostProfile,
) {
    let (capability, needed_for) = match language {
        EngineLanguage::Simple => {
            if !source.is_some_and(simple_source_uses_date_function) {
                return;
            }
            (HostCapability::WallClock, "Simple date function")
        }
        EngineLanguage::JsonPath | EngineLanguage::XPath => return,
        EngineLanguage::Rhai | EngineLanguage::JavaScript | EngineLanguage::MiniJinja => (
            HostCapability::BlockingExecution,
            "script language runs on a blocking worker",
        ),
    };
    if let Err((kind, reason)) = profile.availability(capability) {
        violations.push(violation(
            route_id,
            need,
            needed_for,
            HostRequirement::Capability(capability),
            kind,
            reason,
        ));
    }
}

/// Whether a `simple` source uses the `date:` function.
///
/// `date:` is a function only at the start of a `${...}` slot: the
/// `camel-language-simple` tokenizer scans for `${`, keeps the first `}` as the
/// slot end, and its `parse_slot_content` treats slot content whose trimmed
/// form starts with `date:` as the date sub-language (see
/// `crates/languages/camel-language-simple/src/parser.rs`). Everywhere else —
/// including the literal text of a message — the same characters are plain
/// text, so `"the date: column"` reads no clock. Mirroring that positional
/// rule keeps this classification aligned with what the language actually
/// evaluates.
///
/// Limit: the scan mirrors the template grammar (`parse_template` in the
/// language crate), which reads slots without honouring quotes. A `date:`
/// inside a quoted string literal in a *predicate* (the `parse` path, which
/// treats the quote first) therefore reports a wall clock the predicate does
/// not read. That direction is deliberate: over-reporting only costs a
/// restricted profile a rejection, while under-reporting would admit a route
/// that reads a clock the host does not provide, and native admission never
/// rejects either way.
fn simple_source_uses_date_function(source: &str) -> bool {
    let mut rest = source;
    while let Some(open) = rest.find("${") {
        let slot = &rest[open + "${".len()..];
        let Some(close) = slot.find('}') else {
            // An unterminated slot is a language parse error, not a date
            // function; the language rejects the route on its own.
            return false;
        };
        if slot[..close].trim().starts_with("date:") {
            return true;
        }
        rest = &slot[close + '}'.len_utf8()..];
    }
    false
}

/// Validate one route (steps, error handler, circuit breaker and its fallback,
/// endpoint URIs, named extension points) against `profile`.
pub fn validate_route_capabilities(
    route: &RouteDefinition,
    profile: &HostProfile,
    ext: &dyn NamedExtensions,
) -> Result<(), HostCapabilityError> {
    check(route.route_id(), &collect_route(route), profile, ext)
}

/// Validate an error-handler configuration on its own.
///
/// The controller's global handler is not part of any route definition, so the
/// admission seam passes the admitted route's `route_id` and the handler's own
/// `declared` requirements; violations carry the `global_error_handler...`
/// location prefix, so an inherited violation still names the route that was
/// rejected. Pass [`HostRequirements::Unknown`] when nobody classified the
/// handler's matchers and processors.
pub fn validate_error_handler_capabilities(
    route_id: &str,
    handler: &ErrorHandlerConfig,
    declared: &HostRequirements,
    profile: &HostProfile,
    ext: &dyn NamedExtensions,
) -> Result<(), HostCapabilityError> {
    let mut collect = Collect { needs: Vec::new() };
    collect.error_handler(handler, "global_error_handler");
    // A global handler configured at all is an extension point, so the
    // declaration is unioned whatever its policy list holds.
    collect.declared(
        "global_error_handler",
        "extensions",
        declared,
        "error-handler matchers and handler processors",
        "error-handler extension points",
    );
    check(route_id, &collect.needs, profile, ext)
}

/// Validate a route for host admission, including the global error handler a
/// route without a handler of its own would inherit.
///
/// The check is one: the route's own [`validate_route_capabilities`] result
/// and the inherited [`validate_error_handler_capabilities`] result are
/// combined before returning, so a rejection carries every violation — local
/// and inherited — in a single [`HostCapabilityError`].
///
/// A route that carries its own handler is checked against its own handler
/// instead and never consults `global_error_handler` (SPEC R5 s3). Inherited
/// violations keep the admitted route's id and carry the
/// `global_error_handler...` location prefix, so the caller still names the
/// route that was rejected.
pub fn validate_route_admission(
    route: &RouteDefinition,
    global_error_handler: Option<(&ErrorHandlerConfig, &HostRequirements)>,
    profile: &HostProfile,
    ext: &dyn NamedExtensions,
) -> Result<(), HostCapabilityError> {
    let local = validate_route_capabilities(route, profile, ext).err();
    let inherited = match (route.error_handler_config(), global_error_handler) {
        // A route with its own handler never relies on the global one.
        (Some(_), _) | (None, None) => None,
        (None, Some((handler, declared))) => {
            validate_error_handler_capabilities(route.route_id(), handler, declared, profile, ext)
                .err()
        }
    };
    match (local, inherited) {
        (None, None) => Ok(()),
        (Some(error), None) | (None, Some(error)) => Err(error),
        (Some(mut error), Some(inherited)) => {
            error.violations.extend(inherited.violations);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::time::Duration;

    use camel_api::BoxProcessor;
    use camel_api::FunctionDefinition;
    use camel_api::FunctionId;
    use camel_api::HostCapability;
    use camel_api::HostRequirement;
    use camel_api::HostRequirements;
    use camel_api::IdentityProcessor;
    use camel_api::LayerFactory;
    use camel_api::OpaqueProcessor;
    use camel_api::Unavailability;
    use camel_api::UnitOfWorkConfig;
    use camel_api::circuit_breaker::CircuitBreakerConfig;
    use camel_api::declarative::LanguageExpressionDef;
    use camel_api::error_handler::ErrorHandlerConfig;
    use camel_api::filter::RecipientSource;

    use super::EngineLanguage;
    use super::ExtensionKind;
    use super::HostProfile;
    use super::NamedExtensions;
    use super::Need;
    use super::NeedKind;
    use super::NoExtensions;
    use super::ResolvedExtension;
    use super::collect_route;
    use super::validate_error_handler_capabilities;
    use super::validate_route_capabilities;
    use crate::BuilderStep;
    use crate::RouteDefinition;
    use crate::registry::IdempotentRepositoryEntry;

    #[test]
    fn extension_kind_label_pins_the_diagnostic_strings() {
        assert_eq!(ExtensionKind::Bean.label(), "bean");
        assert_eq!(ExtensionKind::Language.label(), "language");
        assert_eq!(
            ExtensionKind::IdempotentRepository.label(),
            "idempotent repository"
        );
    }

    #[test]
    fn no_extensions_resolves_every_kind_to_unresolved() {
        for kind in [
            ExtensionKind::Bean,
            ExtensionKind::Language,
            ExtensionKind::IdempotentRepository,
        ] {
            assert_eq!(
                NoExtensions.resolve(kind, "anything"),
                ResolvedExtension::Unresolved,
                "{kind:?} did not resolve to Unresolved"
            );
        }
    }

    #[test]
    fn native_passes_host_admission_for_every_capability() {
        let profile = HostProfile::native();
        for capability in HostCapability::ALL {
            assert!(
                profile.availability(*capability).is_ok(),
                "{capability:?} is unavailable on the native profile: {:?}",
                profile.availability(*capability)
            );
        }
        // Route-level admission through the checker with the empty lookup.
        // Broader route-level native coverage lives in
        // `native_profile_produces_no_host_capability_error` and the
        // `host_profile_validation_test` integration file.
        let route = RouteDefinition::new(
            "direct:in",
            vec![
                BuilderStep::Throttle {
                    config: camel_api::ThrottlerConfig::new(10, Duration::from_secs(1)),
                    steps: vec![],
                },
                BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor))),
                BuilderStep::Bean {
                    name: "svc".to_string(),
                    method: "handle".to_string(),
                },
            ],
        )
        .with_route_id("native-route");
        assert_eq!(
            validate_route_capabilities(&route, &profile, &NoExtensions),
            Ok(()),
            "a native profile must admit a route that needs everything"
        );
    }

    #[test]
    fn restricted_starts_providing_nothing_and_allowing_no_scheme() {
        let profile = HostProfile::from(HostProfile::restricted("t"));
        for capability in HostCapability::ALL {
            assert!(
                profile.availability(*capability).is_err(),
                "{capability:?} is available on a bare restricted profile"
            );
        }
        assert!(!profile.allows_consumer_scheme("http"));
        assert!(!profile.allows_component_scheme("http"));
    }

    #[test]
    fn accepting_instance_state_adds_exactly_instance_local_state() {
        let profile = HostProfile::from(HostProfile::restricted("t").accepting_instance_state());
        assert!(
            profile
                .availability(HostCapability::InstanceLocalState)
                .is_ok()
        );
        assert!(profile.availability(HostCapability::SharedState).is_err());
        assert!(profile.availability(HostCapability::DurableState).is_err());
    }

    #[test]
    fn accepting_unclassified_is_recorded() {
        let bare = HostProfile::from(HostProfile::restricted("t"));
        assert!(!bare.accepts_unclassified());
        let accepting = HostProfile::from(HostProfile::restricted("t").accepting_unclassified());
        assert!(accepting.accepts_unclassified());
    }

    #[test]
    fn without_records_whose_limit_and_reason() {
        let profile = HostProfile::from(HostProfile::restricted("t").without(
            HostCapability::Transactions,
            Unavailability::NotConfigured,
            "no coordinator",
        ));
        assert_eq!(
            profile.availability(HostCapability::Transactions),
            Err((Unavailability::NotConfigured, "no coordinator".to_string()))
        );
    }

    #[test]
    fn a_newly_added_capability_is_not_granted_by_default() {
        let profile = HostProfile::from(HostProfile::restricted("bare"));
        let granted: Vec<_> = HostCapability::ALL
            .iter()
            .copied()
            .filter(|capability| profile.availability(*capability).is_ok())
            .collect();
        assert!(
            granted.is_empty(),
            "a bare restricted profile granted {granted:?}"
        );
    }

    #[test]
    fn from_uri_is_a_consumer_need() {
        let route = RouteDefinition::new("kafka:events?topic=x", vec![]);
        let needs = collect_route(&route);

        assert_eq!(needs.len(), 1, "{needs:?}");
        assert_eq!(needs[0].location, "from");
        assert_eq!(needs[0].kind, NeedKind::Consumer("kafka".to_string()));
        assert_eq!(needs[0].needed_for, "route consumer");
    }

    #[test]
    fn unit_of_work_hooks_are_producer_needs() {
        let route =
            RouteDefinition::new("direct:start", vec![]).with_unit_of_work(UnitOfWorkConfig {
                on_complete: Some("log:complete".into()),
                on_failure: Some("seda:failed".into()),
            });
        let needs = collect_route(&route);

        let producers: Vec<&Need> = needs
            .iter()
            .filter(|need| matches!(need.kind, NeedKind::Component(_)))
            .collect();
        assert_eq!(producers.len(), 2, "{needs:?}");
        assert_eq!(producers[0].kind, NeedKind::Component("log".to_string()));
        assert_eq!(producers[1].kind, NeedKind::Component("seda".to_string()));
        for producer in producers {
            assert_eq!(producer.location, "unit_of_work.hook");
            assert_eq!(producer.needed_for, "unit-of-work hook");
        }
    }

    #[test]
    fn error_handler_walks_dlc_retry_and_handled_by() {
        let handler = ErrorHandlerConfig::dead_letter_channel("log:dlc")
            .on_exception(|_| true)
            .retry(2)
            .handled_by("mock:dead")
            .build();
        let route = RouteDefinition::new("direct:start", vec![]).with_error_handler(handler);
        let needs = collect_route(&route);

        let at = |location: &str| {
            needs
                .iter()
                .find(|need| need.location == location)
                .unwrap_or_else(|| panic!("no need at {location}: {needs:?}"))
        };

        let dlc = at("error_handler.dead_letter_channel");
        assert_eq!(dlc.kind, NeedKind::Component("log".to_string()));

        let retry = at("error_handler.policies[0].retry");
        assert_eq!(retry.kind, NeedKind::Capability(HostCapability::AsyncSleep));
        assert_eq!(retry.needed_for, "redelivery backoff");

        let handled_by = at("error_handler.policies[0].handled_by");
        assert_eq!(handled_by.kind, NeedKind::Component("mock".to_string()));
    }

    #[test]
    fn circuit_breaker_needs_clock_state_and_walks_fallback() {
        let route = RouteDefinition::new("direct:start", vec![])
            .with_circuit_breaker(CircuitBreakerConfig::new())
            .with_circuit_breaker_fallback(vec![BuilderStep::To("mock:fallback".into())]);
        let needs = collect_route(&route);

        let clock = needs
            .iter()
            .find(|need| {
                need.location == "circuit_breaker.circuit_breaker"
                    && need.kind == NeedKind::Capability(HostCapability::MonotonicClock)
            })
            .unwrap_or_else(|| panic!("no monotonic clock need: {needs:?}"));
        assert_eq!(clock.needed_for, "open/half-open windows");

        assert!(
            needs
                .iter()
                .any(|need| need.location == "circuit_breaker.circuit_breaker"
                    && need.kind == NeedKind::Capability(HostCapability::InstanceLocalState)),
            "no instance-local-state need: {needs:?}"
        );

        let fallback: Vec<&Need> = needs
            .iter()
            .filter(|need| need.location.starts_with("circuit_breaker.fallback"))
            .collect();
        assert_eq!(fallback.len(), 1, "{needs:?}");
        // Walk evidence only: the `To` kind is pinned by the normative step
        // table (2a.4) and the checker test, not here.
        assert!(
            fallback[0].location.contains("circuit_breaker.fallback[0]"),
            "{fallback:?}"
        );

        assert!(
            needs
                .iter()
                .any(|need| need.location == "extensions.extension_points"
                    && matches!(need.kind, NeedKind::Unclassified(_))),
            "the fallback is an extension point and must be declared: {needs:?}"
        );
    }

    #[test]
    fn extension_declaration_consulted_when_present() {
        let handler = ErrorHandlerConfig::log_only()
            .on_exception(|_| true)
            .build();
        let route = RouteDefinition::new("direct:start", vec![])
            .with_error_handler(handler)
            .with_extension_requirements(HostRequirements::unknown());
        let needs = collect_route(&route);

        let declared: Vec<&Need> = needs
            .iter()
            .filter(|need| need.location == "extensions.extension_points")
            .collect();
        assert_eq!(declared.len(), 1, "{needs:?}");
        assert!(
            matches!(declared[0].kind, NeedKind::Unclassified(_)),
            "{declared:?}"
        );
        assert_eq!(
            declared[0].needed_for,
            "error-handler, circuit-breaker and security extension points"
        );

        // A declaration replaces the unknown: nothing unclassified remains.
        let declared_route = RouteDefinition::new("direct:start", vec![])
            .with_error_handler(
                ErrorHandlerConfig::log_only()
                    .on_exception(|_| true)
                    .build(),
            )
            .with_extension_requirements(HostRequirements::none());
        let declared_needs = collect_route(&declared_route);
        assert!(
            !declared_needs
                .iter()
                .any(|need| need.location == "extensions.extension_points"
                    && matches!(need.kind, NeedKind::Unclassified(_))),
            "{declared_needs:?}"
        );
    }

    // ───────────────────────── step table (2a.4) ─────────────────────────

    fn simple(source: &str) -> LanguageExpressionDef {
        LanguageExpressionDef {
            language: "simple".to_string(),
            source: source.to_string(),
        }
    }

    fn needs_for(steps: Vec<BuilderStep>) -> Vec<Need> {
        collect_route(&RouteDefinition::new("direct:start", steps))
    }

    fn at<'a>(needs: &'a [Need], location: &str) -> Vec<&'a Need> {
        needs
            .iter()
            .filter(|need| need.location == location)
            .collect()
    }

    fn capabilities_at(needs: &[Need], location: &str) -> BTreeSet<HostCapability> {
        at(needs, location)
            .into_iter()
            .filter_map(|need| match need.kind {
                NeedKind::Capability(capability) => Some(capability),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn eager_idempotent_consumer_needs_monotonic_clock_and_the_named_repository() {
        let needs = needs_for(vec![BuilderStep::IdempotentConsumer {
            repository: "memory".into(),
            expression: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.id}".into(),
            },
            steps: vec![],
            eager: true,
            remove_on_failure: false,
            on_missing_key: camel_processor::OnMissingKey::Fail,
            namespace: None,
            reservation_ttl: None,
        }]);

        let step_needs = at(&needs, "steps[0].idempotent_consumer");
        assert!(
            step_needs.iter().any(|need| need.kind
                == NeedKind::Named {
                    kind: ExtensionKind::Language,
                    name: "simple".to_string(),
                    source: Some("${header.id}".to_string()),
                }),
            "{step_needs:?}"
        );
        assert!(
            step_needs.iter().any(|need| need.kind
                == NeedKind::Named {
                    kind: ExtensionKind::IdempotentRepository,
                    name: "memory".to_string(),
                    source: None,
                }),
            "{step_needs:?}"
        );
        let clock = step_needs
            .iter()
            .find(|need| need.kind == NeedKind::Capability(HostCapability::MonotonicClock))
            .unwrap_or_else(|| panic!("no monotonic clock need: {step_needs:?}"));
        assert_eq!(clock.needed_for, "abandoned-token takeover deadlines");
        assert!(
            !step_needs
                .iter()
                .any(|need| need.kind == NeedKind::Capability(HostCapability::SharedState)),
            "the idempotent location must not claim SharedState: {step_needs:?}"
        );
    }

    #[test]
    fn lazy_idempotent_consumer_claims_only_the_named_repository() {
        let needs = needs_for(vec![BuilderStep::IdempotentConsumer {
            repository: "memory".into(),
            expression: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.id}".into(),
            },
            steps: vec![],
            eager: false,
            remove_on_failure: false,
            on_missing_key: camel_processor::OnMissingKey::Fail,
            namespace: None,
            reservation_ttl: None,
        }]);

        let step_needs = at(&needs, "steps[0].idempotent_consumer");
        assert_eq!(step_needs.len(), 2, "{step_needs:?}");
        assert!(
            step_needs.iter().any(|need| need.kind
                == NeedKind::Named {
                    kind: ExtensionKind::Language,
                    name: "simple".to_string(),
                    source: Some("${header.id}".to_string()),
                }),
            "{step_needs:?}"
        );
        assert!(
            step_needs.iter().any(|need| need.kind
                == NeedKind::Named {
                    kind: ExtensionKind::IdempotentRepository,
                    name: "memory".to_string(),
                    source: None,
                }),
            "{step_needs:?}"
        );
        assert!(
            !step_needs
                .iter()
                .any(|need| matches!(need.kind, NeedKind::Capability(_))),
            "the lazy path must claim no capability: {step_needs:?}"
        );
    }

    #[test]
    fn nested_locations_are_path_shaped() {
        let route = RouteDefinition::new(
            "direct:start",
            vec![BuilderStep::DeclarativeSplit {
                expression: simple("${body}"),
                aggregation: camel_api::AggregationStrategy::LastWins,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: true,
                steps: vec![BuilderStep::Delay {
                    config: camel_api::DelayConfig::new(1),
                }],
            }],
        );
        let needs = collect_route(&route);

        assert!(
            needs
                .iter()
                .any(|need| need.location == "steps[0].split.steps[0].delay"),
            "no path-shaped nested location: {needs:?}"
        );
    }

    #[test]
    fn unclassified_processor_yields_unknown() {
        let needs = needs_for(vec![BuilderStep::Processor(OpaqueProcessor(
            BoxProcessor::new(IdentityProcessor),
        ))]);

        let step_needs = at(&needs, "steps[0].processor");
        assert_eq!(step_needs.len(), 1, "{needs:?}");
        assert!(
            matches!(step_needs[0].kind, NeedKind::Unclassified(_)),
            "{step_needs:?}"
        );
    }

    #[test]
    fn classified_step_carries_its_declaration() {
        let needs = needs_for(vec![BuilderStep::Classified(
            camel_api::ClassifiedProcessor::new(
                BoxProcessor::new(IdentityProcessor),
                HostRequirements::of([HostCapability::AsyncSleep]),
            ),
        )]);

        let step_needs = at(&needs, "steps[0].processor");
        assert_eq!(
            step_needs.len(),
            1,
            "a declared step must not also be unknown: {needs:?}"
        );
        assert_eq!(
            step_needs[0].kind,
            NeedKind::Capability(HostCapability::AsyncSleep)
        );
    }

    #[test]
    fn enrich_producer_poll_enrich_consumer() {
        // The main loop discards `timeout_ms`, so a configured timeout still
        // needs no `AsyncSleep`; the strategy is a fixed engine built-in.
        let enrich = needs_for(vec![BuilderStep::Enrich {
            uri: "http://resource".to_string(),
            strategy: Some("custom".to_string()),
            timeout_ms: Some(1_000),
        }]);

        let enrich_needs = at(&enrich, "steps[0].enrich");
        assert_eq!(enrich_needs.len(), 1, "{enrich:?}");
        assert_eq!(enrich_needs[0].kind, NeedKind::Component("http".into()));
        assert!(
            !enrich
                .iter()
                .any(|need| need.kind == NeedKind::Capability(HostCapability::AsyncSleep)),
            "enrich must not claim a timer: {enrich:?}"
        );

        // A pollEnrich opens a polling consumer and always waits for the
        // configured-or-effective-default timeout.
        let poll = needs_for(vec![BuilderStep::PollEnrich {
            uri: "mock:poll".to_string(),
            strategy: None,
            timeout_ms: None,
        }]);

        let poll_needs = at(&poll, "steps[0].poll_enrich");
        assert!(
            poll_needs
                .iter()
                .any(|need| need.kind == NeedKind::Consumer("mock".into())),
            "{poll:?}"
        );
        assert!(
            poll_needs
                .iter()
                .any(|need| need.kind == NeedKind::Capability(HostCapability::AsyncSleep)),
            "{poll:?}"
        );
    }

    #[test]
    fn recipient_list_closure_unknown_despite_dynamic_dispatch() {
        let config = camel_api::recipient_list::RecipientListConfig::new(RecipientSource::Sync(
            Arc::new(|_| "mock:a".to_string()),
        ));
        let needs = needs_for(vec![BuilderStep::RecipientList { config }]);

        let step_needs = at(&needs, "steps[0].recipient_list");
        assert!(
            step_needs
                .iter()
                .any(|need| need.kind == NeedKind::Capability(HostCapability::DynamicDispatch)),
            "{needs:?}"
        );
        assert!(
            step_needs
                .iter()
                .any(|need| matches!(need.kind, NeedKind::Unclassified(_))),
            "granting DynamicDispatch must not classify the target closure: {needs:?}"
        );
    }

    #[test]
    fn wire_tap_needs_detached_tasks() {
        let needs = needs_for(vec![BuilderStep::WireTap {
            uri: "mock:tap".to_string(),
        }]);

        let step_needs = at(&needs, "steps[0].wire_tap");
        assert!(
            step_needs
                .iter()
                .any(|need| need.kind == NeedKind::Capability(HostCapability::DetachedTasks)),
            "{needs:?}"
        );
        assert!(
            step_needs
                .iter()
                .any(|need| need.kind == NeedKind::Component("mock".into())),
            "{needs:?}"
        );
        assert!(
            step_needs.iter().any(|need| {
                need.kind == NeedKind::Capability(HostCapability::AsyncSleep)
                    && need.needed_for == "shutdown drain grace timeout"
            }),
            "{needs:?}"
        );
    }

    #[test]
    fn throttle_needs_clock_and_instance_state() {
        let config = camel_api::ThrottlerConfig::new(10, Duration::from_secs(1))
            .strategy(camel_api::ThrottleStrategy::Reject);
        let needs = needs_for(vec![BuilderStep::Throttle {
            config,
            steps: vec![],
        }]);

        assert_eq!(
            capabilities_at(&needs, "steps[0].throttle"),
            BTreeSet::from([
                HostCapability::InstanceLocalState,
                HostCapability::MonotonicClock
            ])
        );
    }

    #[test]
    fn aggregate_needs_shared_state_background_and_clock() {
        let config = camel_api::AggregatorConfig::correlate_by("orderId")
            .complete_when_size(1)
            .build()
            .expect("valid aggregator config");
        let needs = needs_for(vec![BuilderStep::Aggregate { config }]);

        assert_eq!(
            capabilities_at(&needs, "steps[0].aggregate"),
            BTreeSet::from([
                HostCapability::BackgroundTasks,
                HostCapability::MonotonicClock,
                HostCapability::SharedState,
                HostCapability::AsyncSleep
            ])
        );
    }

    #[test]
    fn cache_needs_shared_and_wall_clock() {
        let needs = needs_for(vec![BuilderStep::Cache {
            repository: None,
            key: simple("${header.k}"),
            ttl: None,
            max_entry_bytes: None,
            coalesce_misses: false,
            on_miss: vec![],
        }]);

        assert_eq!(
            capabilities_at(&needs, "steps[0].cache"),
            BTreeSet::from([HostCapability::SharedState, HostCapability::WallClock])
        );
    }

    #[test]
    fn transacted_needs_transactions() {
        let needs = needs_for(vec![BuilderStep::Transacted {
            datasource: "pg".to_string(),
            steps: vec![],
        }]);

        assert_eq!(
            capabilities_at(&needs, "steps[0].transacted"),
            BTreeSet::from([
                HostCapability::Transactions,
                HostCapability::MonotonicClock,
                HostCapability::AsyncSleep
            ])
        );
    }

    #[test]
    fn sampling_needs_instance_state() {
        let needs = needs_for(vec![BuilderStep::Sampling { period: 10 }]);

        assert_eq!(
            capabilities_at(&needs, "steps[0].sampling"),
            BTreeSet::from([HostCapability::InstanceLocalState])
        );
    }

    #[test]
    fn declarative_function_needs_out_of_process() {
        let needs = needs_for(vec![BuilderStep::DeclarativeFunction {
            definition: FunctionDefinition {
                id: FunctionId("fn".to_string()),
                runtime: "rhai".to_string(),
                source: "1".to_string(),
                timeout_ms: 1_000,
                route_id: None,
                step_index: None,
            },
        }]);

        assert_eq!(
            capabilities_at(&needs, "steps[0].function"),
            BTreeSet::from([HostCapability::OutOfProcess])
        );
    }

    #[test]
    fn layer_and_layered_to_are_unclassified() {
        let factory = LayerFactory::new(tower::limit::ConcurrencyLimitLayer::new(2));
        let needs = needs_for(vec![
            BuilderStep::LayeredTo {
                uri: "mock:out".to_string(),
                factory: factory.clone(),
            },
            BuilderStep::Layered {
                factory,
                steps: vec![BuilderStep::Delay {
                    config: camel_api::DelayConfig::new(1),
                }],
            },
        ]);

        let layered_to = at(&needs, "steps[0].layered_to");
        assert!(
            layered_to
                .iter()
                .any(|need| matches!(need.kind, NeedKind::Unclassified(_))),
            "{needs:?}"
        );
        assert!(
            layered_to
                .iter()
                .any(|need| need.kind == NeedKind::Component("mock".into())),
            "{needs:?}"
        );

        let layered = at(&needs, "steps[1].layered");
        assert!(
            layered
                .iter()
                .any(|need| matches!(need.kind, NeedKind::Unclassified(_))),
            "{needs:?}"
        );
        assert!(
            needs
                .iter()
                .any(|need| need.location == "steps[1].layered.steps[0].delay"),
            "layered nested steps must be walked: {needs:?}"
        );
    }

    #[test]
    fn throw_data_leaf_carries_simple_source() {
        let needs = needs_for(vec![BuilderStep::DeclarativeThrow {
            code: "FAIL".to_string(),
            kind: None,
            message: None,
            data: Some(serde_json::json!({
                "detail": "${date:now:yyyy}",
                "count": 2,
            })),
        }]);

        let leaf = needs
            .iter()
            .find(|need| need.location == "steps[0].throw.data.detail")
            .unwrap_or_else(|| panic!("no data leaf need: {needs:?}"));
        assert_eq!(
            leaf.kind,
            NeedKind::Named {
                kind: ExtensionKind::Language,
                name: "simple".to_string(),
                source: Some("${date:now:yyyy}".to_string()),
            }
        );
        assert!(
            !needs
                .iter()
                .any(|need| need.location.starts_with("steps[0].throw.data.count")),
            "a non-string data node is a constant and needs nothing: {needs:?}"
        );
    }

    #[test]
    fn programmatic_split_expression_is_unclassified() {
        let config = camel_api::SplitterConfig::new(camel_api::SplitSource::Sync(Arc::new(
            |_exchange: &camel_api::Exchange| Ok(Vec::new()),
        )));
        let needs = needs_for(vec![BuilderStep::Split {
            config,
            steps: vec![],
        }]);

        assert!(
            at(&needs, "steps[0].split")
                .iter()
                .any(|need| need.kind
                    == NeedKind::Unclassified("split expression closure".to_string())),
            "{needs:?}"
        );
    }

    #[test]
    fn declarative_recipient_list_has_no_target_closure() {
        let needs = needs_for(vec![BuilderStep::DeclarativeRecipientList {
            expression: simple("${header.targets}"),
            delimiter: ",".to_string(),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: false,
            aggregation: "LastWins".to_string(),
        }]);

        let step_needs = at(&needs, "steps[0].recipient_list");
        assert!(
            step_needs
                .iter()
                .any(|need| need.kind == NeedKind::Capability(HostCapability::DynamicDispatch)),
            "{needs:?}"
        );
        assert!(
            !step_needs
                .iter()
                .any(|need| matches!(need.kind, NeedKind::Unclassified(_))),
            "the declarative form carries no target closure: {needs:?}"
        );
    }

    #[test]
    fn simple_date_expression_carries_source() {
        let source = "${date:now:yyyy-MM-dd}";
        let needs = needs_for(vec![BuilderStep::DeclarativeSetBody {
            value: camel_api::ValueSourceDef::Expression(simple(source)),
        }]);

        let step_need = at(&needs, "steps[0].set");
        assert_eq!(step_need.len(), 1, "{needs:?}");
        assert_eq!(
            step_need[0].kind,
            NeedKind::Named {
                kind: ExtensionKind::Language,
                name: "simple".to_string(),
                source: Some(source.to_string()),
            }
        );
    }

    // ─────────────────────────── the checker (2a.5) ───────────────────────

    /// A named-extension lookup that answers exactly the given pairs and
    /// reports every other name as unregistered.
    #[derive(Debug)]
    struct StubExtensions {
        entries: Vec<(ExtensionKind, &'static str, ResolvedExtension)>,
    }

    impl StubExtensions {
        fn new(entries: Vec<(ExtensionKind, &'static str, ResolvedExtension)>) -> Self {
            Self { entries }
        }
    }

    impl NamedExtensions for StubExtensions {
        fn resolve(&self, kind: ExtensionKind, name: &str) -> ResolvedExtension {
            self.entries
                .iter()
                .find(|(entry_kind, entry_name, _)| *entry_kind == kind && *entry_name == name)
                .map_or(ResolvedExtension::Unresolved, |(_, _, resolved)| {
                    resolved.clone()
                })
        }
    }

    /// A restricted profile that allows the `direct` ingress and provides
    /// every host capability except those named.
    fn restricted_providing_all_but(unprovided: &[HostCapability]) -> HostProfile {
        let mut profile = HostProfile::restricted("worker").with_consumer_schemes(["direct"]);
        for capability in HostCapability::ALL {
            if !unprovided.contains(capability) {
                profile = profile.provides(*capability);
            }
        }
        HostProfile::from(profile)
    }

    fn log_with_message(language: &str, source: &str) -> Vec<BuilderStep> {
        vec![BuilderStep::DeclarativeLog {
            level: camel_processor::LogLevel::Info,
            message: camel_api::ValueSourceDef::Expression(LanguageExpressionDef {
                language: language.to_string(),
                source: source.to_string(),
            }),
        }]
    }

    #[test]
    fn violations_are_located_and_typed() {
        let profile =
            HostProfile::from(HostProfile::restricted("worker").with_consumer_schemes(["direct"]));
        let config = camel_api::ThrottlerConfig::new(10, Duration::from_secs(1))
            .strategy(camel_api::ThrottleStrategy::Reject);
        let route = RouteDefinition::new(
            "direct:in",
            vec![BuilderStep::Throttle {
                config,
                steps: vec![],
            }],
        )
        .with_route_id("orders");

        let error = validate_route_capabilities(&route, &profile, &NoExtensions)
            .expect_err("a bare restricted profile cannot run a throttle");
        let violation = error
            .violations
            .iter()
            .find(|violation| {
                violation.requirement
                    == HostRequirement::Capability(HostCapability::InstanceLocalState)
            })
            .unwrap_or_else(|| panic!("no instance-local-state violation: {error}"));
        assert_eq!(violation.route_id, "orders");
        assert!(violation.location.contains("throttle"), "{violation:?}");
        assert!(
            violation.needed_for.contains("token bucket"),
            "{violation:?}"
        );
        assert!(error.to_string().contains("worker"), "{error}");
    }

    #[test]
    fn one_rejection_reports_nested_and_language_violations() {
        let stub = StubExtensions::new(vec![(
            ExtensionKind::Language,
            "simple",
            ResolvedExtension::EngineBuiltIn(EngineLanguage::Simple),
        )]);
        let profile =
            HostProfile::from(HostProfile::restricted("worker").with_consumer_schemes(["direct"]));
        let route = RouteDefinition::new(
            "direct:in",
            vec![
                BuilderStep::DeclarativeSplit {
                    expression: simple("${body}"),
                    aggregation: camel_api::AggregationStrategy::LastWins,
                    parallel: false,
                    parallel_limit: None,
                    trace_item_threshold: None,
                    stop_on_exception: true,
                    steps: vec![BuilderStep::Delay {
                        config: camel_api::DelayConfig::new(1),
                    }],
                },
                BuilderStep::DeclarativeLog {
                    level: camel_processor::LogLevel::Info,
                    message: camel_api::ValueSourceDef::Expression(LanguageExpressionDef {
                        language: "kql".to_string(),
                        source: "${body}".to_string(),
                    }),
                },
            ],
        )
        .with_route_id("nested");

        let error = validate_route_capabilities(&route, &profile, &stub)
            .expect_err("neither the nested delay nor the custom language is provided");
        assert_eq!(error.violations.len(), 2, "{error}");

        assert!(
            error.violations.iter().any(|violation| {
                violation.location == "steps[0].split.steps[0].delay"
                    && violation.requirement
                        == HostRequirement::Capability(HostCapability::AsyncSleep)
            }),
            "no nested delay violation: {error}"
        );
        assert!(
            error.violations.iter().any(|violation| {
                violation.location == "steps[1].log"
                    && matches!(violation.requirement, HostRequirement::Unclassified(_))
            }),
            "no language-derived violation for the log: {error}"
        );
    }

    #[test]
    fn engine_builtin_classification_applies_to_the_entry_not_the_name() {
        let stub = StubExtensions::new(vec![
            (
                ExtensionKind::Language,
                "jsonpath",
                ResolvedExtension::Registered(HostRequirements::none()),
            ),
            (
                ExtensionKind::Language,
                "rhai",
                ResolvedExtension::Registered(HostRequirements::none()),
            ),
            (
                ExtensionKind::Language,
                "simple",
                ResolvedExtension::EngineBuiltIn(EngineLanguage::Simple),
            ),
        ]);
        let profile = restricted_providing_all_but(&[HostCapability::WallClock]);

        // A custom entry registered under a built-in spelling uses its own
        // declaration; the engine's jsonpath rule is never applied to it.
        let custom = RouteDefinition::new(
            "direct:in",
            log_with_message("jsonpath", "${jsonpath(...),language='jsonpath'}"),
        )
        .with_route_id("custom-entry");
        assert_eq!(
            validate_route_capabilities(&custom, &profile, &stub),
            Ok(()),
            "a declared-empty custom entry was rejected"
        );

        // The same holds where the spelling's rule is not inert: a name-keyed
        // checker would demand `BlockingExecution` for `rhai`.
        let custom_rhai = RouteDefinition::new("direct:in", log_with_message("rhai", "${body}"))
            .with_route_id("custom-rhai");
        let without_blocking = restricted_providing_all_but(&[HostCapability::BlockingExecution]);
        assert_eq!(
            validate_route_capabilities(&custom_rhai, &without_blocking, &stub),
            Ok(()),
            "a declared-empty custom entry was rejected by the spelling's engine rule"
        );

        let date = RouteDefinition::new(
            "direct:in",
            log_with_message("simple", "${date:now:yyyy-MM-dd}"),
        )
        .with_route_id("date");
        let error = validate_route_capabilities(&date, &profile, &stub)
            .expect_err("the date function reads the wall clock");
        assert_eq!(error.violations.len(), 1, "{error}");
        assert_eq!(
            error.violations[0].requirement,
            HostRequirement::Capability(HostCapability::WallClock)
        );

        let plain = RouteDefinition::new("direct:in", log_with_message("simple", "hello ${body}"))
            .with_route_id("plain");
        assert_eq!(
            validate_route_capabilities(&plain, &profile, &stub),
            Ok(()),
            "a plain simple expression needs no wall clock"
        );

        let literal =
            RouteDefinition::new("direct:in", log_with_message("simple", "the date: column"))
                .with_route_id("literal");
        assert_eq!(
            validate_route_capabilities(&literal, &profile, &stub),
            Ok(()),
            "`date:` in literal text is not the date function"
        );
    }

    #[test]
    fn unregistered_language_is_unknown() {
        let profile = restricted_providing_all_but(&[]);
        let route = RouteDefinition::new("direct:in", log_with_message("kql", "${body}"))
            .with_route_id("unknown-language");

        let error = validate_route_capabilities(&route, &profile, &NoExtensions)
            .expect_err("an unregistered language is unknown");
        assert_eq!(error.violations.len(), 1, "{error}");
        let violation = &error.violations[0];
        assert_eq!(violation.location, "steps[0].log");
        assert!(
            matches!(&violation.requirement, HostRequirement::Unclassified(what) if what.contains("kql")),
            "{violation:?}"
        );
        assert_eq!(violation.kind, Unavailability::NotConfigured);
        assert_eq!(
            violation.reason,
            "restricted profiles reject extension points nobody classified"
        );
    }

    #[test]
    fn scheme_needs_use_the_mapped_component_requirement() {
        let profile = HostProfile::from(
            HostProfile::restricted("no-egress").with_consumer_schemes(["direct"]),
        );
        let route =
            RouteDefinition::new("direct:in", vec![BuilderStep::To("http://x".to_string())])
                .with_route_id("egress");

        let error = validate_route_capabilities(&route, &profile, &NoExtensions)
            .expect_err("the producer list is empty");
        assert_eq!(error.violations.len(), 1, "{error}");
        let violation = &error.violations[0];
        assert_eq!(violation.location, "steps[0].to");
        assert_eq!(
            violation.requirement,
            HostRequirement::Component("http".to_string())
        );
        assert_eq!(violation.kind, Unavailability::NotConfigured);
        assert!(
            violation
                .reason
                .contains("scheme not among the configured components"),
            "{violation:?}"
        );
    }

    #[test]
    fn error_handler_helper_unions_declared_and_prefixes_locations() {
        let profile = restricted_providing_all_but(&[HostCapability::WallClock]);
        let handler = ErrorHandlerConfig::log_only();
        let declared = HostRequirements::of([HostCapability::WallClock]);

        let error =
            validate_error_handler_capabilities("r1", &handler, &declared, &profile, &NoExtensions)
                .expect_err("the declared wall clock is not provided");
        assert_eq!(error.violations.len(), 1, "{error}");
        let violation = &error.violations[0];
        assert_eq!(violation.route_id, "r1");
        assert_eq!(
            violation.requirement,
            HostRequirement::Capability(HostCapability::WallClock)
        );
        assert!(
            violation.location.starts_with("global_error_handler"),
            "the declaration's violation must carry the handler prefix: {violation:?}"
        );
    }

    #[test]
    fn native_profile_produces_no_host_capability_error() {
        let route = RouteDefinition::new(
            "direct:in",
            vec![
                BuilderStep::Throttle {
                    config: camel_api::ThrottlerConfig::new(10, Duration::from_secs(1)),
                    steps: vec![],
                },
                BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor))),
                BuilderStep::Bean {
                    name: "svc".to_string(),
                    method: "handle".to_string(),
                },
            ],
        )
        .with_route_id("native-route");

        assert_eq!(
            validate_route_capabilities(&route, &HostProfile::native(), &NoExtensions),
            Ok(()),
            "native admission must never reject"
        );
    }

    #[test]
    fn entry_record_replaces_origin_with_the_object() {
        use camel_processor::aggregator::LanguageEntry;

        let registry =
            crate::language_registry::from_config(&camel_language_api::LanguagesConfig::default());
        let beans = Arc::new(std::sync::Mutex::new(camel_bean::BeanRegistry::new()));
        let extensions = super::RegistryExtensions::new(Arc::clone(&registry), Arc::clone(&beans));
        assert_eq!(
            extensions.resolve(ExtensionKind::Language, "simple"),
            ResolvedExtension::EngineBuiltIn(EngineLanguage::Simple),
            "the built-in simple language is installed by the engine"
        );

        // The direct-map hazard: replacing the value under an existing key
        // must replace origin and declaration with the object, never inherit
        // the engine claim from the key.
        registry.lock().expect("registry lock").insert(
            "simple".to_string(),
            LanguageEntry::registered(Arc::new(camel_language_simple::SimpleLanguage::new())),
        );
        assert_eq!(
            extensions.resolve(ExtensionKind::Language, "simple"),
            ResolvedExtension::Registered(HostRequirements::Unknown),
            "a re-registered `simple` is no longer engine-origin"
        );
    }

    fn empty_extensions() -> super::RegistryExtensions {
        super::RegistryExtensions::new(
            Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            Arc::new(std::sync::Mutex::new(camel_bean::BeanRegistry::new())),
        )
    }

    fn memory_repo(name: &str) -> Arc<dyn camel_api::IdempotentRepository> {
        Arc::new(crate::idempotent::MemoryIdempotentRepository::new(name))
    }

    #[test]
    fn idempotent_repository_kind_resolves_the_entry_declaration() {
        let extensions = empty_extensions();
        let repositories = Arc::new(crate::IdempotentRegistry::new());
        let declared =
            HostRequirements::of([HostCapability::MonotonicClock, HostCapability::SharedState]);
        repositories
            .register_classified("store", memory_repo("store"), declared.clone())
            .expect("classified registration must succeed");
        extensions.set_idempotent_repositories(repositories);

        assert_eq!(
            extensions.resolve(ExtensionKind::IdempotentRepository, "store"),
            ResolvedExtension::Registered(declared)
        );
        assert_eq!(
            extensions.resolve(ExtensionKind::IdempotentRepository, "absent"),
            ResolvedExtension::Unresolved
        );
    }

    #[test]
    fn plain_idempotent_registration_resolves_unknown() {
        let extensions = empty_extensions();
        let repositories = Arc::new(crate::IdempotentRegistry::new());
        repositories
            .register(
                "store",
                Arc::new(IdempotentRepositoryEntry::unknown(memory_repo("store"))),
            )
            .expect("plain registration must succeed");
        extensions.set_idempotent_repositories(repositories);

        assert_eq!(
            extensions.resolve(ExtensionKind::IdempotentRepository, "store"),
            ResolvedExtension::Registered(HostRequirements::Unknown)
        );
    }

    #[test]
    fn idempotent_handle_swap_after_construction_is_visible() {
        let extensions = empty_extensions();
        assert_eq!(
            extensions.resolve(ExtensionKind::IdempotentRepository, "store"),
            ResolvedExtension::Unresolved
        );

        let repositories = Arc::new(crate::IdempotentRegistry::new());
        let declared = HostRequirements::of([HostCapability::MonotonicClock]);
        repositories
            .register_classified("store", memory_repo("store"), declared.clone())
            .expect("classified registration must succeed");
        extensions.set_idempotent_repositories(repositories);

        assert_eq!(
            extensions.resolve(ExtensionKind::IdempotentRepository, "store"),
            ResolvedExtension::Registered(declared)
        );
    }

    #[test]
    fn duplicate_idempotent_registration_resolves_first_declaration() {
        let extensions = empty_extensions();
        let repositories = Arc::new(crate::IdempotentRegistry::new());
        let first =
            HostRequirements::of([HostCapability::MonotonicClock, HostCapability::SharedState]);
        repositories
            .register_classified("store", memory_repo("first"), first.clone())
            .expect("first classified registration must succeed");
        let err = repositories
            .register_classified(
                "store",
                memory_repo("second"),
                HostRequirements::of([HostCapability::WallClock]),
            )
            .expect_err("duplicate registration must fail");
        assert!(
            matches!(
                &err,
                crate::registry::RegistryError::AlreadyRegistered(name) if name == "store"
            ),
            "expected AlreadyRegistered('store'), got {err:?}"
        );
        extensions.set_idempotent_repositories(repositories);

        assert_eq!(
            extensions.resolve(ExtensionKind::IdempotentRepository, "store"),
            ResolvedExtension::Registered(first)
        );
    }
}
