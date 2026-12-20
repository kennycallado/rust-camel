//! Runtime probe for rc-luew6 (`dsl-literal-placeholder-preserve`, part B,
//! narrowed v1 — mission 778), per e_opus ruling 777: claims follow runtime
//! traces, never paper analysis. Every test here drives the REAL pipeline —
//! the landed part-A `camel-language-simple` template decoder, today's
//! `env_interpolation` tree walk and today's `yaml.rs` `${}` value gate —
//! and logs the triple (authored scalar, scalar after the env pass, lowered
//! value source + what Simple compiles/evaluates). Assertions pin the
//! OBSERVED behavior; the committed probe log in the openspec change dir
//! records these outputs at probe time (pre-change). Outcomes cited by
//! `design.md` name these tests.
//!
//! Tests whose outcome v1 intentionally changes (the escape product runtime
//! failure, data-built compile failures, the prefix-join live slot, the
//! whole-scalar slot value) keep their names and are updated by the v1
//! implementation to pin the new behavior; the probe log preserves what they
//! asserted before the change.
//!
//! Probe questions (ruling 777 / mission 778):
//! 1. route-file `$${header.h}` → whole slot `B`, or `$B`?
//! 2. split opener `${env:S}${env:D}{unknown}` with S=`\`, D=`$`
//! 3. `${env:N:-\${header.h}}` — what the default selects
//! 4. the seven required proof inputs, today
//! 5. which callers of `bare_string_value_source` reach the literal branch
#[cfg(test)]
mod tests {
    use camel_api::{Exchange, Message};
    use camel_core::route::BuilderStep;
    use camel_language_api::Language;
    use camel_language_simple::SimpleLanguage;

    use crate::env_interpolation::{interpolate_env_tree_with_provenance, interpolate_string};
    use crate::model::ValueSourceDef;
    use crate::yaml::{ScriptLoadContext, parse_yaml_for_probe};

    /// One-route document with a single step line (single-quoted YAML
    /// fixtures throughout — proof 7 discipline).
    fn doc(step: &str) -> String {
        format!("routes:\n  - id: probe\n    from: 'direct:start'\n    steps:\n      - {step}\n")
    }

    fn interpolate(doc_text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
        match interpolate_env_tree_with_provenance(doc_text, lookup) {
            Ok((text, _paths)) => text,
            Err(err) => panic!("tree interpolation failed: {err:?}"),
        }
    }

    fn body_scalar(interpolated: &str) -> String {
        let routes = parse_yaml_for_probe(interpolated, &ScriptLoadContext::new(None))
            .expect("quiet parse of the interpolated document");
        assert_eq!(routes.len(), 1, "one route");
        match &routes[0].steps()[0] {
            BuilderStep::DeclarativeSetBody { value } => match value {
                ValueSourceDef::Literal(camel_api::value::Value::String(s)) => {
                    println!("    lowered: Literal({s:?})");
                    s.clone()
                }
                ValueSourceDef::Expression(expr) => {
                    println!("    lowered: Expression(simple, {:?})", expr.source);
                    expr.source.clone()
                }
                other => {
                    println!("    lowered: other ValueSourceDef: {other:?}");
                    String::new()
                }
            },
            ref other => panic!("expected DeclarativeSetBody, got {other:?}"),
        }
    }

    fn log_triple(name: &str, input: &str, substituted: &str, wire: &str) {
        println!(
            "PROBE {name}\n  input:      {input:?}\n  substituted: {substituted:?}\n  wire:        {wire:?}"
        );
    }

    /// Compile `source` with the landed Simple language and evaluate it
    /// against an exchange optionally carrying header `h`. The Err string
    /// distinguishes compile failures from evaluation failures.
    async fn simple_wire(source: &str, header_h: Option<&str>) -> Result<String, String> {
        let lang = SimpleLanguage::new();
        let expr = lang
            .create_expression(source)
            .map_err(|err| format!("compile error: {err}"))?;
        let mut ex = Exchange::new(Message::default());
        if let Some(v) = header_h {
            ex.input
                .set_header("h", camel_api::value::Value::String(v.to_string()));
        }
        let val = expr
            .evaluate(&ex)
            .await
            .map_err(|err| format!("eval error: {err}"))?;
        Ok(match val {
            camel_api::value::Value::String(s) => s,
            other => other.to_string(),
        })
    }

