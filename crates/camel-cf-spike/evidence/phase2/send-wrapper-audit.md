# Soundness audit: `worker` 0.9.0 `Send` helpers as a Worker-adapter confinement tool

Scope: read-only. Pins from `Cargo.lock`: worker/worker-sys/worker-macros 0.9.0, wasm-bindgen 0.2.130, js-sys 0.3.107, wasm-bindgen-futures 0.4.80 (thin re-export of `js_sys::futures`), no `send_wrapper` crate.
Sources: `~/.cargo/registry/src/index.crates.io-*/…`. Tags: **[VERIFIED-SOURCE]** read in the pinned source, GitHub API or docs; **[VERIFIED-PROBE]** compiled by me in `/tmp/nix-shell.NjevDk/opencode/cf2/probe` (x86_64, `cargo check --offline`, separate target dir; nothing in the repo touched); **[INFERENCE]** my reasoning.
`wasm32-unknown-unknown` is NOT installed in this shell (only `wasm32-wasip2`, `x86_64`), so no wasm32 compile probe was run. No `RUSTFLAGS=+atomics` probe was run (needs nightly build-std).

Paths below: `W`=worker-0.9.0, `WS`=worker-sys-0.9.0, `WM`=worker-macros-0.9.0, `WB`=wasm-bindgen-0.2.130, `JS`=js-sys-0.3.107.

---------------------------------------------------------------------
## 1. Exact definitions and every `unsafe impl`

### 1.1 `worker::send` (`W/src/send.rs`) [VERIFIED-SOURCE]
No `cfg` anywhere in the file. `lib.rs:282` is a bare `pub mod send;`.
```rust
// send.rs:23-31
#[pin_project] pub struct SendFuture<F> { #[pin] inner: F }
impl<F> SendFuture<F> { pub fn new(inner: F) -> Self { Self { inner } } }
// send.rs:36-37
unsafe impl<F> Send for SendFuture<F> {}
unsafe impl<F> Sync for SendFuture<F> {}
// send.rs:55-71   blanket: ANY Future gets .into_send()
impl<F, T> IntoSendFuture for F where F: Future<Output = T> {
    fn into_send(self) -> SendFuture<Self> { SendFuture::new(self) } }
// send.rs:82-86
pub struct SendWrapper<T>(pub T);
unsafe impl<T> Send for SendWrapper<T> {}
unsafe impl<T> Sync for SendWrapper<T> {}
// + safe Deref/DerefMut/Clone/Default/Debug/Display, send.rs:88-129
```
- Bounds: **no bound at all on `F`/`T`** (not even `'static`). No thread-id capture, no assert, no `Drop` check. Not `send_wrapper`-style. It is an unconditional lie.
- The doc comment states the whole safety argument: *"Workers is guaranteed to be single-threaded, so it is safe to wrap any type with `Send` and `Sync` traits."* (send.rs:3-4)
- `SendFuture::new`, `.into_send()`, `SendWrapper::new` are **safe** fns. Anyone can mint a `Send` future from an `Rc` on any target.
- Inside worker itself, the only users of `SendFuture`/`SendWrapper` are crypto.rs:42, rate_limit.rs:30, websocket.rs:465, secret_store.rs:15/31/66, ai.rs:27/123. `Fetch::send` (global.rs) is NOT wrapped, so `Fetch::send()` returns a `!Send` future (see 1.4).

### 1.2 `#[worker::send]` expansion (`WM/src/send.rs:1-27`, `WM/src/lib.rs:139-141`) [VERIFIED-SOURCE]
```rust
quote! { #(#attrs)* #vis #sig { worker::send::SendFuture::new(async { #(#stmts)* }).await } }
```
- It only calls the safe `SendFuture::new`. **The expansion contains no `unsafe` token and no `#[allow]`.**
- Hard-codes the path `worker::send::…`, so the user crate must depend on `worker` under that name.
- Wraps the body in a non-`move` `async` block and `.await`s inside the original `sig`, so `sig` must be `async fn`. [INFERENCE] It does not compose with an inner method attribute under `#[async_trait]`. `async_trait` rewrites the method to a non-async `fn -> Pin<Box<dyn Future+Send>>`, and `.await` would then sit in a non-async fn. Calling `SendFuture::new(..).await` explicitly in the body avoids this. The probe in 1.5 does exactly that.

