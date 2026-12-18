//! Task-local guard stack for inline direct dispatch (change
//! `direct-inline-dispatch`). Inline dispatch runs the consumer pipeline on
//! the producer's task, so a re-entrant chain of `direct:` calls shares one
//! stack: cycle detection and the nesting-depth limit live here, while hop
//! counting stays on the dispatcher in camel-core.

use std::cell::RefCell;
use std::future::Future;

use camel_api::branch_concurrency::{ChainLineage, current_chain};
use camel_component_api::CamelError;

/// Error text prefix for a re-entrant `direct:` endpoint name.
pub(crate) const CYCLE_ERROR_PREFIX: &str = "direct cycle detected";

/// Error text for exceeding the inline dispatch nesting limit.
pub(crate) const DEPTH_ERROR: &str = "direct inline dispatch depth limit (64) exceeded";

/// Maximum number of simultaneously active inline dispatch hops.
const MAX_INLINE_DEPTH: usize = 64;

tokio::task_local! {
    static INLINE_STACK: RefCell<InlineStack>;
}

#[derive(Default)]
struct InlineStack {
    active: Vec<ActiveHop>,
}

/// One active inline dispatch hop: the endpoint name plus the branch-chain
/// lineage of the caller that entered it.
struct ActiveHop {
    name: Box<str>,
    lineage: ChainLineage,
}

/// RAII marker for one hop on the inline dispatch stack.
///
/// Holds the owned endpoint name and the caller's lineage identity at enter
/// time, and removes that exact hop (name and lineage) on drop. It never
/// holds the `RefCell` borrow across an await, so the enclosing future stays
/// `Send`; own-identity removal also keeps the stack consistent under
/// out-of-order drops and overlapping sibling branches.
pub(crate) struct InlineGuard {
    name: Box<str>,
    lineage: ChainLineage,
}

impl Drop for InlineGuard {
    fn drop(&mut self) {
        // Never panic in Drop: an absent stack means the scope already ended.
        let _ = INLINE_STACK.try_with(|stack| {
            let mut stack = stack.borrow_mut();
            if let Some(pos) = stack
                .active
                .iter()
                .position(|hop| hop.name == self.name && hop.lineage == self.lineage)
            {
                stack.active.remove(pos);
            }
        });
    }
}

/// Marks one inline dispatch hop for `name`.
///
/// Must be called inside a `with_inline_stack` scope; outside one, the
/// task-local is absent and this returns a processor error instead of
/// panicking. Rejects re-entering a name whose active hop's lineage the
/// caller's chain covers (ancestor or own chain; sibling branches are not
/// cycles), and nesting deeper than [`MAX_INLINE_DEPTH`] counting only hops
/// the caller's chain covers.
pub(crate) fn enter(name: &str) -> Result<InlineGuard, CamelError> {
    INLINE_STACK
        .try_with(|stack| {
            let caller = current_chain();
            let mut stack = stack.borrow_mut();
            if stack
                .active
                .iter()
                .any(|hop| hop.name.as_ref() == name && caller.covers(&hop.lineage))
            {
                return Err(CamelError::ProcessorError(format!(
                    "{CYCLE_ERROR_PREFIX} re-entering direct:{name}"
                )));
            }
            let covered_hops = stack
                .active
                .iter()
                .filter(|hop| caller.covers(&hop.lineage))
                .count();
            if covered_hops >= MAX_INLINE_DEPTH {
                return Err(CamelError::ProcessorError(DEPTH_ERROR.into()));
            }
            stack.active.push(ActiveHop {
                name: name.into(),
                lineage: caller.clone(),
            });
            Ok(InlineGuard {
                name: name.into(),
                lineage: caller,
            })
        })
        .unwrap_or_else(|_| {
            Err(CamelError::ProcessorError(
                "direct inline dispatch entered outside a with_inline_stack scope".into(),
            ))
        })
}

/// Runs `fut` with the inline dispatch stack available, creating one only at
/// the outermost call (mirrors the `CANCEL_TOKEN` try_with/scope pattern).
/// A nested chain — dispatcher → producer → dispatch — therefore shares one
/// stack, while sequential non-nested calls each start fresh; cycles and
/// depth only exist within a nested chain.
pub(crate) async fn with_inline_stack<R>(fut: impl Future<Output = R>) -> R {
    if INLINE_STACK.try_with(|_| ()).is_ok() {
        fut.await
    } else {
        INLINE_STACK
            .scope(RefCell::new(InlineStack::default()), fut)
            .await
    }
}

#[cfg(test)]
mod tests {
    use camel_api::branch_concurrency::{ChainLineage, child_chain, current_chain};

    use super::*;

    fn active_hops() -> Vec<(Box<str>, ChainLineage)> {
        INLINE_STACK
            .try_with(|stack| {
                stack
                    .borrow()
                    .active
                    .iter()
                    .map(|hop| (hop.name.clone(), hop.lineage.clone()))
                    .collect()
            })
            .expect("test runs inside with_inline_stack")
    }