    /// Scan one authored scalar through the shared scanner directly (what a
    /// tree-walk leaf receives).
    fn scan_scalar(scalar: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
        interpolate_string(scalar, lookup, &|_| None).expect("scalar interpolation")
    }

    // ── Probe 1: route-file `$${header.h}` — canon language-value-boundary
    //    (~:1595) says the env pass turns `$$` into `$` so Simple receives
    //    the whole slot `${header.h}` and the wire keeps the native value B.

    #[tokio::test]
    async fn probe_1_route_file_dollar_dollar_header() {
        let input = "$${header.h}";
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &|_| None);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 1: Simple must compile and evaluate");
        log_triple(
            "probe_1_route_file_dollar_dollar_header",
            input,
            &source,
            &wire,
        );
        assert_eq!(
            wire, "B",
            "route-file double-dollar header.h must evaluate the whole slot: wire = the header value"
        );
    }

    /// Canon's second claim: `$$$${header.h}` renders `$` plus the live slot.
    #[tokio::test]
    async fn probe_1b_route_file_quadruple_dollar_is_dollar_plus_slot() {
        // Canon's authored form: exactly four dollar signs in the route file.
        let input = "$$$${header.h}";
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &|_| None);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 1b: Simple must compile and evaluate");
        log_triple(
            "probe_1b_route_file_quadruple_dollar_is_dollar_plus_slot",
            input,
            &source,
            &wire,
        );
        assert_eq!(
            wire, "$B",
            "canon: quadruple-dollar header.h renders a literal $ plus the live slot"
        );
    }

    // ── Probe 2: split opener — two inserted spans beside an authored brace.

    #[tokio::test]
    async fn probe_2_split_opener_inserted_slash_and_dollar() {
        let input = "${env:S}${env:D}{unknown}";
        let lookup = |name: &str| match name {
            "S" => Some("\\".to_string()),
            "D" => Some("$".to_string()),
            _ => None,
        };
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"));
        let wire = match wire.await {
            Ok(w) => w,
            Err(err) => {
                log_triple(
                    "probe_2_split_opener_inserted_slash_and_dollar",
                    input,
                    &source,
                    &format!("LOAD/COMPILE FAILURE: {err}"),
                );
                panic!(
                    "probe 2: log the failure above; today's outcome is recorded in the probe log"
                );
            }
        };
        log_triple(
            "probe_2_split_opener_inserted_slash_and_dollar",
            input,
            &source,
            &wire,
        );
        assert_eq!(
            wire, "${unknown}",
            "split opener today assembles a data-built escape that A's decoder renders as literal text; no header is read"
        );
    }

    // ── Probe 3: `${env:N:-\${header.h}}` — what the default selects.

    #[tokio::test]
    async fn probe_3_default_with_authored_escape_unset_selects_split_token() {
        let input = "${env:N:-\\${header.h}}";
        let assembled = scan_scalar(input, &|_| None);
        println!(
            "PROBE probe_3 (N unset)\n  input:     {input:?}\n  assembled: {assembled:?} (the default capture stops at the authored brace; the authored brace rejoins it)"
        );
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &|_| None);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 3a: Simple must compile and evaluate");
        log_triple(
            "probe_3_default_with_authored_escape_unset_selects_split_token",
            input,
            &source,
            &wire,
        );
        assert_eq!(
            assembled, "\\${header.h}",
            "the default capture (no brace) plus the authored trailing brace assemble a complete escaped opener"
        );
        assert_eq!(
            wire, "${header.h}",
            "assembled escaped opener, A's decoder renders the default literal"
        );
    }

    #[tokio::test]
    async fn probe_3b_default_with_authored_escape_lookup_selected() {
        let input = "${env:N:-\\${header.h}}";
        let lookup = |name: &str| (name == "N").then(|| "${header.h}".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 3b: Simple must compile and evaluate");
        log_triple(
            "probe_3b_default_with_authored_escape_lookup_selected",
            input,
            &source,
            &wire,
        );
        assert_eq!(
            wire, "B}",
            "lookup-selected value plus the authored trailing brace: the slot evaluates and the stray brace stays literal"
        );
    }

    // ── Probe 4: the seven required proof inputs, today.

    #[tokio::test]
    async fn probe_4a_dollar_dollar_env_token() {
        let input = "$${env:NAME}";
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &|_| None);
        let source = body_scalar(&interpolated);
        let outcome = simple_wire(&source, Some("B")).await;
        let outcome_text = match &outcome {
            Ok(w) => format!("wire {w:?}"),
            Err(err) => format!("FAILURE: {err}"),
        };
        println!(
            "PROBE probe_4a_dollar_dollar_env_token\n  input:       {input:?}\n  substituted: {source:?}\n  outcome:     {outcome_text}"
        );
        match outcome {
            Ok(wire) => panic!(
                "probe 4a recorded a wire value {wire:?} — update the probe log and design.md; expected the escape-product runtime failure"
            ),
            Err(err) => {
                assert!(
                    err.contains("eval error"),
                    "expected the escape product to fail at RUNTIME (evaluation), not at compile, got: {err}"
                );
                println!(
                    "  note: standalone SimpleLanguage has no language resolver; the standalone text is: {err}"
                );
                println!(
                    "        (in a configured context the same slot fails naming the missing language)"
                );
            }
        }
    }

    #[tokio::test]
    async fn probe_4b_env_value_with_slot() {
        let input = "${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "x${foo}y".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let source = body_scalar(&interpolated);
        let outcome = simple_wire(&source, Some("B")).await;
        let outcome_text = match &outcome {
            Ok(w) => format!("wire {w:?}"),
            Err(err) => format!("FAILURE: {err}"),
        };
        println!(
            "PROBE probe_4b_env_value_with_slot\n  input:       {input:?}\n  substituted: {source:?}\n  outcome:     {outcome_text}"
        );
        match outcome {
            Ok(wire) => panic!(
                "probe 4b recorded a wire value {wire:?} — update the probe log and design.md"
            ),
            Err(err) => assert!(
                err.contains("compile error"),
                "expected the substituted slot text to fail at COMPILE, got: {err}"
            ),
        }
    }

    #[tokio::test]
    async fn probe_4c_windows_path_undoubled() {
        let input = "${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "C:\\tmp".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 4c: Simple must compile and evaluate");
        log_triple("probe_4c_windows_path_undoubled", input, &source, &wire);
        assert_eq!(
            wire, "C:\\tmp",
            "a Windows path reaches the wire with a SINGLE backslash today"
        );
    }

    #[tokio::test]
    async fn probe_4d_default_trailing_backslash_resolves() {
        let input = "${env:NAME:-C:\\}";
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &|_| None);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 4d: Simple must compile and evaluate");
        log_triple(
            "probe_4d_default_trailing_backslash_resolves",
            input,
            &source,
            &wire,
        );
        assert_eq!(
            wire, "C:\\",
            "a default ending in a single backslash resolves and reaches the wire today"
        );
    }

    #[tokio::test]
    async fn probe_4e_prefix_join_attack() {
        let input = "$$${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "{header.h}".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 4e: Simple must compile and evaluate");
        log_triple("probe_4e_prefix_join_attack", input, &source, &wire);
        assert_eq!(
            wire, "B",
            "prefix-join attack TODAY assembles a LIVE slot from env data: the header value reaches the wire"
        );
    }

    #[tokio::test]
    async fn probe_4f_whole_scalar_slot_value() {
        let input = "${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "${header.h}".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: {input}")), &lookup);
        let source = body_scalar(&interpolated);
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 4f: Simple must compile and evaluate");
        log_triple("probe_4f_whole_scalar_slot_value", input, &source, &wire);
        assert_eq!(
            wire, "B",
            "an env value equal to a slot TODAY becomes a live slot (canon scenario slated for supersession)"
        );
    }

    /// Byte-identity baseline: substituted values at UNPROTECTED positions
    /// (to: URI, route id, expression selector) appear verbatim today and
    /// must stay byte-identical under v1.
    #[test]
    fn probe_6_unprotected_positions_verbatim() {
        let to_doc = doc("to: 'log://${env:CH}'");
        let lookup = |name: &str| (name == "CH").then(|| "chan".to_string());
        let interpolated = interpolate(&to_doc, &lookup);
        println!(
            "PROBE probe_6_unprotected_positions_verbatim\n  to-uri substituted doc: {}",
            interpolated.trim()
        );
        assert!(
            interpolated.contains("log://chan"),
            "the to: URI receives the substituted value verbatim"
        );

        let id_doc = "routes:\n  - id: ${env:RID}\n    from: 'direct:start'\n    steps:\n      - set_body: 'x'\n";
        let interpolated = interpolate(id_doc, &|name: &str| {
            (name == "RID").then(|| "route-7".to_string())
        });
        assert!(
            interpolated.contains("id: route-7"),
            "the route id receives the substituted value verbatim"
        );

        let sel_doc = doc(
            "set_header:\n          key: k\n          value:\n            simple: 'pre-${env:SEL}'",
        );
        let interpolated = interpolate(&sel_doc, &|name: &str| {
            (name == "SEL").then(|| "post".to_string())
        });
        println!("  simple-selector substituted doc: {}", interpolated.trim());
        assert!(
            interpolated.contains("simple: pre-post"),
            "the expression selector field receives the substituted value verbatim"
        );
    }

    /// Carrier parity: the legacy whole-text splice and the canonical tree
    /// walk produce the same scalar product for the canon question input.
    #[test]
    fn probe_7_splice_and_tree_walk_agree() {
        let scalar = "$${header.h}";
        let tree = scan_scalar(scalar, &|_| None);
        let spliced = crate::env_interpolation::interpolate_env_with(scalar, &|_| None)
            .expect("splice interpolation");
        println!(
            "PROBE probe_7_splice_and_tree_walk_agree\n  input:  {scalar:?}\n  tree:   {tree:?}\n  splice: {spliced:?}"
        );
        assert_eq!(tree, spliced, "both carriers reduce $$ to $ identically");
        assert_eq!(tree, "${header.h}");
    }

    // ── Probe 8: the 16 KiB Simple source cap (added for the spec-bless r1
    //    finding: the over-length fallback must not re-create a data slot).

    /// A slot-bearing scalar past Simple's 16 KiB cap fails to load TODAY
    /// (`check_source_len` at expression creation), so a protected scalar
    /// whose ESCAPED form exceeds the cap reaching the same guard is the
    /// same failure class, not a new rejection shape.
    #[tokio::test]
    async fn probe_8_over_length_slot_bearing_scalar_fails_today() {
        let filler = "x".repeat(16 * 1024);
        let input = format!("{filler}${{header.h}}");
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &|_| None);
        let source = body_scalar(&interpolated);
        println!(
            "PROBE probe_8_over_length_slot_bearing_scalar_fails_today\n  input:      <{} bytes of x>${{header.h}}\n  substituted: {} bytes\n  lowered source: {} bytes",
            filler.len(),
            input.len(),
            source.len()
        );
        let outcome = simple_wire(&source, Some("B")).await;
        match outcome {
            Ok(wire) => panic!(
                "probe 8: a {}-byte slot-bearing scalar loaded with wire {wire:?} — update the probe log",
                source.len()
            ),
            Err(err) => assert!(
                err.contains("too large") || err.contains("16 KiB") || err.contains("source"),
                "expected Simple's over-length rejection for a >16 KiB slot-bearing scalar, got: {err}"
            ),
        }
    }

    /// A plain (no slot) scalar past 16 KiB loads TODAY as a Literal — the
    /// cap guards Simple SOURCES only, and the literal branch never reaches
    /// Simple. v1 must keep loading these (walk-side decode, no cap).
    #[test]
    fn probe_8b_over_length_plain_literal_loads_today() {
        let filler = "y".repeat(17 * 1024);
        let input = format!("set_body: '{filler}${{env:NAME}}'");
        let lookup = |name: &str| (name == "NAME").then(|| "z".to_string());
        let interpolated = interpolate(&doc(&input), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("a >16 KiB plain literal must load today");
        match &routes[0].steps()[0] {
            BuilderStep::DeclarativeSetBody { value } => match value {
                ValueSourceDef::Literal(camel_api::value::Value::String(s)) => {
                    println!(
                        "PROBE probe_8b_over_length_plain_literal_loads_today\n  substituted scalar: {} bytes, class Literal, ends with: {:?}",
                        s.len(),
                        &s[s.len() - 8..]
                    );
                    assert_eq!(s.len(), 17 * 1024 + 1, "filler plus the substituted value");
                    assert!(
                        s.ends_with('z'),
                        "the substituted value survives in the literal"
                    );
                }
                other => panic!("expected Literal, got {other:?}"),
            },
            other => panic!("expected DeclarativeSetBody, got {other:?}"),
        }
    }

    // ── Probe 9: the always-Simple log forms (added for the spec-bless r2
    //    finding: bare `log:` strings and string-form `log.message` never
    //    take the literal branch, so the walk decode rule must carve them
    //    out explicitly).

    /// A substituted value with two consecutive backslashes and no `${`
    /// through the BARE log string: always lowered to Simple, whose landed
    /// decoder collapses `\\` to one `\`. Pins today's rendered text for
    /// the always-Simple class.
    #[tokio::test]
    async fn probe_9_bare_log_double_backslash_today() {
        let input = "${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "a\\\\b".to_string());
        let interpolated = interpolate(&doc("log: '${env:NAME}'"), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("quiet parse");
        let source = match &routes[0].steps()[0] {
            BuilderStep::DeclarativeLog { message, .. } => match message {
                ValueSourceDef::Expression(expr) => {
                    println!(
                        "    lowered: DeclarativeLog(Expression(simple, {:?}))",
                        expr.source
                    );
                    expr.source.clone()
                }
                ValueSourceDef::Literal(camel_api::value::Value::String(s)) => {
                    println!("    lowered: DeclarativeLog(Literal({s:?}))");
                    s.clone()
                }
                other => panic!("unexpected log message source {other:?}"),
            },
            ref other => panic!("expected DeclarativeLog, got {other:?}"),
        };
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("probe 9: Simple must compile and evaluate");
        println!(
            "PROBE probe_9_bare_log_double_backslash_today\n  input:       {input:?} with value a-double-backslash-b\n  substituted: {source:?}\n  wire:        {wire:?}"
        );
        assert_eq!(
            wire, "a\\b",
            "today the always-Simple bare log collapses the substituted double backslash to ONE"
        );
    }

    /// The gated `log.message` VALUE mapping keeps both backslashes
    /// verbatim (Literal branch, never Simple). probe_9c (r3 finding)
    /// pins the third boundary: a bare log whose RAW substituted form
    /// fits the 16 KiB cap exactly, carries an interior backslash, and
    /// contains no `${` LOADS today. Under v1 the full encoding would
    /// push it to 16385 bytes, so the tier rule must keep it loading with
    /// the `${`-escape-only form (today's exact backslash rendering).
    #[tokio::test]
    async fn probe_9c_bare_log_cap_boundary_with_backslash_loads_today() {
        // Authored scalar: 16383 filler chars + the 10-char token =>
        // substituted raw form = 16383 + 1 (the single-backslash value)
        // = 16384 bytes, exactly at Simple's cap.
        let filler = "x".repeat(16383);
        let lookup = |name: &str| (name == "NAME").then(|| "\\".to_string());
        let interpolated = interpolate(&doc(&format!("log: '{filler}${{env:NAME}}'")), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("quiet parse");
        let source = match &routes[0].steps()[0] {
            BuilderStep::DeclarativeLog { message, .. } => match message {
                ValueSourceDef::Expression(expr) => expr.source.clone(),
                other => panic!("expected Expression, got {other:?}"),
            },
            ref other => panic!("expected DeclarativeLog, got {other:?}"),
        };
        println!(
            "PROBE probe_9c_bare_log_cap_boundary_with_backslash_loads_today\n  raw substituted source: {} bytes (cap 16384)",
            source.len()
        );
        assert_eq!(source.len(), 16384, "raw form sits exactly at the cap");
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("the cap-boundary bare log must LOAD and evaluate today");
        assert_eq!(wire.len(), 16384, "the wire keeps the full raw text today");
        assert!(
            wire.ends_with('\\'),
            "the interior backslash survives today's lone-backslash verbatim rule"
        );
    }

    /// The gated `log.message` VALUE mapping keeps both backslashes
    /// verbatim (Literal branch, never Simple) — pinned above. probe_9c
    /// below pins the r3 cap boundary. This test pins the r2 baseline for
    /// the gated mapping form.
    #[test]
    fn probe_9b_log_message_value_double_backslash_today() {
        let lookup = |name: &str| (name == "NAME").then(|| "a\\\\b".to_string());
        let interpolated = interpolate(
            &doc("log:\n          message:\n            value: '${env:NAME}'"),
            &lookup,
        );
        let routes =
            crate::yaml::parse_yaml_to_declarative(&interpolated).expect("declarative parse");
        match &routes[0].steps[0] {
            crate::model::DeclarativeStep::Log(def) => match &def.message {
                ValueSourceDef::Literal(camel_api::value::Value::String(s)) => {
                    println!(
                        "PROBE probe_9b_log_message_value_double_backslash_today\n  substituted: Literal({s:?}) (never reaches Simple)"
                    );
                    assert_eq!(
                        s, "a\\\\b",
                        "the literal-branch log.message keeps BOTH backslashes verbatim"
                    );
                }
                other => panic!("expected Literal string, got {other:?}"),
            },
            other => panic!("expected Log step, got {other:?}"),
        }
    }

    // ── Probe 5: which callers of `bare_string_value_source` reach the
    //    literal branch. Two call sites exist (yaml.rs `literal_value_source`
    //    for bare set_body/transform values; the `parse_value_source` literal
    //    arm for every `value:`-style position). The inventory drives each
    //    authored position with (a) a substituted no-slot value → Literal,
    //    (b) authored slot text → Expression, and logs the class. Nested
    //    object/array leaves arrive inside Literal and are never gated.

    fn lowered_class(doc_text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
        let interpolated = interpolate(doc_text, lookup);
        let routes =
            crate::yaml::parse_yaml_to_declarative(&interpolated).expect("declarative parse");
        assert_eq!(routes.len(), 1, "one route");
        let describe = |value: &ValueSourceDef| match value {
            ValueSourceDef::Literal(v) => format!("Literal({v})"),
            ValueSourceDef::Expression(expr) => {
                format!("Expression(simple, {:?})", expr.source)
            }
            _ => "other".to_string(),
        };
        match &routes[0].steps[0] {
            crate::model::DeclarativeStep::SetBody(def) => describe(&def.value),
            crate::model::DeclarativeStep::SetHeader(def) => {
                format!("set_header[{}] {}", def.key, describe(&def.value))
            }
            crate::model::DeclarativeStep::SetProperty(def) => {
                format!("set_property[{}] {}", def.key, describe(&def.value))
            }
            crate::model::DeclarativeStep::Log(def) => {
                format!("log.message {}", describe(&def.message))
            }
            other => panic!("unexpected step {other:?}"),
        }
    }

    #[test]
    fn probe_5_gate_caller_inventory() {
        let plain = |name: &str| (name == "NAME").then(|| "plain".to_string());

        let cases: Vec<(&str, String)> = vec![
            (
                "set_body bare string (literal_value_source)",
                doc("set_body: '${env:NAME}'"),
            ),
            (
                "transform bare string (literal_value_source)",
                doc("transform: '${env:NAME}'"),
            ),
            (
                "set_body value-wrapper (parse_value_source literal arm)",
                doc("set_body:\n          value: '${env:NAME}'"),
            ),
            (
                "set_header.value (parse_value_source literal arm)",
                doc("set_header:\n          key: k\n          value: '${env:NAME}'"),
            ),
            (
                "set_property.value (parse_value_source literal arm)",
                doc("set_property:\n          name: p\n          value: '${env:NAME}'"),
            ),
            (
                "log.message.value mapping (parse_value_source literal arm)",
                doc("log:\n          message:\n            value: '${env:NAME}'"),
            ),
        ];
        println!("PROBE probe_5_gate_caller_inventory");
        for (label, doc_text) in &cases {
            println!(
                "  case: {label}\n    doc:\n{}",
                doc_text.replace('\n', "\n    ")
            );
            let substituted = lowered_class(doc_text, &plain);
            println!("    substituted plain value -> {substituted}");
        }

        // Probe finding (rc-luew6): a bare SEQUENCE under set_body never
        // reaches the literal arm — serde's positional seq visit captures it
        // as SetBodyConfig { value: e0, language: e1, .. } and the config
        // validation rejects it. Pinned: bare arrays are NOT literal bodies
        // through the YAML block-sequence shape today.
        let array_doc = doc("set_body:\n          - 'a'\n          - '${env:NAME}'");
        let err = crate::yaml::parse_yaml_to_declarative(&interpolate(&array_doc, &plain))
            .expect_err("bare sequence under set_body must fail config validation today");
        println!("  set_body bare sequence -> load error: {err}");
        assert!(
            err.to_string().contains("must be set together"),
            "expected the positional SetBodyConfig language/source rejection, got: {err}"
        );

        // Authored slot text gates to Expression at the same positions.
        let authored = lowered_class(&doc("set_body: 'Got ${header.h}'"), &|_| None);
        println!("  set_body bare string, authored slot -> {authored}");
        assert!(
            authored.starts_with("Expression"),
            "authored slot text must gate to Expression"
        );

        // Nested object leaf inside a value: subtree — Literal, never gated.
        let nested = lowered_class(
            &doc("set_body:\n          value:\n            msg: '${env:NAME}'"),
            &plain,
        );
        println!("  set_body value: nested object leaf -> {nested}");
        assert!(
            nested.starts_with("Literal"),
            "nested object literal strings stay literal (never gated)"
        );
    }
}