### 1.3 Every `unsafe impl Send/Sync` [VERIFIED-SOURCE; `grep -rn "unsafe impl"`]
**worker-macros: none. worker-sys: exactly one** (`WS/src/types/fetcher.rs:30-31`, `Fetcher`). worker (all unconditional, no `cfg(target_arch)`/`cfg(feature)` gate except where the whole module is feature-gated, i.e. `d1`):

| file:line | type |
|---|---|
| send.rs:36-37, 85-86 | `SendFuture<F>`, `SendWrapper<T>` (generic, any T) |
| env.rs:26-27 | `Env` |
| context.rs:17-18 | `Context` |
| request.rs:31-32 | `Request` |
| http/body.rs:21-22, http/redirect.rs:9-10 | `Body`, `RequestRedirect` |
| kv/mod.rs:42-43, 213-214 | `KvStore`, `KvError` |
| d1/mod.rs:35-36, 130-131 | `D1Database`, `D1DatabaseSession` (feature `d1`) |
| durable.rs:47-48, 89-90 | `Stub`, `ObjectNamespace` |
| queue.rs:326-327 | `Queue` |
| websocket.rs:30-31, 49-50 | `WebSocketPair`, `WebSocket` |
| socket.rs:128-129, 373-374 | `Socket`, `UdpSocket` |
| sql.rs:184-185, 248-249 | `SqlStorage`, `SqlCursor` |
| container.rs:49-50 | `Container` |
| hyperdrive.rs:9-10 | `Hyperdrive` |
| secret_store.rs:18-19 | `SecretStore` |
| ai.rs:144-145 | `Ai` |
| analytics_engine.rs:11-12, rate_limit.rs:20-21, version.rs:8-9, abort.rs:44-45 | `AnalyticsEngineDataset`, `RateLimiter`, `WorkerVersionMetadata`, `AbortSignal` |
| cf.rs:16-17, 298-299 | `Cf`, `CfResponseProperties` |

- `Bucket` (R2), `Response`, `Fetch`, `Headers` have no manual impl. [INFERENCE] They are `Send` only via auto-traits over `JsValue` (see 2).
- **None is gated on `target_arch = "wasm32"`. All are unconditional.** [VERIFIED-SOURCE] `grep target_arch` over worker/worker-sys/worker-macros finds only `socket.rs:466 #[cfg(all(test, target_arch = "wasm32"))]`.
- **They compile and are usable on native x86_64** [VERIFIED-PROBE]. A `#![forbid(unsafe_code)]` crate on x86_64 compiled these without errors:
  `assert_send::<worker::Env>()`, `Request`, `Fetcher`, `kv::KvStore`, `js_sys::Promise`, `JsValue`, and `SendWrapper<Rc<u8>>`.
  The `extern "C"` imports on non-wasm are stubs that `panic!("function not implemented on non-wasm32 targets")` (`WB/src/lib.rs:108-122`), so JS-touching calls panic at runtime on native. But the **`Send` lie is fully in force at the type level** (`SendWrapper<Rc<_>>: Send` on native, so safe code can send an `Rc` to another thread). That is a real safe-code soundness hole for any crate that links the module into a threaded native build.
- `Cargo.toml` of `worker` has no `[target.'cfg(…)'.dependencies]` split. The whole crate is a normal dependency (also compiled on native, probe: 27 s).