    #[tokio::test]
    async fn sibling_overlap_same_endpoint_succeeds() {
        with_inline_stack(async {
            child_chain(async {
                // Second sibling: its hop overlaps the first sibling's hop; its
                // scope ends here while the guard stays alive until dropped
                // outside this lineage.
                let second_guard =
                    child_chain(async { enter("X").expect("second sibling enters X") }).await;

                // First sibling: its scope stays open so its hop remains active
                // and re-entry can be checked in its own lineage.
                let first_guard = child_chain(async move {
                    let first_guard = enter("X").expect("first sibling enters X");
                    let first_lineage = current_chain();

                    // Outside the second sibling's lineage (its scope ended):
                    // its guard must remove its own hop, not ours.
                    drop(second_guard);

                    let hops = active_hops();
                    assert_eq!(
                        hops,
                        vec![(Box::<str>::from("X"), first_lineage)],
                        "exactly the first sibling's hop must remain"
                    );

                    let res = enter("X");
                    assert!(
                        matches!(
                            res,
                            Err(CamelError::ProcessorError(ref msg))
                                if msg.starts_with(CYCLE_ERROR_PREFIX)
                        ),
                        "re-entering X in the first sibling's own lineage must reject"
                    );
                    first_guard
                })
                .await;

                // A third fresh sibling is covered by neither active lineage.
                let third_guard =
                    child_chain(async { enter("X").expect("third sibling enters X") }).await;
                drop(third_guard);
                drop(first_guard);
            })
            .await;
        })
        .await;
    }

    #[tokio::test]
    async fn ancestor_reentry_is_still_cycle() {
        with_inline_stack(async {
            let _outer = enter("X").expect("outer chain enters X");
            let res = child_chain(async { enter("X") }).await;
            assert!(
                matches!(
                    res,
                    Err(CamelError::ProcessorError(ref msg))
                        if msg.starts_with(CYCLE_ERROR_PREFIX)
                ),
                "ancestor hop covers the child chain caller"
            );
        })
        .await;
    }

    #[tokio::test]
    async fn depth_counts_chain_hops_not_sibling_hops() {
        with_inline_stack(async {
            // A sibling branch holding 64 active hops of the same names.
            let sibling_guards: Vec<InlineGuard> = child_chain(async {
                (0..64)
                    .map(|i| enter(&format!("n{i}")).expect("sibling hop enters"))
                    .collect()
            })
            .await;

            // Our own branch lineage: sibling hops must not count toward depth.
            child_chain(async {
                let own_guards: Vec<InlineGuard> = (0..64)
                    .map(|i| enter(&format!("n{i}")).expect("own-chain hop enters"))
                    .collect();
                let res = enter("n64");
                assert!(
                    matches!(
                        res,
                        Err(CamelError::ProcessorError(ref msg)) if msg == DEPTH_ERROR
                    ),
                    "65th own-chain hop must hit the depth limit"
                );
                drop(own_guards);
            })
            .await;

            drop(sibling_guards);
        })
        .await;
    }

    #[tokio::test]
    async fn guard_rejects_cycle_immediately() {
        with_inline_stack(async {
            let _guard = enter("a").unwrap();
            let res = enter("a");
            assert!(matches!(
                res,
                Err(CamelError::ProcessorError(ref msg))
                    if msg.starts_with(CYCLE_ERROR_PREFIX)
            ));
        })
        .await;
    }

    #[tokio::test]
    async fn guard_rejects_depth_65() {
        with_inline_stack(async {
            let guards: Vec<InlineGuard> =
                (0..64).map(|i| enter(&format!("n{i}")).unwrap()).collect();
            let res = enter("n65");
            assert!(matches!(
                res,
                Err(CamelError::ProcessorError(ref msg)) if msg == DEPTH_ERROR
            ));
            drop(guards);
        })
        .await;
    }

    #[tokio::test]
    async fn guard_allows_64_and_unwinds() {
        with_inline_stack(async {
            let guards: Vec<InlineGuard> =
                (0..64).map(|i| enter(&format!("n{i}")).unwrap()).collect();
            assert_eq!(guards.len(), 64);
            for guard in guards.into_iter().rev() {
                drop(guard);
            }
            assert!(enter("a").is_ok());
        })
        .await;
    }

    #[tokio::test]
    async fn nested_calls_share_stack() {
        with_inline_stack(async {
            let _outer = enter("outer").unwrap();
            with_inline_stack(async {
                let res = enter("outer");
                assert!(matches!(
                    res,
                    Err(CamelError::ProcessorError(ref msg))
                        if msg.starts_with(CYCLE_ERROR_PREFIX)
                ));
            })
            .await;
        })
        .await;
    }

    // Compile-time Send proof (Task 3.2's producer future must cross a spawn
    // boundary through `with_inline_stack`). NOTE: task-locals do NOT cross
    // `tokio::spawn`, so the sharing test above must stay same-task — Send is
    // pinned here at the type level instead.
    #[test]
    fn with_inline_stack_future_is_send() {
        fn assert_send<F: Future + Send>(_: &F) {}
        let fut = with_inline_stack(async {});
        assert_send(&fut);
    }
}
