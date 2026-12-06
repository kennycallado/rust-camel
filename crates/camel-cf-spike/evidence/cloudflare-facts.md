# Rust async integration engine on Cloudflare Workers (`workers-rs`) — fact sheet

Fetched: **2026-12-03** (all URLs read that day). Read-only research; nothing was built or run.
Primary sources: developers.cloudflare.com (`.md` renders), github.com/cloudflare/workers-rs (`main` + releases API),
docs.rs/worker 0.9.0, crates.io API, npm registry, doc.rust-lang.org/rustc, rust-lang/rust `library/std` source, tokio source/issues.

Tags: **[STABLE-DOC]** = stated in current official docs/source as supported behaviour. **[EXPERIMENTAL-BETA]** = documented as experimental/beta/preview/unstable. **[UNVERIFIED]** = not confirmed in an official source (inference or absent from docs).
Sections marked **Inference** are mine, not documented.

## 0. Current versions (crates.io / npm, 2026-12-03)

| Item | Version | Source |
|---|---|---|
| `worker` | 0.9.0 (published 2026-11-11) | https://crates.io/api/v1/crates/worker |
| `worker-build` | 0.9.0 | https://crates.io/api/v1/crates/worker-build |
| `wasm-bindgen` | 0.2.130 (2026-10-30) | https://crates.io/api/v1/crates/wasm-bindgen |
| `tokio` | 1.54.1 | https://crates.io/api/v1/crates/tokio |
| `wrangler` (npm `latest`) | 4.170.0, engines `node >=22.12.0` | https://registry.npmjs.org/wrangler/latest |
| `miniflare` (npm `latest`) | 4.20260730.0; `beta` tag 5.20261129.0-beta | https://registry.npmjs.org/-/package/miniflare/dist-tags |
| `workerd` (npm `latest`) | 1.20261201.1 | https://registry.npmjs.org/workerd/latest |
| `getrandom` / `web-time` / `wasmtimer` / `gloo-timers` / `uuid` / `reqwest` | 0.4.3 / 1.1.0 / 0.4.5 / 0.4.1 / 1.29.3 / 0.13.5 | crates.io API |