### 1.4 What is actually `!Send` in this stack [VERIFIED-SOURCE + VERIFIED-PROBE]
`JS/src/futures/mod.rs:162-164`:
```rust
pub struct JsFuture<T = JsValue, E = JsValue> { inner: Rc<RefCell<Inner<T, E>>> }
```
`Inner` holds `Option<Waker>` and `Closure`s (mod.rs:100-107). `JsFuture` is `!Send` because of the `Rc`. Probe: `Rc<RefCell<futures::Inner>> cannot be sent between threads safely` for both a bare `JsFuture` and an `#[async_trait] impl Producer` that does `worker::Fetch::Url(u).send().await` (global.rs:34 `JsFuture::from(promise).await`). **That `JsFuture` is the single `!Send` thing in the call path.** `Promise`, `Request`, `Response`, `Fetcher`, `Env` are `Send`-by-auto-trait or by worker's manual impls.

### 1.5 Probe: the safe-looking wrapper form needs no `unsafe` in our crate [VERIFIED-PROBE]
Under `#![forbid(unsafe_code)]` (x86_64) the following compiled, including a `#[worker::send]` fn:
```rust
#[async_trait] impl Producer for Adapter {          // Producer: Send+Sync, Send futures
    async fn send(&self, url:&str)->Result<u16,String>{
        let f = worker::Fetch::Url(url.parse().map_err(..)?);
        let r = SendFuture::new(f.send()).await.map_err(|e| e.to_string())?;   // <- only change
        Ok(r.status_code()) } }
#[worker::send] pub async fn via_macro(p: js_sys::Promise){ let _=JsFuture::from(p).await; }
```
Removing the `SendFuture::new(..)` fails with E0277 (1.4).

---------------------------------------------------------------------
## 2. wasm-bindgen 0.2.130 `JsValue` and friends

[VERIFIED-SOURCE] `WB/src/lib.rs:182-196`:
```rust
pub struct JsValue { idx: u32, _marker: PhantomData<*mut u8> /* not at all threadsafe */ }
#[cfg(not(target_feature = "atomics"))] unsafe impl Send for JsValue {}
#[cfg(not(target_feature = "atomics"))] unsafe impl Sync for JsValue {}
```
- Without `atomics`: `JsValue: Send + Sync`. Every imported JS type (`extern "C" { type X; }`, `js_sys::*`, `web_sys::*`) wraps a `JsValue` and is `Send` by auto-trait. This is the same cfg that wasm-bindgen's own `ThreadLocalWrapper` uses (`WB/src/rt/mod.rs:138-144`), plus `LazyLock` (rt/mod.rs:241-245, atomics-only). Note this is on **all targets without the `atomics` target feature**, not only wasm32. x86_64 never has `target_feature="atomics"` (wasm-only feature), so on native `JsValue: Send`.
- With `atomics` (threads/shared memory build, nightly `-Zbuild-std`, `-C target-feature=+atomics`): the `unsafe impl` disappears and `JsValue` falls back to `!Send` via `PhantomData<*mut u8>`. wasm-bindgen then switches to genuinely thread-aware internals: `HEAP_SLAB` becomes `#[thread_local]` (`WB/src/externref.rs:149-151`: "Management of `externref` is always thread local since an `externref` value can't cross threads in wasm") and `js_sys::futures::task` uses `multithread.rs` + `wait_async_polyfill.rs` (task/mod.rs:3-10).
- **`JsFuture`/`futures::Inner` are `!Send` in this version in both modes** (Rc). Nothing in wasm-bindgen makes them `Send`. (The `waker` in `task/singlethread.rs:109-115` is a deliberate Rc-based "safely lie" Waker, whose comment states the single-thread argument.)
- Failure modes under atomics:
  - wasm-bindgen's own: **compile-time** (code that needs `JsValue: Send` stops compiling). This is the good, fail-closed behaviour.
  - `worker` 0.9.0: **silent**. Its ~40 unconditional `unsafe impl Send/Sync` (1.3) and `SendFuture`/`SendWrapper` do not mention `atomics`. `grep -rn "atomics\|compile_error\|ThreadId"` in worker/worker-sys finds nothing (only a `into_compile_error` helper in macros, unrelated). So under `+atomics`, `Env`, `KvStore`, `SendFuture<JsFuture>`… stay `Send`, and the thread-locality of the externref slab is violated at runtime. This is genuine UB territory (memory/heap-table corruption), though only in a build config Workers does not support (below).
