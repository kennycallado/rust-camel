//! Contract tests for trusted `${...}` substitution (rc-luew6 won't-fix
//! ruling 2026-12-27; ADR-0032).
//!
//! Route-source substitution is trusted operator configuration. Substituted
//! text is template-active and reaches the Simple template gate byte-for-byte
//! like authored text at the same position: substitution carries no
//! provenance into the gate. A substituted `${...}` token is therefore a
//! template slot. The escaped `env:`/`arg:` tokens (`$${env:X}` /
//! `$${arg:X}`) yield literal `${env:X}` / `${arg:X}` text, which the gate
//! treats as a `lang:` slot in template-gated positions.
//!
//! To keep a literal `${...}` in a template-gated position, the text has to
//! carry Simple's own `\${` escape: in a route file the author writes
//! `\$${env:NAME}` (the env pass yields `\${env:NAME}` and Simple renders the
//! literal `${env:NAME}`), and inside an environment value the value author
//! writes `\${...}`. In a double-quoted YAML scalar the backslash is written
//! `\\`. Positions outside the template gate — endpoint URIs, route ids, and
//! `simple:` selectors — are verbatim: `$${env:NAME}` already yields the
//! literal `${env:NAME}` there, and an added backslash stays in the value.
//!
//! These contract tests drive the real pipeline: the landed
//! `camel-language-simple` template decoder, the `env_interpolation` tree
//! walk, and the `yaml.rs` `${}` value gate. The imported probes characterize
//! existing behavior and the `pin_*` tests pin the ruled escape contract.
//! Explicit `language:`/`source:` remains an alternative for a literal.
//!
//! Known limitation: default capture in `${env:N:-default}` stops at the
//! first `}`; a default containing `\${...}` splits across the authored
//! brace (`probe_3_default_with_authored_escape_unset_selects_split_token`
//! and `probe_3b_default_with_authored_escape_lookup_selected`).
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
    /// fixtures throughout).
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

    // ── Probe 1: route-file `$${header.h}` — the env pass turns `$$` into `$`
    //    so Simple receives the whole slot `${header.h}` and the wire keeps
    //    the native value B.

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
    /// (to: URI, route id, expression selector) appear verbatim and must stay
    /// byte-identical under the trusted-substitution contract.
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

    #[tokio::test]
    async fn pin_author_escape_env_token_renders_literal() {
        let input = "\\$${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "B".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("pin 1: quiet parse of interpolated document");
        assert_eq!(routes.len(), 1, "one route");
        let source = match &routes[0].steps()[0] {
            BuilderStep::DeclarativeSetBody { value } => match value {
                ValueSourceDef::Expression(expr) => {
                    assert_eq!(
                        expr.language, "simple",
                        "pin 1: lowered value must select the Simple language"
                    );
                    expr.source.clone()
                }
                other => panic!("pin 1: expected Expression, got {other:?}"),
            },
            other => panic!("pin 1: expected DeclarativeSetBody, got {other:?}"),
        };
        assert_eq!(
            source, "\\${env:NAME}",
            "pin 1: env pass yields one backslash before the literal token"
        );
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("pin 1: Simple must compile and evaluate the escaped token");
        assert_eq!(
            wire, "${env:NAME}",
            "pin 1: Simple renders the literal env token"
        );
    }

    #[tokio::test]
    async fn pin_env_value_simple_escape_renders_literal() {
        let input = "${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "x\\${foo}y".to_string());
        let interpolated = interpolate(&doc(&format!("set_body: '{input}'")), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("pin 2: quiet parse of interpolated document");
        assert_eq!(routes.len(), 1, "one route");
        let source = match &routes[0].steps()[0] {
            BuilderStep::DeclarativeSetBody { value } => match value {
                ValueSourceDef::Expression(expr) => {
                    assert_eq!(
                        expr.language, "simple",
                        "pin 2: lowered value must select the Simple language"
                    );
                    expr.source.clone()
                }
                other => panic!("pin 2: expected Expression, got {other:?}"),
            },
            other => panic!("pin 2: expected DeclarativeSetBody, got {other:?}"),
        };
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("pin 2: loads/compiles without an unrecognized token error");
        assert_eq!(
            wire, "x${foo}y",
            "pin 2: Simple renders the simple-escaped value as a literal"
        );
    }

    #[tokio::test]
    async fn pin_author_escape_bare_log_renders_literal() {
        let input = "\\$${env:NAME}";
        let lookup = |name: &str| (name == "NAME").then(|| "B".to_string());
        let interpolated = interpolate(&doc(&format!("log: '{input}'")), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("pin 3: quiet parse of interpolated document");
        assert_eq!(routes.len(), 1, "one route");
        let source = match &routes[0].steps()[0] {
            BuilderStep::DeclarativeLog { message, .. } => match message {
                ValueSourceDef::Expression(expr) => {
                    assert_eq!(
                        expr.language, "simple",
                        "pin 3: lowered log message must select the Simple language"
                    );
                    expr.source.clone()
                }
                other => panic!("pin 3: expected log message Expression, got {other:?}"),
            },
            other => panic!("pin 3: expected DeclarativeLog, got {other:?}"),
        };
        assert_eq!(
            source, "\\${env:NAME}",
            "pin 3: env pass yields one backslash before the literal token"
        );
        let wire = simple_wire(&source, None)
            .await
            .expect("pin 3: Simple must compile and evaluate the log source");
        assert_eq!(
            wire, "${env:NAME}",
            "pin 3: Simple renders the literal env token"
        );
    }

    #[tokio::test]
    async fn pin_author_escape_double_quoted_yaml() {
        let step = "set_body: \"\\\\$${env:NAME}\"";
        let lookup = |name: &str| (name == "NAME").then(|| "B".to_string());
        let interpolated = interpolate(&doc(step), &lookup);
        let routes = parse_yaml_for_probe(&interpolated, &ScriptLoadContext::new(None))
            .expect("pin 4: quiet parse of interpolated document");
        assert_eq!(routes.len(), 1, "one route");
        let source = match &routes[0].steps()[0] {
            BuilderStep::DeclarativeSetBody { value } => match value {
                ValueSourceDef::Expression(expr) => {
                    assert_eq!(
                        expr.language, "simple",
                        "pin 4: lowered value must select the Simple language"
                    );
                    expr.source.clone()
                }
                other => panic!("pin 4: expected Expression, got {other:?}"),
            },
            other => panic!("pin 4: expected DeclarativeSetBody, got {other:?}"),
        };
        let wire = simple_wire(&source, Some("B"))
            .await
            .expect("pin 4: Simple must compile and evaluate the double-quoted YAML source");
        assert_eq!(
            wire, "${env:NAME}",
            "pin 4: double-quoted YAML backslash escape renders the literal env token"
        );
    }
}