workers-rs release cadence: v0.8.0 2026-04-10 … v0.9.0 2026-11-11 (https://api.github.com/repos/cloudflare/workers-rs/releases). 0.x crate: breaking changes land in minors (0.9.0: `AbortSignal::reason()` return type changed).

---

## 1. Rust support status, target, tooling, loading, size/startup

- Workers lists Rust as a first-class language next to JS/TS/Python: "provides first-class support for the following programming languages … Rust". **[STABLE-DOC]** https://developers.cloudflare.com/workers/languages/
- The Rust guide page (dateModified 2026-11-27) carries **no "beta" label**; support is delivered through the `workers-rs` crate. **[STABLE-DOC]** https://developers.cloudflare.com/workers/languages/rust/
- The crate README still warns: "Expect a few rough edges, some unimplemented APIs, and maybe a bug or two" and "We fully intend to support this crate". Crate is 0.x. Treat the *crate API* as pre-1.0. **[EXPERIMENTAL-BETA]** (crate maturity, not platform) https://github.com/cloudflare/workers-rs (README, "Notes and FAQ")
- Whether Cloudflare formally calls Rust Workers "GA": **[UNVERIFIED]** (no label found either way).
- **Target:** `wasm32-unknown-unknown` (`rustup target add wasm32-unknown-unknown`). **[STABLE-DOC]** Rust guide above. Rustc book: it is a Tier 2 target; "many parts of the standard library do not work and return errors. For example `println!` does nothing, `std::fs` always return errors, and `std::thread::spawn` will panic. There is no means by which this can be overridden." **[STABLE-DOC]** https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html
- Rustc book also says the target "is not tested in CI for the rust-lang/rust repository". **[STABLE-DOC]** same URL.
- **Build tool:** `worker-build` (`cargo install -q "worker-build@^0.9" && worker-build --release`), wired as the Wrangler `[build] command`. Template `wrangler.toml`: `main = "build/index.js"`, `[build] command = "cargo install -q \"worker-build@^0.9\" && worker-build --release"`. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/templates/hello-world/wrangler.toml and Rust guide.
  - Rust guide says `worker-build` creates the JS entrypoint, bundles, outputs a dir Wrangler uploads; release builds run Binaryen `wasm-opt` (keeps function names by default; `wasm-opt = ["-O"]` under `[package.metadata.wasm-pack.profile.release]` drops them; `--no-opt` skips it). **[STABLE-DOC]**
  - Do NOT set `strip = true`: linker removes `target_features` section; wasm-bindgen 0.2.125 failed with `externref table required for catch wrappers`. Recommended `[profile.release] lto = true, codegen-units = 1`. **[STABLE-DOC]** Rust guide.
  - Env overrides: `WASM_BINDGEN_BIN`, `WASM_OPT_BIN`. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/worker-build/README.md
- **Minimum versions** (from `main` manifests; not tag-pinned): `worker` 0.9.0 → `wasm-bindgen = "0.2.130"`, `wasm-bindgen-futures 0.4.80`, `js-sys 0.3.107`, `web-sys 0.3.107`; workspace `rust-version = "1.91"` (MSRV). **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/Cargo.toml and `worker/Cargo.toml`.
  - `worker-build` honours the wasm-bindgen version pinned by the root package in `Cargo.lock` and uses a matching CLI (0.9.0 release note #1102). **[STABLE-DOC]** https://github.com/cloudflare/workers-rs/releases/tag/v0.9.0
  - 0.9.0: `worker-build` no longer rewrites the Wasm `import source` in `build/index.js`; "Needs a Wrangler version whose esbuild parses `import source`" → use current Wrangler 4.x. **[STABLE-DOC]** same release note.
  - docs.rs `worker 0.9.0` feature flags (none on by default): `axum`, `d1`, `experimental_tokio`, `http`, `queue`, `timezone`, `tokio-postgres`. https://docs.rs/crate/worker/latest/features
- **How wasm gets loaded:** a JS entrypoint is generated; `wasm-bindgen` provides glue. "when you import a `wasm` file in Workers, you get a `WebAssembly.Module` instead of a `WebAssembly.Instance`" (pre-compiled module, instantiated by glue). **[STABLE-DOC]** Rust guide ("How this deployment works"). The generated `shim.js` defines `class Entrypoint extends WorkerEntrypoint` (from `cloudflare:workers`), re-instantiates the Wasm after critical errors (`WebAssembly.RuntimeError`) and proxies handler calls. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/worker-build/src/js/shim.js
- **Size limits** (current page): "Worker size (uncompressed): 64 MiB" on **both Free and Paid**; "There is no compressed size limit. Only the uncompressed bundle size counts"; gzip figure printed by `wrangler deploy --dry-run` "is shown for reference but is not a limit". **[STABLE-DOC]** https://developers.cloudflare.com/workers/platform/limits/#worker-size  (Older 3 MB/10 MB gzip figures seen elsewhere are NOT on the current page.)
- **Startup:** "A Worker must parse and execute its global scope … within 1 second" (Free and Paid); error `Script startup exceeded CPU time limit` (code 10021). Larger Wasm → slower startup. **[STABLE-DOC]** https://developers.cloudflare.com/workers/platform/limits/#worker-startup-time ; Wasm page says same about size vs startup.

---

## 2. Execution model, Send/Sync, tower/axum, tokio on wasm32

### 2.1 Isolate / async model
- Each Worker runs "in a single thread", no Web Worker API, "Threading is not possible in Workers". **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/webassembly/
- V8 isolates; one runtime instance runs many isolates; isolates are reused across requests. **[STABLE-DOC]** https://developers.cloudflare.com/workers/reference/how-workers-works/ and https://developers.cloudflare.com/workers/best-practices/ ("Workers reuse isolates across requests").
- Async: `workers-rs` "invokes the entire event handler function using `spawn_local`", turned into a single JS Promise on the JS event loop; imported JS APIs are converted to Rust Futures via `wasm-bindgen-futures`. **[STABLE-DOC]** Rust guide ("Async").
- `wasm-bindgen-futures` 0.2.130 is now a shim re-exporting `js_sys::futures::{future_to_promise, spawn_local, JsFuture}`. **[STABLE-DOC]** https://raw.githubusercontent.com/wasm-bindgen/wasm-bindgen/0.2.130/crates/futures/src/lib.rs
- `Context::wait_until<F: Future<Output=()> + 'static>` wraps the future with `future_to_promise` and calls JS `waitUntil`. Needs `'static`. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/worker/src/context.rs

### 2.2 Why futures are `!Send`, and how workers-rs copes
- `JsFuture` uses `Rc<RefCell<…>>` internally → `!Send` (workers-rs PR #861 text; issue #485 "`Rc<RefCell<wasm_bindgen_futures::Inner>>` cannot be sent between threads safely", open). **[STABLE-DOC]** (issue/PR text) https://github.com/cloudflare/workers-rs/pull/861 , https://github.com/cloudflare/workers-rs/issues/485
- `worker::send` module: "Workers is guaranteed to be single-threaded, so it is safe to wrap any type with `Send` and `Sync` traits." Provides `SendFuture<F>` (`unsafe impl Send/Sync`), `IntoSendFuture::into_send()`, `SendWrapper<T>`, plus attribute macro `#[worker::send]` (makes an `async fn`'s future `Send`). `Context`, `Hyperdrive` etc. have `unsafe impl Send/Sync`. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/worker/src/send.rs , https://docs.rs/worker/latest/worker/send/index.html , worker `lib.rs` docs.
- Current wasm-bindgen: `unsafe impl Send/Sync for JsValue` **only `#[cfg(not(target_feature = "atomics"))]`** (0.2.130 `src/lib.rs`). So JS-wrapping types are `Send` on non-atomics wasm32 builds; `JsFuture` remains `!Send`. **[STABLE-DOC]** https://raw.githubusercontent.com/wasm-bindgen/wasm-bindgen/0.2.130/src/lib.rs
- workers-rs PR #861 "Deprecate SendWrapper and #[worker::send] — JsValue is now Send" is **still open** (updated 2026-06-09); `main` source and docs.rs 0.9.0 still ship `#[worker::send]`/`SendWrapper` un-deprecated. **[EXPERIMENTAL-BETA]** (pending API change) https://github.com/cloudflare/workers-rs/pull/861
- The `Send` assumption is only sound because there is one thread; if the code were ever built with `atomics`/threads, `SendWrapper`/`SendFuture` would be unsound. **Inference.**

### 2.3 axum / tower
- `http` feature: `req` becomes `http::Request<worker::Body>`; handler returns `http::Response<B: http_body::Body<Data=Bytes>>`; `worker::Body` implements `http_body::Body` over a `ReadableStream`. "being able to use frameworks like `axum` directly". **[STABLE-DOC]** README "`http` Feature" and `lib.rs` docs.
- Template/example: `Ok(router().call(req).await?)` using `tower_service::Service` on an `axum::Router` (axum 0.8, `default-features = false, features=['json']`). Features used: `worker = { features = ['http','axum'] }`. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/templates/axum/src/lib.rs , `examples/axum/Cargo.toml`.
- axum/tower require `Send` handlers and `Service`s: use `#[worker::send]`, `SendWrapper` (for bindings in `Extension`/state) as documented. **[STABLE-DOC]** `worker/src/lib.rs` docs "Send Helpers".
- Tower `Service` implementations that are `Send + 'static` and only need `poll_ready/call` with no timers work as plain futures. Tower middleware that uses `tokio::time` (`Timeout`, `RateLimit`, `Retry` backoff, `Buffer` which `tokio::spawn`s a worker) will hit the tokio limits in §2.4. **Inference** (from §2.4 documented limits).

### 2.4 Tokio on `wasm32-unknown-unknown`
Official tokio statement (tokio `src/lib.rs`, "WASM support"): "Tokio has some limited support for Wasm platforms … all Wasm targets can be built with the following features: `sync`, `macros`, `io-util`, `rt`, `time`. Enabling any other feature (including `full`) will cause a compilation failure." Also: "Using timers will panic on Wasm targets that do not support blocking the thread", "If the runtime becomes indefinitely idle … this will panic on most Wasm targets", "`spawn_blocking` … will panic on Wasm targets that do not support threads", and "All Wasm targets are still experimental". **[EXPERIMENTAL-BETA]** https://raw.githubusercontent.com/tokio-rs/tokio/master/tokio/src/lib.rs

| Tokio feature | wasm32-unknown-unknown | Evidence |
|---|---|---|
| `sync` (mpsc, oneshot, Mutex, Notify, RwLock…) | Compiles, runtime-agnostic, works | tokio docs above; workers-rs FAQ: "use runtime-agnostic primitives … such as those from `tokio::sync`" **[STABLE-DOC]** |
| `macros` (`join!`, `select!`) | Compiles; `join!`/`select!` work in any future | tokio docs above **[EXPERIMENTAL-BETA]** |
| `io-util` | Compiles (AsyncRead/Write ext). `worker::Socket` implements tokio `AsyncRead/AsyncWrite` | tokio docs; `worker/src/socket.rs` **[STABLE-DOC]** |
| `rt` | Compiles. `Builder::new_current_thread().build()` works again after tokio#7322 (regression in 1.45.0, issue #7319 "time not implemented on this platform"). Blocking/parking an idle runtime panics. | tokio issues #7319/#7322 **[EXPERIMENTAL-BETA]** |
| `time` | Compiles. `sleep`/`timeout` **panic** at runtime (tokio issue #7360: "Create a runtime with `feature="time"` and call `tokio::time::{sleep,timeout}` should panic"). Underlying cause: `std::time::Instant::now()` panics. | tokio docs; https://github.com/tokio-rs/tokio/issues/7360 **[EXPERIMENTAL-BETA]** |
| `net` | **Compile failure** (mio: `compile_error!("This wasm target is unsupported by mio. If using Tokio, disable the net feature.")`) | workers-rs issue #736 https://github.com/cloudflare/workers-rs/issues/736 **[STABLE-DOC]** |
| `fs`, `process`, `signal`, `rt-multi-thread`, `full` | Not in the supported list → compile failure | tokio docs above |

- Workers-rs README FAQ (verbatim): "Can I deploy a Worker that uses `tokio` or `async_std` runtimes? — Currently no. All crates in your Worker project must compile to `wasm32-unknown-unknown` …" and "you've got to leave your threaded async runtimes at home; meaning no Tokio or async_std support". Still true for the default (`wasm32-unknown-unknown`) path. **[STABLE-DOC]** README "Notes and FAQ".
- `tokio::spawn` needs a runtime context (the macro-less default path has none) → panics "there is no reactor/runtime running" unless you enter a runtime. **Inference** (standard tokio behaviour; not tested here). A `current_thread` Runtime's `block_on` would park the only thread and cannot yield to the JS event loop → unusable. **Inference.**
- `tokio::task::LocalSet`: lives in `rt`, no threads needed; `local.run_until(fut)` is just a future you could drive from the single workers-rs handler future. **Inference / [UNVERIFIED]** (not exercised or documented for Workers).
- `wasm_bindgen_futures::spawn_local` (== `js_sys::futures::spawn_local`) is the supported way to spawn background tasks; runs on the JS microtask queue; futures need only `'static`, not `Send`. **[STABLE-DOC]** https://raw.githubusercontent.com/wasm-bindgen/wasm-bindgen/0.2.130/crates/futures/src/lib.rs . But a task spawned this way is **not** tied to `waitUntil` and may be cancelled when the invocation ends (Cloudflare doc: "An async call that is neither awaited nor passed to `ctx.waitUntil()` can be canceled when the invocation ends") — use `ctx.wait_until(...)`. **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/context/#waituntil
- **Real Tokio via Emscripten (experimental preview):** `worker` feature `experimental_tokio` + `worker-build --emscripten` target `wasm32-unknown-emscripten`. "every `#[event]` and `#[durable_object]` handler runs on its own Tokio event loop … `tokio::spawn`, `tokio::time`, `tokio::sync` and `tokio::join!` work inside a plain `async fn` handler as they do natively". Requires a **patched tokio** (`git = "https://github.com/guybedford/tokio", tag = "1.54.1-cf.emscripten"`), patched `mio`, `--cfg tokio_unstable` and `--cfg wasm_bindgen_unstable_tokio`, nightly/beta toolchain, Emscripten 6.0.12+/7.0.0 (patched fork for async DNS). Examples marked "**Experimental Preview**". Features shown working: `rt, macros, sync, time` (emscripten-tokio) and `rt, macros, net, io-util, time` (emscripten-tcp, raw TCP). Upstream tokio support is an open issue (tokio#8194, open, updated 2026-10-18) and PR tokio#8484 pending. **[EXPERIMENTAL-BETA]** https://github.com/cloudflare/workers-rs/tree/main/examples/emscripten-tokio , https://wasm-bindgen.github.io/wasm-bindgen/reference/emscripten.html (source: `guide/src/reference/emscripten.md` "Tokio": "**Experimental.** … has not yet shipped in a Tokio release, and is subject to change"), https://github.com/tokio-rs/tokio/issues/8194
- wasm-bindgen emscripten doc: "Otherwise `wasm32-unknown-unknown` stays the right default: it has the smallest runtime and the fastest cold start." **[EXPERIMENTAL-BETA]** same URL.

### 2.5 `std::time`, randomness, etc. on wasm32-unknown-unknown
- `std::time::Instant::now()` and `SystemTime::now()` both `panic!("time not implemented on this platform")` on this target (std `sys/time/unsupported.rs`, selected by the `_ =>` arm in `sys/time/mod.rs`). **[STABLE-DOC]** (stdlib source) https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/time/unsupported.rs
- `web-time` 1.1.0: drop-in `std::time` replacement; "`Instant::now()` and `SystemTime::now()` will simply panic when using the `wasm32-unknown-unknown` target"; uses `Performance.now()` / `Date.now()`. **[STABLE-DOC]** https://github.com/daxpedda/web-time
- `wasmtimer` 0.4.5: `std::time` + `tokio::time` equivalents for WASM (`use wasmtimer::tokio::*`), implemented with JS timers. README says "only running on WASM browser targets" — Workers has `setTimeout`, so should work; **[UNVERIFIED]** on workerd. https://github.com/whizsid/wasmtimer-rs
- `worker::Delay` (`worker/src/delay.rs`): a `Future` over JS `setTimeout`/`clearTimeout`; handles Node-style `Timeout` objects under `nodejs_compat`. **[STABLE-DOC]** https://raw.githubusercontent.com/cloudflare/workers-rs/main/worker/src/delay.rs . `gloo-timers` (future feature) also wraps `setTimeout`. **[UNVERIFIED]** on Workers.
- **Workers clock caveat:** "`Date.now()` returns the time of the last I/O; it does not advance during code execution." and `performance.now()` "always equal `Date.now()`" (reduced precision, equals last I/O time). Both `Instant`-via-web-time and `SystemTime`-via-web-time therefore don't measure CPU-bound elapsed time. **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/web-standards/ . Timers are "only available inside of the Request Context" (same page) — global-scope `setTimeout` outside a handler fails.
- `getrandom`: "the `wasm32-unknown-unknown` … targets are not automatically supported"; enable crate feature **`wasm_js`** (getrandom ≥0.3; 0.2 uses `js`) and, for 0.3+, set `--cfg getrandom_backend="wasm_js"`. workers-rs's own `.cargo/config.toml`: `[target.wasm32-unknown-unknown] rustflags = ["--cfg", "getrandom_backend=\"wasm_js\""]`. Missing flag → "The wasm32-unknown-unknown targets are not supported by default; you may need to enable the \"wasm_js\" configuration flag." **[STABLE-DOC]** https://github.com/rust-random/getrandom (README "WebAssembly support"), https://raw.githubusercontent.com/cloudflare/workers-rs/main/.cargo/config.toml , issue #736.
- `uuid`: has a `js` feature (`dep:wasm-bindgen, dep:js-sys`) and `rng-getrandom`; on wasm unknown targets the RNG goes via getrandom → needs the same `wasm_js` backend. **[STABLE-DOC]** https://raw.githubusercontent.com/uuid-rs/uuid/main/Cargo.toml
- `chrono`: workspace uses `features = ["wasmbind"]` (default-features off) so `Utc::now()` uses `js_sys::Date`. **[STABLE-DOC]** workers-rs `Cargo.toml`.
- `std::thread::spawn` panics; `std::fs` always errors (rustc book). `HashMap` works but unrandomised. **[STABLE-DOC]** rustc book URL above.
- `parking_lot` / `std::sync::Mutex` on wasm without atomics: `[UNVERIFIED]` — not documented for Workers; both are single-thread-safe by construction but `Condvar::wait`/blocking parks would deadlock/panic. Prefer `tokio::sync` or `futures` locks. **Inference.**
- Panics: default is `panic=abort`; a panic traps the Wasm instance and "will terminate the isolate" (in-flight requests fail; statics lost). Optional `worker-build --panic-unwind` (nightly, `-Zbuild-std`) converts panics into JS exceptions and reinitialises after hard aborts. **[EXPERIMENTAL-BETA]** (needs nightly) README "Panic Recovery". 0.9.0 note #1115: an `Err` from `#[event(queue)]`/`#[event(email)]` used to panic and trap the instance on the abort build; now rejects the promise. **[STABLE-DOC]** release notes.

---

## 3. Limits and lifecycle

All from https://developers.cloudflare.com/workers/platform/limits/ unless noted. **[STABLE-DOC]**

| Limit | Free | Paid |
|---|---|---|
| CPU time / HTTP request | 10 ms | default 30 s, configurable to **5 min** (`limits.cpu_ms = 300000`) |
| CPU time / Cron Trigger | 10 ms | 30 s default / 5 min for intervals < 1 h; **15 min** for intervals ≥ 1 h |
| Memory per isolate | 128 MB | 128 MB (incl. JS heap and Wasm allocations; limit is per isolate, not per invocation) |
| Subrequests / invocation | 50 | 10,000 default (configurable up to 10M); internal services 1,000 on Free |
| Simultaneous outgoing connections / request | 6 | 6 (counts fetch, KV, Cache, R2, Queues send, TCP `connect()`, outbound WebSocket while awaiting response headers; 7th queues) |
| Worker size (uncompressed) | 64 MiB | 64 MiB |
| Startup | 1 s | 1 s |
| Env vars | 64 × 5 KB | 128 × 5 KB |
| Cron Triggers / account | 5 | 1,000 |
| Wall-clock duration, HTTP | no limit while client connected | no limit |
| Wall-clock, Cron / DO Alarm / Queue consumer | 15 min | 15 min |

- Request body (inbound, domain plan based): 100 MB Free/Pro, 200 MB Business, Enterprise up to 5 GB; over → 413. Response body: no enforced limit; request header 128 KB, URL 16 KB. **[STABLE-DOC]**
- CPU time excludes waiting on I/O. Exceeding → Error 1102 `Worker exceeded resource limits`. "Each isolate has some built-in flexibility" for occasional overruns. **[STABLE-DOC]**
- Memory overflow: in-flight requests complete, a new isolate is created; "During extremely high load, the runtime may cancel some incoming requests". **[STABLE-DOC]**
- Response streaming: supported; runtime streams request/response bodies (not buffered); stream with `TransformStream` to avoid memory limits. **[STABLE-DOC]** limits page + context page.
- **Concurrency per isolate:** "A single isolate can handle many concurrent requests" (memory section). Exact number: not documented. **[STABLE-DOC]** (qualitative) / numbers **[UNVERIFIED]**.
- **Global state:** "Workers reuse isolates across requests. A variable set during one request is still present during the next" → cross-request leaks. No lifetime guarantee; isolates may be evicted (memory limit, redeploy, runtime update). Cross-request I/O objects are forbidden: `Cannot perform I/O on behalf of a different request` when a request/stream/response from one invocation is used in another. Durable Objects recommended for shared state. **[STABLE-DOC]** https://developers.cloudflare.com/workers/best-practices/ , https://developers.cloudflare.com/workers/observability/errors/
- For Rust: a `static`/`thread_local!`/`OnceCell` survives as long as the Wasm instance survives (until isolate eviction or panic-abort reinit). **Inference**; guarantee: none (cf. "Without this flag, any panic will terminate the isolate" in README).
- **`ctx.waitUntil`:** extends invocation lifetime after the response; "`ctx.waitUntil()` can extend execution for up to **30 seconds** after the response is sent or the client disconnects. This is not a limit on the total wall time of an HTTP request. This time limit is shared across all `waitUntil()` calls within the same request." Unfinished promises are cancelled with warning `waitUntil() tasks did not complete within the allowed time after invocation end and have been cancelled.` Multiple calls OK; a rejected promise doesn't cancel the others. Use Queues for work > 30 s. **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/context/#waituntil
- **Cancellation:** "When the client disconnects or the response is complete, tasks associated with that request may be canceled." Request `AbortSignal`: `request.signal` fires `abort` when the client disconnects — default **on for compatibility_date ≥ 2026-11-17**, otherwise flag `enable_request_signal` (opt out `disable_request_signal`). Doc: "Pass `request.signal` explicitly to APIs that accept a signal, such as `fetch()`, to cancel that work when the client disconnects." workers-rs 0.9.0 adds `Request::signal()` (#1122). **[STABLE-DOC]** https://developers.cloudflare.com/workers/configuration/compatibility-flags/#enable-requestsignal-for-incoming-requests , https://developers.cloudflare.com/workers/runtime-apis/request/ , workers-rs v0.9.0 notes.
- **Runtime updates:** previous runtime version gives existing requests/connections "up to 20 minutes" to finish; crashes, pressure, shutdowns can interrupt earlier — "Design long-running applications to handle disconnections and safely retry interrupted work." **[STABLE-DOC]**
- **Cron Triggers:** `#[event(scheduled)]` in Rust; cron expressions in UTC; changes can take up to 15 min to propagate; scheduled invocations can be missed until propagation completes. **[STABLE-DOC]** https://developers.cloudflare.com/workers/configuration/cron-triggers/ ; Rust guide lists `scheduled` event.
- **Queues limits (for background work):** message 128 KB, batch ≤ 100 msgs, consumer wall time 15 min, consumer CPU default 30 s (up to 5 min), 100 retries, 14 d retention, 5,000 msg/s per queue. **[STABLE-DOC]** https://developers.cloudflare.com/queues/platform/limits/
- **Durable Objects:** SQLite-backed, 10 GB/object, 8 MB key+value, WebSocket message 32 MiB (received), CPU per request 30 s default/5 min. **[STABLE-DOC]** https://developers.cloudflare.com/durable-objects/platform/limits/ . DO is the documented way to get a long-lived, single-writer stateful actor. `DurableObjectState.waitUntil()` "exists for API compatibility and is not needed".
- Dynamic CPU watchdog: `worker::signals::is_near_cpu_limit()` (workers-rs) lets Rust code back off near the CPU limit. **[STABLE-DOC]** README "CPU Limits"; example `examples/signals`.

---

## 4. Network

- **Outbound HTTP:** `fetch()` Fetch API; Rust via `worker::Fetch::Url(..).send()`, `Request`/`Response`, `Fetcher` (service bindings). Subrequest limits §3. **[STABLE-DOC]** Rust guide + limits.
- **HTTP versions / gRPC:** Docs "Protocols" page table: HTTP/HTTPS in via `fetch()` handler, out via `fetch()`; HTTP/3 inbound only if enabled on the zone; **gRPC outbound: "—" (none)**; inbound gRPC only through Spectrum → raw TCP → `connect()` handler (public beta), Worker sees raw bytes and "does not parse gRPC or HTTP/2 frames". Whether Workers `fetch()` speaks HTTP/2 to the origin: not stated on this page — **[UNVERIFIED]**. So a Rust gRPC client (tonic over hyper/h2 over TCP) cannot rely on `fetch()`; it would need `connect()` sockets + own HTTP/2. **[STABLE-DOC]** (table) https://developers.cloudflare.com/workers/reference/protocols/
- **TCP `connect()` (outbound):** runtime API `connect(address, options)` from `cloudflare:sockets`; `secureTransport`: `"off" | "on" | "starttls"`; `socket.startTls()`; `allowHalfOpen`; readable/writable `Uint8Array` streams. Documented without any beta label for outbound (only *inbound* `connect()` handler is "public beta"). **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/tcp-sockets/
  - Restrictions: outbound TCP to **Cloudflare IP ranges is blocked**; error `proxy request failed, cannot connect to the specified address` for "Cloudflare IPs, `localhost`, and private network IPs"; **port 25 blocked by default** ("use Email Workers"); sockets cannot be created in global scope or shared across requests (create inside handler); each open socket counts to the 6-connection limit; in a Durable Object an open socket keeps the DO alive up to 15 min; outbound sockets originate from a prefix not in Cloudflare's published IP list. For port 80/443 HTTP use `fetch`. For Postgres use **Hyperdrive**. **[STABLE-DOC]** same page.
  - Rust: `worker::Socket` (`worker/src/socket.rs`) implements `tokio::io::AsyncRead + AsyncWrite`; builder `Socket::builder().secure_transport(..).connect(host, port)`; `Hyperdrive::connect()` returns a `Socket`; `tokio-postgres` example uses the `js` feature (`examples/tokio-postgres`). `tokio::net::TcpStream` does **not** work on `wasm32-unknown-unknown` (net feature fails to compile; no sockets in the target) — use `worker::Socket` instead. **[STABLE-DOC]** source; the "no `tokio::net`" part from tokio docs + issue #736.
  - Inbound raw TCP/UDP handlers (`#[event(connect)]`, UDP) exist in workers-rs 0.8.6/0.9.0; platform side "public beta". **[EXPERIMENTAL-BETA]** release notes + tcp-sockets doc.
- **WebSockets:** server side via `WebSocketPair`; client via `WebSocket::connect(url)` / `connect_with_protocols` in `worker` crate (outbound WS counts toward the 6-connection limit). Max WS message size raised 1 MiB → 32 MiB (changelog 2025-10-31). Several workers-rs issues about WS connect problems are open (#295, #407). **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/websockets/ , https://developers.cloudflare.com/workers/platform/limits/ , `worker/src/websocket.rs`. For many-client coordination use Durable Objects hibernatable WebSockets (docs recommend). 
- **`reqwest` on wasm32:** reqwest 0.13.5 has a wasm32 backend (target-gated deps incl. `js-sys`, `wasm-streams`) built on the browser Fetch API; no TCP, no `connect()`. Works for plain request/response; features like timeouts/redirect policy are browser-dependent. Whether it works under workerd: workers-rs PR #510 "Use Reqwest instead of custom HTTP handler" is still open. **[UNVERIFIED]** on Workers (documented only for the web).

---

## 5. Bindings and Rust support (`worker` 0.9.0)

Source of truth: Rust guide `Env` list, `worker/src/*` listing, `worker-sys/src/types/*`, docs.rs features. https://developers.cloudflare.com/workers/languages/rust/ , https://github.com/cloudflare/workers-rs/tree/main/worker/src

| Binding / feature | Rust type / macro | Gate | Tag |
|---|---|---|---|
| Env vars / secrets | `Env::var`, `Env::secret`, `Var`, `Secret` | none | [STABLE-DOC] |
| Secrets Store | `SecretStore` | none | [STABLE-DOC] |
| KV | `KvStore` (`env.kv(..)`) | none | [STABLE-DOC] |
| R2 | `Bucket` (`worker::r2`) | none | [STABLE-DOC] (0.9.0 fixed `Object::range()` panic, #1097) |
| D1 | `D1Database` (`worker::d1`) | cargo feature `d1`. README still says "As D1 databases are in alpha" (stale wording; D1 itself is a GA product — **[UNVERIFIED]** wording) | [STABLE-DOC] gated |
| Queues producer | `Queue` (`env.queue(..)`), `Queue::metrics()` (0.9.0) | feature `queue` ("As queues are in beta you need to enable the `queue` feature flag" per README) | [STABLE-DOC] gated |
| Queues consumer | `#[event(queue)] async fn(MessageBatch<T>, Env, Context) -> Result<()>` | feature `queue`; `ack()/retry()/ack_all()/retry_all()`, `attempts()` | [STABLE-DOC] gated |
| Durable Objects | `#[durable_object]` struct + `impl DurableObject`; `ObjectNamespace`; SQLite storage (`state.storage().sql()`, `new_sqlite_classes` migration); `block_concurrency_while` (0.9.0) | none | [STABLE-DOC] |
| Service bindings | `Fetcher` (`fetch`, `fetch_request`) | none | [STABLE-DOC] |
| Workers RPC | export `#[wasm_bindgen]` methods; "experimental support", args/return values/class instances/stub forwarding not fully supported | none | [EXPERIMENTAL-BETA] |
| Hyperdrive | `Hyperdrive` (`connect()`, `connection_string()`) | none | [STABLE-DOC] |
| Workers AI | `Ai` (`run`, `run_bytes`) | none | [STABLE-DOC] |
| Analytics Engine / Rate Limiting / Dynamic Dispatch (WfP) | `AnalyticsEngineDataset`, `RateLimiter`, `DynamicDispatcher` | none | [STABLE-DOC] |
| Email | `#[event(email)]`, send-email | none (sources `email.rs`) | [STABLE-DOC] source / [UNVERIFIED] maturity |
| Containers | `container.rs` present | none | [UNVERIFIED] maturity |
| Cache API | `worker::Cache` | none | [STABLE-DOC] |
| `scheduled` | `#[event(scheduled)]` | none | [STABLE-DOC] |
| `fetch`, `start` | `#[event(fetch)]`, `#[event(start)]` | none (`http` feature changes types) | [STABLE-DOC] |
| `http`/`axum`/`timezone`/`tokio-postgres` | features | opt-in | [STABLE-DOC] |
| Custom trace spans | `worker::observability` (0.9.0) | needs `observability.traces.enabled` | [STABLE-DOC] new in 0.9.0 |
| **Vectorize** | **no binding in `worker-sys`/`worker` sources** | would need manual `wasm-bindgen` externs / REST | [UNVERIFIED] (inferred from absence of a `vectorize` type in the source tree listing) |
| **Workflows, Browser Run, Worker Loader/Dynamic Workers (`LOADER`)** | not in `worker-sys` listing | manual `wasm-bindgen` | [UNVERIFIED] |

Local-sim support (matters for sandbox tests): see §6 table.

---

## 6. Local testing without credentials

- Local dev = **Miniflare** simulating bindings on a local **`workerd`** process (the same open-source runtime that powers hosted Workers). "By default, your Worker's bindings connect to locally simulated resources." **[STABLE-DOC]** https://developers.cloudflare.com/workers/local-development/
- `npx wrangler dev` default: "Your Worker code runs on your local machine. Bindings … use local resources where supported." Runs with `TZ=UTC`. **[STABLE-DOC]** same page ("Defaults").
- **Login requirement — precise statements:**
  - Rust guide: "If you have not used Wrangler before, it will try to open your web browser to login with your Cloudflare account." **[STABLE-DOC]** (as written; applies to default `wrangler dev`).
  - Local-dev guide: "Run `wrangler dev --local` to disable all remote binding connections … Use it when you are offline or **not logged in** and your configuration would otherwise connect to a remote binding … Without the flag, Wrangler can exit before starting the local server with `Failed to start the remote proxy session`." The flag "does not block outbound network requests from your Worker". **[STABLE-DOC]** https://developers.cloudflare.com/workers/local-development/#bindings-during-local-development
  - Conclusion (**Inference** from the two statements): a Worker with **no remote-only bindings** (and no `remote: true`) should run with `npx wrangler dev --local` and **no Cloudflare account**; I did NOT run it (sandbox shell refused the test command), so this is **[UNVERIFIED]** empirically. Safe invocation: `npx wrangler dev --local` (plus `CLOUDFLARE_API_TOKEN` unset, `WRANGLER_SEND_METRICS=false` optional).
- `--remote` / `remote: true` is required only for bindings with no local simulation: **AI, Vectorize, Media Transformations, mTLS** (local ❌). Everything else below simulates locally. **[STABLE-DOC]** https://developers.cloudflare.com/workers/local-development/bindings-per-env/

| Binding | Local sim | Remote conn. |
|---|---|---|
| KV, R2, D1, Durable Objects, Queues, Rate Limiting, Hyperdrive, Analytics Engine, Service bindings, Assets, Containers, Workflows, Email | ✅ (DO/Queues/Workflows/Rate-limit/Containers: no remote) | varies |
| AI, Vectorize, Media Transformations, mTLS | ❌ | ✅ (needs account) |

- `wrangler dev --remote` (legacy) executes the Worker on Cloudflare (needs login/account; Queues/Workflows/Containers unsupported there). **[STABLE-DOC]** same page.
- Miniflare/workerd are "not a hardened sandbox" — run untrusted code only inside a VM/sandbox. **[STABLE-DOC]** local-development page.
- **Install:** `npm i -D wrangler@latest` or `npx wrangler …`; requires Node (wrangler 4.170.0 `engines.node >= 22.12.0`; sandbox has Node v22.23.5); supported OS: macOS 13.5+, Windows 11, Linux with glibc ≥ 2.35. **[STABLE-DOC]** https://developers.cloudflare.com/workers/wrangler/install-and-update/ ; npm registry. `workerd` ships as an npm binary dependency (latest 1.20261201.1); Miniflare can be used directly (`new Miniflare({ workers: [...] })`, `mf.dispatchFetch`), as in the workers-rs README "Testing with Miniflare" (builds with `wrangler deploy --dry-run` to `./build/`, then loads every `.js`/`.wasm` under `./build/` in an explicit module manifest, `compatibilityDate: "2026-08-21"`). **[STABLE-DOC]** https://github.com/cloudflare/workers-rs (README).
- **Build command:** `worker-build --release` (installs via `cargo install -q worker-build`); output: `build/index.js`, `build/index_bg.wasm`, `build/shim.js(mjs)`; `--no-opt`, `--dev`, `--panic-unwind`, `--emscripten`. Needs: Rust ≥ 1.91 (MSRV), `wasm32-unknown-unknown` target, network access on first run (downloads matching `wasm-bindgen` CLI and `wasm-opt` unless `WASM_BINDGEN_BIN` / `WASM_OPT_BIN` are set), Node/npm for Wrangler. **[STABLE-DOC]** worker-build README.
- Other no-account test options (docs): `@cloudflare/vitest-pool-workers` 0.23.0 ("Offline and local binding support" — https://developers.cloudflare.com/workers/testing/vitest-integration/#offline-and-local-binding-support), the Cloudflare Vite plugin. For a Rust project the workers-rs README recommends Miniflare + JS/TS tests. **[STABLE-DOC]**
- **Environment finding (sandbox, not from docs):** `rustc` there has `lib/rustlib/{x86_64-unknown-linux-gnu, wasm32-wasip2}` — **no `wasm32-unknown-unknown`** and no `rustup`; `wasm-bindgen`, `worker-build` not installed; `wasm-tools`, `wit-bindgen`, `cross` are in `~/.cargo/bin`. To build workers-rs code you need to add the `wasm32-unknown-unknown` std (via rustup or a Nix rust toolchain with that target). `wasm32-wasip2` is irrelevant for Workers (see §7).

---

## 7. Alternative targets

- **`wasm32-wasip1/p2/p3`:** not a supported Workers module format. The Workers Wasm docs state: "WASI support is **experimental** on Cloudflare Workers, with only some syscalls implemented" and point to the open-source `cloudflare/workers-wasi` shim (repo not archived, last push 2026-04-23) and a 2021 blog post. No documentation of the WebAssembly Component Model, `wasm32-wasip2` components, or `wasi:http` on Workers was found on developers.cloudflare.com (a docs search for "WASI component model wasm32-wasip2" returned nothing relevant). **Clear statement:** *There is no documented way to deploy a WASI preview-2 component to Workers.* WASI p1 core modules require the experimental `workers-wasi` shim and only partial syscalls. **[EXPERIMENTAL-BETA]** (WASI) / **[UNVERIFIED]** (components) https://developers.cloudflare.com/workers/runtime-apis/webassembly/ , https://github.com/cloudflare/workers-wasi
  - `WebAssembly.instantiate()` "only supports pre-compiled modules" (see §8) — so WASI modules must be bundled at deploy time.
  - Rustc book says `wasm32-unknown-unknown` "is not tested in CI" and recommends testing wasip1; Tokio supports `wasm32-wasip1/p2/p3` fully for timers ("Timers work correctly as blocking the thread is supported") but that does not help on Workers. https://raw.githubusercontent.com/tokio-rs/tokio/master/tokio/src/lib.rs
- **`wasm32-unknown-emscripten`:** supported by `worker-build --emscripten` ("giving Workers a libc and epoll-backed sockets"), enabling `std::fs` on an in-memory filesystem, `std::time`, tokio (patched), raw TCP over epoll. Examples: `emscripten`, `emscripten-tokio`, `emscripten-tcp`, `emscripten-incoming-tcp`, `emscripten-sqlx` — all marked **"Experimental Preview"**; needs a `bin` target with empty `fn main(){}`, Rust beta toolchain (`rust-toolchain.toml` = beta), Emscripten toolchain auto-installed by `worker-build`, patched wasm-bindgen checkout, default 1 MB stack. Release note: emscripten default 1 MB stack to avoid `memory access out of bounds` in debug builds of large async code (#1121). Trade-off per wasm-bindgen docs: bigger runtime, slower cold start than `wasm32-unknown-unknown`. `panic=unwind` is the emscripten default (no nightly needed). **[EXPERIMENTAL-BETA]** https://github.com/cloudflare/workers-rs (README "Emscripten", `examples/emscripten*`), https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-emscripten.html (Tier 2; "POSIX-compatible (musl) libc"; used by Pyodide).
- **Python Workers:** documented first-class (packages, FFI to JS runtime APIs, bindings). Not Rust; no beta label found on the language page. **[STABLE-DOC]** https://developers.cloudflare.com/workers/languages/python/
- **Containers / Sandboxes** (full Linux, any language) are separate products and the documented route when a workload needs threads, raw sockets, long CPU, or a real Tokio: out of scope here. **[UNVERIFIED]** for suitability to this project.
- **Service-binding split:** the platform allows composing Workers; hybrid (Rust-Wasm Worker + JS Worker) is possible via `Fetcher`/RPC. **[STABLE-DOC]**

---

## 8. Dynamic code (`eval`, `new Function`, runtime Wasm compile)

- Workers docs, JavaScript standards: "For security reasons, the following are **not allowed**: `eval()`, `new Function`, `WebAssembly.compile`, `WebAssembly.compileStreaming`, `WebAssembly.instantiate` with a buffer parameter, `WebAssembly.instantiateStreaming`." And the Wasm page: "`WebAssembly.instantiate()` only supports pre-compiled modules". **[STABLE-DOC]** https://developers.cloudflare.com/workers/runtime-apis/web-standards/#javascript-standards , https://developers.cloudflare.com/workers/runtime-apis/webassembly/
  - Consequence (**Inference**): embedding a JS interpreter *written in Rust/Wasm* (Boa, Rhai, QuickJS-in-Rust) is allowed because it's just interpreted code inside your own Wasm module — it doesn't call `eval`/`new Function` on the host. Loading *additional* Wasm plugins at runtime (bytes from KV/R2) via `WebAssembly.compile/instantiate(buffer)` is **not** allowed; only Wasm modules bundled at deploy time as `WebAssembly.Module` imports are. Size of the bundled interpreter counts against 64 MiB and the 1 s startup. Boa/Rhai compile to `wasm32-unknown-unknown` is **[UNVERIFIED]** here (needs `getrandom wasm_js`, `web-time`).
- **Supported way to run code from runtime data — Dynamic Workers (Worker Loader binding `LOADER`):** "Dynamic Workers let you spin up an unlimited number of Workers to execute arbitrary code specified at runtime." The code "can be JavaScript, Python, or WebAssembly" (TypeScript must be compiled first); `env.LOADER.load({compatibilityDate, mainModule, modules: {...}, globalOutbound: null})` or `get(id, cb)` (cached/warm). You control bindings, egress (`globalOutbound: null` blocks the network) and per-invocation limits (`limits: { cpuMs, subRequests }`). Pricing page: "currently only available on the Workers Paid plan". No "beta" label found on the index/getting-started pages, but treat as new **[UNVERIFIED]** status. No `LOADER` binding type exists in `worker`/`worker-sys` sources (§5), so Rust would need raw `wasm-bindgen`/`js_sys` calls. https://developers.cloudflare.com/dynamic-workers/ , https://developers.cloudflare.com/dynamic-workers/getting-started/ , https://developers.cloudflare.com/dynamic-workers/usage/limits/ , https://developers.cloudflare.com/dynamic-workers/pricing/
- Miniflare note: Dynamic Workers locally — **[UNVERIFIED]**.
- Local dev security: run untrusted code only in a hardened sandbox (workerd is "not a hardened sandbox"). **[STABLE-DOC]**

---

## 9. Open issues / gotchas to carry forward (all sourced above)

1. Default path = **no tokio runtime**. Only `tokio::sync`, `macros`, `io-util` helpers are usable; `tokio::time`/`spawn`/`net` unusable. Real tokio = experimental emscripten preview with patched tokio/mio/wasm-bindgen. (README FAQ; tokio docs; examples).
2. `Instant::now`/`SystemTime::now` panic → use `web-time`/`worker::Delay`/`js_sys::Date`; clocks freeze during CPU work.
3. `getrandom` needs `wasm_js` backend flag; `uuid`/`rand`/`ahash` pull other getrandom versions (issue #736).
4. `Send` bounds: `#[worker::send]`/`SendWrapper`/`SendFuture`; PR #861 (removing the need) still open.
5. `waitUntil` ≤ 30 s after response; client disconnect cancels un-awaited work; `request.signal` default from compat date 2026-11-17.
6. 6 simultaneous connections-awaiting-headers per invocation; 10,000 subrequests (paid) per invocation; CPU 30 s default / 5 min max for HTTP; 15 min wall for cron/queue consumer/alarm.
7. Isolate reuse + no persistence guarantee; no cross-request I/O objects; use DO/KV/R2/D1/Queues for durable state.
8. No `eval`/`new Function`/runtime `WebAssembly.compile`; Dynamic Workers is the supported runtime-code path (paid).
9. TCP: Cloudflare IPs/private IPs/localhost blocked; port 25 blocked; sockets created inside handlers only; no gRPC outbound over `fetch`.
10. Panics abort the instance unless `--panic-unwind` (nightly); `Err` handling in queue/email handlers fixed in 0.9.0.

## 10. Source list (fetched 2026-12-03)
- https://developers.cloudflare.com/workers/languages/rust/ (+ `/languages/`, `/languages/python/`)
- https://developers.cloudflare.com/workers/platform/limits/
- https://developers.cloudflare.com/workers/runtime-apis/{context,tcp-sockets,webassembly,web-standards,request,websockets}/
- https://developers.cloudflare.com/workers/reference/{how-workers-works,protocols}/
- https://developers.cloudflare.com/workers/configuration/{compatibility-flags,cron-triggers}/
- https://developers.cloudflare.com/workers/observability/errors/ , /workers/best-practices/
- https://developers.cloudflare.com/workers/local-development/ , /local-development/bindings-per-env/ , /wrangler/commands/{general,workers}/ , /wrangler/install-and-update/
- https://developers.cloudflare.com/{queues,durable-objects}/platform/limits/ , https://developers.cloudflare.com/dynamic-workers/
- https://github.com/cloudflare/workers-rs (README, Cargo.toml, worker/src/{send,context,delay,socket,hyperdrive,websocket}.rs, worker-build/{README,src/js}, examples/{axum,emscripten*,tcp-socket,tokio-postgres}, templates/*, releases v0.8.x–v0.9.0, issues #485 #736, PR #861 #510 #1122)
- https://docs.rs/crate/worker/latest/features , https://docs.rs/worker/latest/worker/send/index.html
- https://doc.rust-lang.org/rustc/platform-support/{wasm32-unknown-unknown,wasm32-unknown-emscripten}.html ; rust-lang/rust `library/std/src/sys/time/`
- https://github.com/tokio-rs/tokio (src/lib.rs "WASM support", issues #7319 #7360 #8194, PR #7322)
- https://wasm-bindgen.github.io/wasm-bindgen/reference/emscripten.html (guide source), wasm-bindgen 0.2.130 `src/lib.rs`
- crates.io / npm registry APIs; getrandom, web-time, wasmtimer, uuid repos.