- Workers does not support wasm threads: spike evidence `crates/camel-cf-spike/evidence/cloudflare-facts.md:52` quoting CF docs: each Worker "in a single thread", "Threading is not possible in Workers". Rust `std::thread::spawn` panics on `wasm32-unknown-unknown` (facts:33). [VERIFIED-SOURCE, via the spike's evidence file]
- Provenance of the 0.2.130 `cfg(not(atomics))` impl: wasm-bindgen PR #4770 "Support `unsafe-single-threaded-traits` configuration" (guybedford) was **closed unmerged on 2026-02-25** after objections from maintainer daxpedda (libraries would start relying on `Send` and become incompatible with `atomics`; "the fact that `JsValue` isn't `Send+Sync` gives users pause"). The pinned 0.2.130 source nevertheless carries the `cfg(not(atomics))` impl; I could not locate the merged PR that introduced it, nor a CHANGELOG entry (CHANGELOG line 4850 still reads "The `JsValue` type is no longer considered `Send`", a 2018 entry from PR #955). So: stability of this impl across wasm-bindgen minor versions is **[UNVERIFIED]**; it is present in 0.2.127, .129, .130 on disk [VERIFIED-SOURCE]. A pin (`=0.2.130` or lock) is advisable if relied upon.

---------------------------------------------------------------------
## 3. Safety invariants required

For `SendFuture` / `SendWrapper` / worker's `unsafe impl`s to be sound, ALL of these must hold [INFERENCE, from sources]:
1. **Single OS thread / no shared-memory Wasm** for the whole process lifetime. (`atomics` off; no `SharedArrayBuffer` memory.) Workers guarantees this today (CF docs via facts:52).
2. A `JsValue` (or anything holding one, including `Rc` inside `JsFuture`) is never touched from a thread other than the one that owns the JS heap/externref table. Trivially true with 1.
3. The wrapped `F`/`T` is genuinely thread-confined, not just "JS-ish". `SendWrapper<T>` accepts any `T`, so a non-JS `Rc`, `MutexGuard` (`!Send` for pthread reasons), thread-locals, etc. is also laundered. This is the only property that is a *project-code* obligation, not a platform one.
4. The code is never compiled to a threaded native target. Nothing in worker enforces it (1.3).

Runtime checks: **none**. No `ThreadId` captured, no panic on wrong-thread `Deref`, no check in `Drop`. `SendWrapper` is *not* the `send_wrapper` crate (which stores `ThreadId` and panics/aborts on wrong-thread deref/drop). This is an unconditional unsafe.
Drop on another thread: with 1 satisfied, no other thread exists, so moot. Under atomics it would free an externref index into a different thread's slab (`WB/src/externref.rs:149`) with no detection.

---------------------------------------------------------------------
## 4. Can wrapped JS objects escape the request context?

[VERIFIED-SOURCE] CF doc (`workers/observability/errors/`, fetched 2026-12-04): *"Cannot perform I/O on behalf of a different request. I/O objects (such as streams, request/response bodies, and others) created in the context of one request handler cannot be accessed from a different request's handler."* Also `how-workers-works`: isolates are reused and may be evicted, so don't keep mutable state in global scope. Spike facts:129-130 corroborate that Rust `static`/`thread_local!`/`OnceCell` live as long as the Wasm instance.

- **Can a `Send`-wrapped JS object be stored in a `static`/`thread_local!`/`OnceCell`/registry and reused by a later request?** Yes, the type system allows it (it is `Send+Sync`; `thread_local!` needs neither). Even without any wrapper, a `Env`/`KvStore`/`Request` is already `Send+Sync` in worker 0.9.0, so it can be stored. The spike itself keeps a `thread_local! CACHE` of `BoxProcessor` across requests (`crates/camel-cf-spike/src/lib.rs:11-14`). That is fine while the cached value contains only Rust data.
- **Failure mode if a request-scoped I/O object (Request/Response body, stream, `Socket`, fetch promise) is used by a later request:** runtime **JS exception** from workerd (`Cannot perform I/O on behalf of a different request`), surfacing as an `Err(JsValue)`/rejected promise. A promise created in request A may also never settle for B ("The script will never generate a response"). [INFERENCE for the second effect; the first is documented]. **That is a logic/runtime error, not memory unsafety.** The JS object stays alive (GC-rooted by the externref slab) and the Rust side holds a valid index. [INFERENCE]
- **Binding objects** (`env.kv`, `Fetcher`, `Env` itself) are, per CF design, reusable across requests (`env` is global in module Workers); the restriction is on request-bound I/O. [INFERENCE from CF docs; stated here to avoid over-claiming. Exact object-by-object behaviour was not tested.]
- What stays memory-safe in the wasm32/non-atomics case: all accesses happen on one thread; `RefCell`/`Rc` dynamic checks still apply. Sync-lie only matters if two threads exist. [INFERENCE]
- A `SendFuture` is **not** cancelled/cleaned by Rust `Drop`. Dropping `SendFuture<JsFuture>` leaves the JS promise running and the callbacks leaked until settlement (js-sys comment in `JsFuture::from`: "Ideally we'd have a way to cancel the callbacks… We don't have that"). Any registry that outlives the request and holds `SendFuture`s keeps JS promises/Rc alive.

Net: for rust-camel on Workers, escape is a **runtime/logic hazard** (rejects the exchange, leaks), which a `CamelError` path can absorb, **provided** the invariants of section 3 hold. It becomes memory-unsafe only in a threaded Wasm or native build (section 1.3/2).

---------------------------------------------------------------------
## 5. What the wrapper does to the project's Send/Sync contracts

Repo facts [VERIFIED-SOURCE]: `Processor: Service<Exchange,…> + Clone + Send + Sync + 'static` (`crates/camel-api/src/processor.rs:15-17`); `BoxProcessor = tower::util::BoxCloneSyncService` (processor.rs:51), whose `new()` requires `S::Future: Send + 'static` (tower-0.5.3 `util/boxed_clone_sync.rs:30,43`); `#[async_trait]` appears in 300 files under `crates/` (default Send futures).

If an adapter `Producer::send` does `SendFuture::new(js_future).await` inside `#[async_trait]` (probe 1.5):
- The async_trait future `Pin<Box<dyn Future + Send + 'a>>` is satisfied because the only `!Send` state held across `.await` (the `JsFuture`/`Fetch::send()` future) sits inside `SendFuture<_>`, which is `Send` by `unsafe impl`. Everything else held across awaits must itself be `Send` (e.g. `&self`, `String`).
- `Send + Sync` of the adapter struct is satisfied only if its fields are `Send+Sync`: `Env`, `Fetcher`, `KvStore`… already are in 0.9.0 (1.3). No wrapper needed for the fields; wrapper is only for the future. (If PR #861 merges, the manual impls go away and `Send` flows from `JsValue` automatically.)
- `Producer: Send+Sync`, `Processor: Clone+Send+Sync+'static`, `BoxProcessor`'s `S::Future: Send`: all satisfied.

Project-code obligations:
- `.into_send()`/`SendFuture::new(..)` or `#[worker::send]` **must appear in our adapter crate**. The macro-generated code is `SendFuture::new(async{..}).await` (1.2); it contains **no `unsafe` and no `unsafe` lint-relevant tokens**.
- Probe 1.5: `#![forbid(unsafe_code)]` + `SendFuture` + `#[worker::send]` **compile** [VERIFIED-PROBE]. Hence `forbid(unsafe_code)` in the adapter stays valid; the `unsafe impl` lives in the dependency.
- Repo lint posture [VERIFIED-SOURCE]:
  - `grep unsafe_code` over `*.rs`/`*.toml`/`*.md`: **no `forbid(unsafe_code)`/`deny(unsafe_code)` anywhere** (only a mention in an archived openspec task). `[workspace.lints.rust]` (Cargo.toml:346-349) sets only `unused_must_use`, `unused_imports`, `dead_code`.
  - `cargo xtask lint-unsafe-safety` (`scripts/xtask/src/main.rs:95,412,2680-3135`, ADR-0091 §4) is **lexical**: it walks workspace `*.rs` (skips `target`, `.worktrees`, `.git`, test files) and requires a `SAFETY:` comment on each `unsafe {}`/`unsafe fn` token (allowlist is empty). It does **not** see dependency sources (`~/.cargo`), nor tokens produced by macro expansion, nor does it look at `unsafe impl` lines in its Block/Fn model [INFERENCE: its `UnsafeKind` has only `Block` and `Fn`; the existing `unsafe impl Send for XPathExpression` in `crates/languages/camel-language-xpath/src/lib.rs:65-68` carries a SAFETY comment anyway].
  - So neither `#[worker::send]` nor `SendFuture::new` trips any existing gate. Conversely, the repo has **no mechanical gate that would catch a dependency's `unsafe impl Send`**; confinement would need a new check (e.g. `cargo xtask lint-component-deps`-style allowlist: only the adapter crate may name `worker::send`).
- Precedent: the repo already has 6 project-authored `unsafe impl Send/Sync` (`camel-language-xpath/src/lib.rs:65-68`, audited, SAFETY-commented), so "no project-authored unsafe impl" is an aspirational constraint for this change, not an existing invariant.

---------------------------------------------------------------------
## 6. Upstream status [VERIFIED-SOURCE: GitHub pages/API fetched 2026-12-04]

- **workers-rs PR #861 "Deprecate SendWrapper and #[worker::send] — JsValue is now Send"** (guybedford): **still open, no reviews**. Last force-push 2026-02-25. Claims: remove all `unsafe impl Send/Sync` on worker types; wrap internal `JsFuture` with `SendFuture` so every public async method returns `Send`; deprecate `SendWrapper` and `#[worker::send]`; "`send::SendFuture` is still available if you work with `JsFuture` directly". CodSpeed bot: -10.6% e2e on its bench. An earlier PR comment from a user (WERDXZ) wants the `send` module retained for downstream. Not in 0.9.0 (the on-disk 0.9.0 still has all `unsafe impl`s, and `Fetch::send` unwrapped).
- **workers-rs PR #784 "Feat: Marked SendFuture and SendWrapper as unsafe types"**: open (proposes making construction `unsafe`; would be an API break; any `SendFuture::new` in our code would then require `unsafe` in OUR crate and trip `forbid(unsafe_code)`/lint-unsafe-safety). Relevant risk for a future bump.
- **workers-rs issue #485** (opened 2024-03-20; `Rc<RefCell<Inner>> cannot be sent between threads safely` under axum): open. Maintainer (kflansburg) acknowledges the approach is a hack ("given the hack we are using"); alternatives named in-thread: the `#[worker_route_compat]`/`spawn_local` + `oneshot` pattern (axum-cloudflare-adapter), i.e. design (a) below.
- **No soundness-labelled issue against `SendFuture`** found (GitHub search `SendFuture unsound`: 0 hits). The `unsafe impl`-ness is the known, documented trade-off, not a filed bug.
- **wasm-bindgen PR #4770** (unsafe-single-threaded-traits): closed unmerged 2026-02-25; maintainer objection = libraries relying on `Send` become `atomics`-incompatible; an alternative `js_arc` crate (closure-shipping to the owning thread) was suggested in-thread. See 2 for the current state in 0.2.130.

---------------------------------------------------------------------
## 7. Alternatives that need no Send wrapper

### (a) `spawn_local` + `oneshot`: the JS future never crosses the Send boundary
Probe [VERIFIED-PROBE, x86_64, `#![forbid(unsafe_code)]`, tokio `sync` only]:
```rust
#[async_trait] impl Producer for Chan {
  async fn send(&self, url:String)->Result<u16,String>{
    let (tx, rx) = oneshot::channel::<Result<u16,String>>();
    spawn_local(async move {                      // F: Future<Output=()> + 'static, NOT Send (js-sys futures/mod.rs spawn_local)
        let res = async { let r = worker::Fetch::Url(url.parse()..?).send().await..?; Ok(r.status_code()) }.await;
        let _ = tx.send(res); });
    rx.await.map_err(|_| "task dropped".to_string())? } }
```
- Compiles; the `async_trait` future holds only `oneshot::Receiver<Result<u16,String>>` (`Send` iff `T: Send`). No `unsafe`, no `worker::send`, no `unsafe impl`.
- Soundness: sound **without** any single-thread assumption for the JS part: the `!Send` future is created and polled only inside the local task, which by construction runs on the thread that owns the JS heap. If the type is ever built where `JsValue: !Send` (atomics), it still compiles *iff* only Rust-owned `Send` data crosses the channel: ship `String`/`Bytes`/headers/status in and out, **not** `JsValue`/`Response`. **If a `JsValue`-bearing `T` is used, atomics would make it fail to compile (fail-closed) instead of silently unsound.**
- tokio `sync::oneshot` is executor-agnostic and `sync` is in tokio's documented wasm feature list (spike facts:72). The waker is wasm-bindgen's Rc `Task` waker (task/singlethread.rs:109-115), woken on the same thread. [INFERENCE for runtime behaviour; only compile-tested here since `wasm32-unknown-unknown` is not installed]
- Costs / caveats:
  - Cancellation does not propagate. Dropping the caller future drops `rx`; the local task and the JS `fetch` keep running. Mitigation: in the local task `select` between `tx.closed()` (`tokio/sync/oneshot.rs:727`) and the fetch, and call `Fetch::send_with_signal(&AbortSignal)` (global.rs:27) to abort. The `AbortController` stays inside the local task, so it never needs to be `Send`. [INFERENCE]
  - `spawn_local` is not tied to `waitUntil`; per CF docs and spike facts:87, an un-awaited/un-`waitUntil`ed task can be cancelled when the invocation ends. In (a) the caller awaits `rx` inside the request, so the invocation stays alive. For deliberate fire-and-forget outliving the handler, use `Context::wait_until` (`W/src/context.rs:38-50`, requires only `'static`, not `Send`).
  - One extra task + channel per call, and an extra error-mapping layer ("task dropped" when the local task panics-aborts or is cancelled). A panic in the local task traps the whole instance either way (`panic=abort`; spike REPORT:216).
  - Per-adapter boilerplate. A small generic helper `fn run_local<T: Send+'static>(fut: impl Future<Output=T> + 'static) -> impl Future<Output=T> + Send` can be written entirely in safe code with this pattern (it is exactly `SendFuture`'s purpose without the `unsafe`). [INFERENCE: signature compiles because `Receiver<T>: Send` for `T: Send`. The helper itself was not compiled.]

### (b) Run the whole pipeline `!Send` (LocalSet-style)
[VERIFIED-SOURCE for cost drivers] `Processor` requires `Send+Sync+Clone+'static`; `BoxProcessor` (`BoxCloneSyncService`) requires `S::Future: Send+'static`; 300 files under `crates/` use `#[async_trait]` (Send by default). Making futures `!Send` means `#[async_trait(?Send)]` everywhere, a parallel `LocalProcessor` hierarchy or generic `Send`-ness parameter, and duplicate builders/registries. The spike's main finding (one engine, no duplication; REPORT.md:14) would be lost. **Prohibitive**; rejected. [INFERENCE on effort]

### (c) `futures::channel::oneshot`, with JsValue already `Send`
- Under non-atomics, a `Promise` and its resolved `JsValue` are `Send` (2), so the *result* of a promise can cross a channel as a plain `Send` value. Only `JsFuture` (Rc) cannot. A bridge: create `JsFuture::from(promise)` **inside** a `spawn_local` task and `tx.send(result)` the `Result<JsValue,JsValue>`; the Send side awaits `rx`. This is (a) with `T = Result<JsValue,JsValue>`.
- Nuance: `Promise` itself being `Send` does not matter; the future wrapper does. `futures::channel::oneshot` and `tokio::sync::oneshot` are equivalent here; the repo already builds tokio `sync`; `futures-channel` is already a worker dependency.
- Prefer converting to Rust-owned data inside the local task (so the bridge does not depend on the `JsValue: Send` impl at all).

### (d) `worker::Fetch` future directly vs wrapping
- Direct `.await` in `#[async_trait]`: does **not** compile (E0277, 1.4/probe), because `Fetch::send` (global.rs:18-24, 34) holds a `JsFuture` across its internal `.await`. It must be wrapped (`SendFuture::new(fetch.send())`), or run in a local task as in (a).
- If PR #861 merges, `Fetch::send` is expected to return an already-`Send` future (PR text); the wrapper then disappears from our code. Not available in 0.9.0.

---------------------------------------------------------------------
## Verdict

**Is `SendFuture` (or `#[worker::send]`) sound as a confinement tool?** Yes **only conditionally**: it is sound iff the build is single-threaded Wasm without the `atomics` target feature, so exactly on the `wasm32-unknown-unknown` Workers target as deployed today. Under those assumptions the single `!Send` object (`JsFuture`'s `Rc`) cannot be accessed concurrently, and the cross-request restriction is a runtime/logic error, not memory unsafety. [VERIFIED-SOURCE + INFERENCE]

**It is *not* self-guarding**: no thread-id check, no `atomics` `compile_error`, no bounds, no `cfg(target_arch)`; ~40 `unsafe impl Send/Sync` are unconditional; `SendWrapper<Rc<_>>: Send` on native x86_64 [VERIFIED-PROBE]. Under atomics or on a threaded native build it is silently unsound.

**Static confinement available** (all verified to be compatible with `#![forbid(unsafe_code)]` because neither `SendFuture::new` nor the macro expansion contains `unsafe`):
1. Make `worker` a `[target.'cfg(target_arch = "wasm32")'.dependencies]` entry of a dedicated adapter crate (e.g. `camel-platform-cloudflare` or the spike crate), with all code `#[cfg(target_arch="wasm32")]`, so native builds never even compile `worker::send`. [INFERENCE; the project already did the equivalent `cfg(target_arch)` gating for the engine in the spike, REPORT:14]
2. Optionally add `#[cfg(target_feature = "atomics")] compile_error!(..)` in the adapter crate, which closes the silent-unsound-under-atomics gap that `worker` itself leaves open. [INFERENCE; trivial to add]
3. Add an xtask/dependency check that `worker::send` is named only by that crate (no existing gate covers dependency `unsafe`; `lint-unsafe-safety` is lexical, workspace-only). [VERIFIED-SOURCE for gap]
4. Pin `worker =0.9.0` / `wasm-bindgen 0.2.130` (the `JsValue: Send` impl's provenance and #861/#784 outcomes are unsettled; #784 would make `SendFuture::new` `unsafe`).

**Is (a) preferable?** Yes, for this project's constraints: **design (a)/(c) — move owned `Send` data into a `spawn_local` task and await a `oneshot::Receiver` — is the better default.**
- It needs zero `unsafe` anywhere in the dependency chain's *use* (no `SendFuture`, no reliance on `JsValue: Send`), is fail-closed under `atomics` if any `JsValue` crosses, is independent of PR #861/#784 outcomes, and keeps all public traits `Send+Sync` + `#[async_trait]` unchanged. Compile-verified on x86_64 [VERIFIED-PROBE]; wasm32 runtime behaviour not exercised [INFERENCE].
- Price: one extra local task per JS call; **must** handle cancellation explicitly (`tx.closed()` + `AbortSignal`) and decide per call whether `ctx.wait_until` is needed to outlive the handler; the runtime may cancel un-awaited local tasks.
- Fallback if per-call task overhead or ergonomics hurts: a single adapter crate using `SendFuture::new(..)` at ≤ a handful of call sites, with items 1-4 above. This is acceptable as a *dependency-provided* wrapper only because all four invariants in section 3 are true on Workers; **not acceptable** if the adapter could ever compile on native or with threads.
- (b) (whole pipeline `!Send`) is rejected on cost.
