# ADR-0104: Rhai size limits bound values served by lazy property views

- Date: 2026-12-06
- Status: Accepted, conditional (2026-12-06); not implemented. `rc-m01r9` closed
  wontfix by the second ruling of `@experts/e_opus`. The Decision binds any future
  lazy property view; none ships today.
- Source: expert ruling `@experts/e_opus`, session
  `ses_db39dfc35ffewYBRPfHcFoiS7L`; brief
  `.opencode/fleet/inbox/reference/m01r9-rhai-lazy-decision-brief-2026-12-06.md`
- Cross-refs: [ADR-0032](0032-exchange-data-trust-boundary.md) (exchange data
  is untrusted), [ADR-0090](0090-pre-1.0-compatibility-policy.md) (loud failure
  over silent fallback), [ADR-0096](0096-fault-blame-taxonomy.md) (error class
  for the refusal), [ADR-0099](0099-idempotent-reservation-semantics.md) and
  ADR-0096 as the neighbouring language-boundary decisions

## Context

Binding a property into a rhai script converts the whole property on every
evaluation (`binding_plan.rs` -> `converter.rs::json_to_dynamic`), so a script
that touches one chunk of a multi-thousand-entry map pays O(total buffer) per
call. The measured probe (`probe_big_property_scaling`, release, medians of
7x20 interleaved batches) shows visits scale with the total buffer
(1 034 visits at 1 024 members, 5 162 at 5 120, for a fixed 128-key chunk) and
that **~88 % of the evaluation time is that conversion** (inbound bind ~48 %,
write-back diff plus copy ~31 % at 5 120 members).

The adopted fix is a **two-level lazy view**: the native top-level map holds
chunk handles registered under the native type names, and each handle serves
leaves on access (measured cost ratio 1.06 against a native map). A lazy view
serves values as the result of registered calls, and rhai 1.27 applies
`check_data_size` to every registered-call result (`exec_native_fn_call` ->
`check_data_size`). A single leaf over `max_string_size` (1 MiB by default), an
array over `max_array_size` (10 000) or a subtree over `max_map_size`
(10 000) is therefore refused when served through a view.

Today the same leaf is readable: eager binding places the converted property in
the script scope, which is not a registered-call result, so no per-value check
runs. rust-camel thus **checks the values a script creates but not the values it
reads**, although ADR-0032 treats exchange data as untrusted and adversary
controlled. The absence of the read check is the same hole that lets an
unbounded untrusted buffer into the script today.

## Decision

Rhai data-size limits (`max_string_size`, `max_array_size`, `max_map_size`)
bound every value a lazy property view serves to a script as well as every value
a script creates. A served value whose rhai-computed size exceeds a limit fails
the evaluation with `ErrorDataTooLarge`, and rust-camel provides no unchecked
read path.

1. Values the script never touches are never checked: a view that serves nothing
   costs nothing and refuses nothing.
2. The check applies to what the view serves (a leaf or a subtree) and uses
   rhai's own size calculation, so the script sees one rule, not two.
3. JSON-string properties, scalar properties and `Full`-plan (eager) bindings
   keep today's behaviour: they are not served through a view.
4. The refusal is not catchable in-script. `ErrorDataTooLarge` fails the
   evaluation loudly, in the canonical language error class of ADR-0096; it
   takes the 500 class unless the offending value came from the request. No new
   error variant is introduced.
5. The limits stay configurable per deployment, as they are today. Raising a
   limit restores the read; no other change is needed.

## Alternatives considered

- **Request an upstream rhai opt-out first** (a check-free serving path or a
  per-registration limit opt-out). Rejected as the path to take now: it has no
  schedule, and it asks rhai to weaken a deliberate safety check. It remains
  available as a later, optional request if an operator needs oversized values
  served without raising the limit.
- **Keep eager binding and close the ticket as wontfix.** First rejected, then
  adopted on 2026-12-06: rhai 1.27 sizes custom types as zero (`calc_data_sizes`),
  so a view typed `map` escapes the receiver-aggregate dot-write check, the
  compound-assign getter check (whose error rhai drops in the indexer fallback,
  overwriting the leaf silently), and the cross-slot item check. Reopen only with
  a design that serves native rhai values, or with an upstream size hook for
  custom types.
- **Serve oversized leaves through a cache or a shared value.** Rejected in the
  design phase: a cross-evaluation cache is stale on external `set_property`,
  and a rhai `Shared` nested in a map panics rhai's size calculator.

## Consequences

- Until a view ships, no script-visible change occurs; the behaviour change below
  applies only if this decision is implemented.
- **Script-visible behaviour change:** a route that reads an individual value
  over a configured limit out of a property now fails the evaluation instead of
  loading it. The release note records it as a behaviour change.
- **Affected shape:** single values, not buffers split into chunks. The reported
  workload and every map-chunk buffer keep the full speed-up.
- **Operator remedies:** raise the relevant limit, or hold the value as a
  JSON-string property (JSON strings and scalars bind eagerly, as before).
- The lazy view refuses *less* than a whole-buffer check would: untouched
  values are never checked.
- No new error variant, no change to the fault-blame taxonomy, and no change for
  native routes that do not use lazy binding.

## What this ADR does not decide

- Whether or when to request the optional rhai upstream opt-out. Not tracked.
- The normative behaviour of the view, the handle surface and the write-back
  rules. They live in the OpenSpec change for `rhai-lazy-properties`.
- The binding plan itself (which properties bind lazily). That is the change's
  design, not this decision.
- Verification of classification claims elsewhere (ADR-0103), which is
  unrelated.
