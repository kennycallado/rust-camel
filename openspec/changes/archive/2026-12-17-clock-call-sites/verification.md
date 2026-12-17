# Verification: clock-call-sites (Task 1.7 — seam-exhaustion master check evidence)

Mission 730 / bd `rc-ydjug` / Task 1.7. Worktree `/home/shared/rust-camel-worktrees/clock-call-sites`, branch `feature/clock-call-sites` (HEAD `d3f082469`).
This task modified only this file (`openspec/changes/clock-call-sites/verification.md`); no source file was edited.

## 1. Seam-exhaustion grep — full output and per-hit verdicts

Command:

```bash
grep -rnE 'Instant::now|SystemTime::now|tokio::time|time::(sleep|timeout|interval)' \
  crates/camel-processor/src crates/languages/camel-language-simple/src --include=*.rs
```

Exit code: `0` · hits: `170`

### Full grep output

```text
crates/camel-processor/src/multicast_segment_tests.rs:195:                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
crates/camel-processor/src/multicast_segment_tests.rs:276:                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
crates/camel-processor/src/multicast_segment_tests.rs:437:                    tokio::time::sleep(delay).await;
crates/camel-processor/src/recipient_list.rs:245:    use tokio::time::sleep;
crates/camel-processor/src/recipient_list.rs:508:                            let start = Instant::now();
crates/camel-processor/src/recipient_list.rs:510:                            let end = Instant::now();
crates/camel-processor/src/recipient_list.rs:530:        let records = tokio::time::timeout(Duration::from_secs(5), records.lock())
crates/camel-processor/src/recipient_list.rs:602:        let start = Instant::now();
crates/camel-processor/src/recipient_list.rs:891:        let result = tokio::time::timeout(Duration::from_secs(5), join)
crates/camel-processor/src/recipient_list.rs:1106:        tokio::time::timeout(Duration::from_secs(2), started_rx)
crates/camel-processor/src/recipient_list.rs:1111:        let result = tokio::time::timeout(Duration::from_secs(5), handle)
crates/camel-processor/src/recipient_list.rs:1123:        tokio::time::timeout(Duration::from_secs(2), async {
crates/camel-processor/src/recipient_list.rs:1190:        let result = tokio::time::timeout(Duration::from_secs(5), async {
crates/camel-processor/src/recipient_list.rs:1255:        let result = tokio::time::timeout(Duration::from_secs(5), handle)
crates/camel-processor/src/recipient_list.rs:1309:        let result = tokio::time::timeout(Duration::from_secs(5), async {
crates/camel-processor/src/recipient_list.rs:1321:        tokio::time::timeout(Duration::from_secs(2), async {
crates/camel-processor/src/recipient_list.rs:1394:        let result = tokio::time::timeout(Duration::from_secs(5), async {
crates/camel-processor/src/recipient_list.rs:1403:        tokio::time::timeout(Duration::from_secs(2), async {
crates/camel-processor/src/recipient_list.rs:1440:        let result = tokio::time::timeout(Duration::from_secs(5), async {
crates/camel-processor/src/resequencer/batch.rs:596:        let emitted: Vec<Exchange> = tokio::time::timeout(Duration::from_millis(500), async {
crates/camel-processor/src/resequencer/batch.rs:837:            tokio::time::sleep(Duration::from_millis(80)).await;
crates/camel-processor/src/resequencer/mod.rs:578:    use tokio::time::timeout;
crates/camel-processor/src/resequencer/mod.rs:643:        let captured = tokio::time::timeout(Duration::from_millis(500), capture_rx.recv())
crates/camel-processor/src/resequencer/mod.rs:694:        let did_receive = tokio::time::timeout(Duration::from_millis(500), capture_rx.recv()).await;
crates/camel-processor/src/resequencer/mod.rs:804:        let deadline = Instant::now() + Duration::from_secs(2);
crates/camel-processor/src/resequencer/mod.rs:807:                Instant::now() < deadline,
crates/camel-processor/src/resequencer/mod.rs:811:            tokio::time::sleep(Duration::from_millis(10)).await;
crates/camel-processor/src/resequencer/stream.rs:512:        let emitted: Vec<Exchange> = tokio::time::timeout(Duration::from_millis(500), async {
crates/camel-processor/src/resequencer/stream.rs:769:        tokio::time::sleep(Duration::from_millis(200)).await;
crates/camel-processor/src/split_segment.rs:705:                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
crates/camel-processor/src/split_segment.rs:803:                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
crates/camel-processor/src/split_segment.rs:949:        let result = tokio::time::timeout(
crates/camel-processor/src/tar_splitter.rs:1471:            let item = tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/tar_splitter.rs:1480:            tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/tar_splitter.rs:1509:                .block_on(tokio::time::timeout(Duration::from_secs(5), gate_rx))
crates/camel-processor/src/tar_splitter.rs:1521:        let first = tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/tar_splitter.rs:1530:        let second = tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/tar_splitter.rs:1548:            tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/throttler.rs:217:        let start = Instant::now();
crates/camel-processor/src/throttler.rs:391:        tokio::time::timeout(Duration::from_secs(30), async {
crates/camel-processor/src/throttler.rs:415:            let virtual_start = tokio::time::Instant::now();
crates/camel-processor/src/wire_tap.rs:469:        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
crates/camel-processor/src/wire_tap.rs:524:                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
crates/camel-processor/src/wire_tap.rs:538:        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
crates/camel-processor/src/wire_tap.rs:561:                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
crates/camel-processor/src/wire_tap.rs:580:        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
crates/camel-processor/src/wire_tap.rs:582:                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
crates/camel-processor/src/wire_tap.rs:650:                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
crates/camel-processor/src/wire_tap.rs:665:        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
crates/camel-processor/src/wire_tap.rs:677:        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
crates/camel-processor/src/wire_tap.rs:695:                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
crates/camel-processor/src/wire_tap.rs:773:        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
crates/camel-processor/src/wire_tap.rs:794:            _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => true,
crates/camel-processor/src/wire_tap.rs:818:                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
crates/camel-processor/src/wire_tap.rs:850:        let drained = tokio::time::timeout(std::time::Duration::from_secs(2), async {
crates/camel-processor/src/wire_tap.rs:855:                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
crates/camel-processor/src/wire_tap.rs:883:                tokio::time::timeout(std::time::Duration::from_secs(2), async {
crates/camel-processor/src/wire_tap.rs:888:                        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
crates/camel-processor/src/wire_tap.rs:1024:        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
crates/camel-processor/src/wire_tap.rs:1050:        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
crates/camel-processor/src/wire_tap.rs:1096:                    tokio::time::sleep(Duration::from_millis(10)).await;
crates/camel-processor/src/wire_tap.rs:1099:                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
crates/camel-processor/src/wire_tap.rs:1127:        tokio::time::sleep(Duration::from_millis(20)).await;
crates/camel-processor/src/wire_tap.rs:1130:        let start = tokio::time::Instant::now();
crates/camel-processor/src/wire_tap.rs:1159:                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
crates/camel-processor/src/wire_tap.rs:1179:        tokio::time::sleep(Duration::from_millis(20)).await;
crates/camel-processor/src/wire_tap.rs:1187:        let start = tokio::time::Instant::now();
crates/camel-processor/src/wire_tap.rs:1279:        tokio::time::sleep(Duration::from_millis(20)).await;
crates/camel-processor/src/wire_tap.rs:1302:                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
crates/camel-processor/src/wire_tap.rs:1322:        tokio::time::sleep(Duration::from_millis(20)).await;
crates/camel-processor/src/wire_tap.rs:1325:        let start = tokio::time::Instant::now();
crates/camel-processor/src/wire_tap.rs:1353:                    tokio::time::sleep(Duration::from_millis(1)).await;
crates/camel-processor/src/wire_tap.rs:1372:            tokio::time::sleep(Duration::from_millis(1)).await;
crates/camel-processor/src/wire_tap.rs:1386:            let drained = tokio::time::timeout(Duration::from_secs(2), async {
crates/camel-processor/src/wire_tap.rs:1391:                    tokio::time::sleep(Duration::from_millis(5)).await;
crates/camel-processor/src/zip_splitter.rs:790:            let item = tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/zip_splitter.rs:806:            tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/zip_splitter.rs:839:                .block_on(tokio::time::timeout(Duration::from_secs(5), gate_rx))
crates/camel-processor/src/zip_splitter.rs:851:        let first = tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/zip_splitter.rs:864:        let second = tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/zip_splitter.rs:882:            tokio::time::timeout(bound, fragments.next())
crates/camel-processor/src/aggregator.rs:1829:        tokio::time::sleep(Duration::from_millis(100)).await;
crates/camel-processor/src/aggregator.rs:1853:        tokio::time::sleep(Duration::from_millis(200)).await;
crates/camel-processor/src/aggregator.rs:1873:        tokio::time::sleep(Duration::from_millis(100)).await;
crates/camel-processor/src/aggregator.rs:1878:        tokio::time::sleep(Duration::from_millis(100)).await;
crates/camel-processor/src/aggregator.rs:1886:        tokio::time::sleep(Duration::from_millis(100)).await;
crates/camel-processor/src/aggregator.rs:1931:        tokio::time::sleep(Duration::from_millis(100)).await;
crates/camel-processor/src/aggregator.rs:2024:        tokio::time::sleep(Duration::from_millis(300)).await;
crates/camel-processor/src/aggregator.rs:2047:        tokio::time::sleep(Duration::from_millis(150)).await;
crates/camel-processor/src/aggregator.rs:2083:        tokio::time::sleep(Duration::from_millis(100)).await;
crates/camel-processor/src/aggregator.rs:2277:        tokio::time::sleep(Duration::from_millis(200)).await;
crates/camel-processor/src/aggregator.rs:2454:        tokio::time::advance(Duration::from_millis(60)).await;
crates/camel-processor/src/aggregator.rs:2458:        let fired = tokio::time::timeout(Duration::from_secs(2), fire_rx).await;
crates/camel-processor/src/aggregator.rs:2465:        tokio::time::timeout(
crates/camel-processor/src/aggregator.rs:2561:        tokio::time::sleep(Duration::from_millis(50)).await;
crates/camel-processor/src/aggregator.rs:2587:        let deadline = std::time::Instant::now() + Duration::from_secs(2);
crates/camel-processor/src/aggregator.rs:2599:                std::time::Instant::now() < deadline,
crates/camel-processor/src/aggregator.rs:2602:            tokio::time::sleep(Duration::from_millis(20)).await;
crates/camel-processor/src/aggregator.rs:2779:            let outcome = tokio::time::timeout(Duration::from_secs(2), async {
crates/camel-processor/src/aggregator.rs:2854:        let emitted = tokio::time::timeout(Duration::from_secs(2), late_rx.recv())
crates/camel-processor/src/aggregator.rs:2870:            tokio::time::timeout(Duration::from_millis(600), late_rx.recv())
crates/camel-processor/src/aggregator.rs:3336:        tokio::time::sleep(Duration::from_millis(50)).await;
crates/camel-processor/src/aggregator.rs:3412:        tokio::time::sleep(Duration::from_millis(50)).await;
crates/camel-processor/src/cache_eip.rs:897:                        .map(|t| t <= SystemTime::now())
crates/camel-processor/src/cache_eip.rs:1862:                expires_at: Some(SystemTime::now() - Duration::from_millis(1)),
crates/camel-processor/src/cache_eip.rs:1895:                expires_at: Some(SystemTime::now() + Duration::from_secs(3600)),
crates/camel-processor/src/cache_eip.rs:2719:            if let Ok(done) = tokio::time::timeout(Duration::from_millis(50), waiter).await {
crates/camel-processor/src/cache_eip.rs:2726:        let leader_ex = match tokio::time::timeout(Duration::from_secs(5), leader)
crates/camel-processor/src/cache_eip.rs:2734:        let w1_ex = match tokio::time::timeout(Duration::from_secs(5), w1)
crates/camel-processor/src/cache_eip.rs:2742:        let w2_ex = match tokio::time::timeout(Duration::from_secs(5), w2)
crates/camel-processor/src/cache_eip.rs:2783:            if let Ok(done) = tokio::time::timeout(Duration::from_millis(50), waiter).await {
crates/camel-processor/src/cache_eip.rs:2836:        if let Ok(done) = tokio::time::timeout(Duration::from_millis(50), &mut w1).await {
crates/camel-processor/src/cache_eip.rs:2889:        if let Ok(done) = tokio::time::timeout(Duration::from_millis(50), &mut w1).await {
crates/camel-processor/src/cache_eip.rs:2897:        let joined = tokio::time::timeout(Duration::from_secs(1), w1)
crates/camel-processor/src/circuit_breaker.rs:818:        tokio::time::sleep(Duration::from_millis(60)).await;
crates/camel-processor/src/circuit_breaker.rs:848:        tokio::time::sleep(Duration::from_millis(60)).await;
crates/camel-processor/src/circuit_breaker.rs:971:        tokio::time::sleep(Duration::from_millis(10)).await;
crates/camel-processor/src/circuit_breaker.rs:1000:        tokio::time::sleep(Duration::from_millis(10)).await;
crates/camel-processor/src/circuit_breaker.rs:1092:        tokio::time::sleep(Duration::from_millis(10)).await;
crates/camel-processor/src/circuit_breaker.rs:1166:                tokio::time::timeout(Duration::from_secs(5), barrier.wait())
crates/camel-processor/src/circuit_breaker.rs:1225:            tokio::time::sleep(open_duration + Duration::from_millis(10)).await; // allow-test-sleep: expiry timer is the behavior under test
crates/camel-processor/src/circuit_breaker.rs:1233:                    tokio::time::timeout(Duration::from_secs(5), barrier.wait())
crates/camel-processor/src/circuit_breaker.rs:1306:                tokio::time::timeout(Duration::from_secs(5), barrier.wait())
crates/camel-processor/src/circuit_breaker.rs:1346:        tokio::time::sleep(open_duration + Duration::from_millis(10)).await; // allow-test-sleep: expiry timer is the behavior under test
crates/camel-processor/src/circuit_breaker.rs:1380:        tokio::time::sleep(Duration::from_millis(50)).await; // allow-test-sleep: expiry timer is the behavior under test
crates/camel-processor/src/circuit_breaker.rs:1407:        tokio::time::sleep(Duration::from_millis(50)).await; // allow-test-sleep: expiry timer is the behavior under test
crates/camel-processor/src/circuit_breaker.rs:1443:        tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: expiry timer is the behavior under test
crates/camel-processor/src/circuit_breaker.rs:1497:        tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: expiry timer is the behavior under test
crates/camel-processor/src/delayer.rs:29:            // `Duration::from_millis(u64::MAX)` + `Instant::now()` overflows
crates/camel-processor/src/delayer.rs:74:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:92:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:106:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:123:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:140:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:157:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:170:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:200:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:227:        let start = Instant::now();
crates/camel-processor/src/delayer.rs:240:    /// elapsed is measured with `tokio::time::Instant`, never with `clock::now()`.
crates/camel-processor/src/delayer.rs:245:        tokio::time::timeout(Duration::from_secs(30), async {
crates/camel-processor/src/delayer.rs:253:            let virtual_start = tokio::time::Instant::now();
crates/camel-processor/src/error_handler.rs:1395:        let start = Instant::now();
crates/camel-processor/src/idempotent_consumer_tests.rs:152:        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
crates/camel-processor/src/idempotent_consumer_tests.rs:173:        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
crates/camel-processor/src/idempotent_consumer_tests.rs:587:        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
crates/camel-processor/src/idempotent_consumer_tests.rs:671:        Instant::now,
crates/camel-processor/src/idempotent_consumer_tests.rs:2129:    let clock = Arc::new(std::sync::Mutex::new(Instant::now()));
crates/camel-processor/src/idempotent_consumer_tests.rs:2179:        AbandonedTokenRegistry::new(Instant::now),
crates/camel-processor/src/idempotent_consumer_tests.rs:2267:    let joined = tokio::time::timeout(Duration::from_secs(5), task)
crates/camel-processor/src/idempotent_consumer_tests.rs:2278:        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2322:    let joined = tokio::time::timeout(Duration::from_secs(5), task)
crates/camel-processor/src/idempotent_consumer_tests.rs:2338:        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2381:    let joined = tokio::time::timeout(Duration::from_secs(5), task)
crates/camel-processor/src/idempotent_consumer_tests.rs:2396:        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2435:        tokio::time::timeout(Duration::from_secs(5), segment.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2451:        tokio::time::timeout(Duration::from_secs(5), segment.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2474:        tokio::time::timeout(Duration::from_secs(5), segment.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2508:        tokio::time::timeout(Duration::from_secs(5), first.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2534:        tokio::time::timeout(Duration::from_secs(5), restarted.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2557:        tokio::time::timeout(Duration::from_secs(5), restarted.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2727:        tokio::time::timeout(Duration::from_secs(5), racer.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:2756:    let first_outcome = tokio::time::timeout(Duration::from_secs(5), first_task)
crates/camel-processor/src/idempotent_consumer_tests.rs:2993:    let joined = tokio::time::timeout(Duration::from_secs(5), first_task)
crates/camel-processor/src/idempotent_consumer_tests.rs:3012:    let joined = tokio::time::timeout(Duration::from_secs(5), second_task)
crates/camel-processor/src/idempotent_consumer_tests.rs:3035:        tokio::time::timeout(Duration::from_secs(5), third.run(exchange_with_id(KEY)))
crates/camel-processor/src/idempotent_consumer_tests.rs:3076:    let clock = Arc::new(std::sync::Mutex::new(Instant::now()));
crates/camel-processor/src/idempotent_consumer_tests.rs:3102:    let joined = tokio::time::timeout(Duration::from_secs(5), first_task)
crates/camel-processor/src/idempotent_consumer_tests.rs:3124:        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
crates/languages/camel-language-simple/src/lib.rs:1400:            SystemTime::now()
crates/languages/camel-language-simple/src/lib.rs:1410:            SystemTime::now()
```

### Per-hit verdicts

Legend: `test` = external `*_tests.rs` file or inside the named `#[cfg(test)] mod tests` region start line; `comment` = comment/doc-comment prose, not a call site; `PROD` = production execution path (only the single exempt `cache_eip.rs` site is allowed).

| # | hit | verdict |
|---|---|---|
| 1 | `crates/camel-processor/src/multicast_segment_tests.rs:195` | test — external `*_tests.rs` file |
| 2 | `crates/camel-processor/src/multicast_segment_tests.rs:276` | test — external `*_tests.rs` file |
| 3 | `crates/camel-processor/src/multicast_segment_tests.rs:437` | test — external `*_tests.rs` file |
| 4 | `crates/camel-processor/src/recipient_list.rs:245` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 5 | `crates/camel-processor/src/recipient_list.rs:508` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 6 | `crates/camel-processor/src/recipient_list.rs:510` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 7 | `crates/camel-processor/src/recipient_list.rs:530` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 8 | `crates/camel-processor/src/recipient_list.rs:602` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 9 | `crates/camel-processor/src/recipient_list.rs:891` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 10 | `crates/camel-processor/src/recipient_list.rs:1106` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 11 | `crates/camel-processor/src/recipient_list.rs:1111` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 12 | `crates/camel-processor/src/recipient_list.rs:1123` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 13 | `crates/camel-processor/src/recipient_list.rs:1190` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 14 | `crates/camel-processor/src/recipient_list.rs:1255` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 15 | `crates/camel-processor/src/recipient_list.rs:1309` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 16 | `crates/camel-processor/src/recipient_list.rs:1321` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 17 | `crates/camel-processor/src/recipient_list.rs:1394` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 18 | `crates/camel-processor/src/recipient_list.rs:1403` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 19 | `crates/camel-processor/src/recipient_list.rs:1440` | test — `mod tests` (cfg(test) at 235, `mod tests` at 236) |
| 20 | `crates/camel-processor/src/resequencer/batch.rs:596` | test — `mod tests` (cfg(test) at 489, `mod tests` at 490) |
| 21 | `crates/camel-processor/src/resequencer/batch.rs:837` | test — `mod tests` (cfg(test) at 489, `mod tests` at 490) |
| 22 | `crates/camel-processor/src/resequencer/mod.rs:578` | test — `mod tests` (cfg(test) at 574, `mod tests` at 575) |
| 23 | `crates/camel-processor/src/resequencer/mod.rs:643` | test — `mod tests` (cfg(test) at 574, `mod tests` at 575) |
| 24 | `crates/camel-processor/src/resequencer/mod.rs:694` | test — `mod tests` (cfg(test) at 574, `mod tests` at 575) |
| 25 | `crates/camel-processor/src/resequencer/mod.rs:804` | test — `mod tests` (cfg(test) at 574, `mod tests` at 575) |
| 26 | `crates/camel-processor/src/resequencer/mod.rs:807` | test — `mod tests` (cfg(test) at 574, `mod tests` at 575) |
| 27 | `crates/camel-processor/src/resequencer/mod.rs:811` | test — `mod tests` (cfg(test) at 574, `mod tests` at 575) |
| 28 | `crates/camel-processor/src/resequencer/stream.rs:512` | test — `mod tests` (cfg(test) at 415, `mod tests` at 416) |
| 29 | `crates/camel-processor/src/resequencer/stream.rs:769` | test — `mod tests` (cfg(test) at 415, `mod tests` at 416) |
| 30 | `crates/camel-processor/src/split_segment.rs:705` | test — `mod tests` (cfg(test) at 426, `mod tests` at 427) |
| 31 | `crates/camel-processor/src/split_segment.rs:803` | test — `mod tests` (cfg(test) at 426, `mod tests` at 427) |
| 32 | `crates/camel-processor/src/split_segment.rs:949` | test — `mod tests` (cfg(test) at 426, `mod tests` at 427) |
| 33 | `crates/camel-processor/src/tar_splitter.rs:1471` | test — `mod tests` (cfg(test) at 617, `mod tests` at 618) |
| 34 | `crates/camel-processor/src/tar_splitter.rs:1480` | test — `mod tests` (cfg(test) at 617, `mod tests` at 618) |
| 35 | `crates/camel-processor/src/tar_splitter.rs:1509` | test — `mod tests` (cfg(test) at 617, `mod tests` at 618) |
| 36 | `crates/camel-processor/src/tar_splitter.rs:1521` | test — `mod tests` (cfg(test) at 617, `mod tests` at 618) |
| 37 | `crates/camel-processor/src/tar_splitter.rs:1530` | test — `mod tests` (cfg(test) at 617, `mod tests` at 618) |
| 38 | `crates/camel-processor/src/tar_splitter.rs:1548` | test — `mod tests` (cfg(test) at 617, `mod tests` at 618) |
| 39 | `crates/camel-processor/src/throttler.rs:217` | test — `mod tests` (cfg(test) at 164, `mod tests` at 165) |
| 40 | `crates/camel-processor/src/throttler.rs:391` | test — `mod tests` (cfg(test) at 164, `mod tests` at 165) |
| 41 | `crates/camel-processor/src/throttler.rs:415` | test — `mod tests` (cfg(test) at 164, `mod tests` at 165) |
| 42 | `crates/camel-processor/src/wire_tap.rs:469` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 43 | `crates/camel-processor/src/wire_tap.rs:524` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 44 | `crates/camel-processor/src/wire_tap.rs:538` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 45 | `crates/camel-processor/src/wire_tap.rs:561` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 46 | `crates/camel-processor/src/wire_tap.rs:580` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 47 | `crates/camel-processor/src/wire_tap.rs:582` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 48 | `crates/camel-processor/src/wire_tap.rs:650` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 49 | `crates/camel-processor/src/wire_tap.rs:665` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 50 | `crates/camel-processor/src/wire_tap.rs:677` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 51 | `crates/camel-processor/src/wire_tap.rs:695` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 52 | `crates/camel-processor/src/wire_tap.rs:773` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 53 | `crates/camel-processor/src/wire_tap.rs:794` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 54 | `crates/camel-processor/src/wire_tap.rs:818` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 55 | `crates/camel-processor/src/wire_tap.rs:850` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 56 | `crates/camel-processor/src/wire_tap.rs:855` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 57 | `crates/camel-processor/src/wire_tap.rs:883` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 58 | `crates/camel-processor/src/wire_tap.rs:888` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 59 | `crates/camel-processor/src/wire_tap.rs:1024` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 60 | `crates/camel-processor/src/wire_tap.rs:1050` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 61 | `crates/camel-processor/src/wire_tap.rs:1096` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 62 | `crates/camel-processor/src/wire_tap.rs:1099` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 63 | `crates/camel-processor/src/wire_tap.rs:1127` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 64 | `crates/camel-processor/src/wire_tap.rs:1130` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 65 | `crates/camel-processor/src/wire_tap.rs:1159` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 66 | `crates/camel-processor/src/wire_tap.rs:1179` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 67 | `crates/camel-processor/src/wire_tap.rs:1187` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 68 | `crates/camel-processor/src/wire_tap.rs:1279` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 69 | `crates/camel-processor/src/wire_tap.rs:1302` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 70 | `crates/camel-processor/src/wire_tap.rs:1322` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 71 | `crates/camel-processor/src/wire_tap.rs:1325` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 72 | `crates/camel-processor/src/wire_tap.rs:1353` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 73 | `crates/camel-processor/src/wire_tap.rs:1372` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 74 | `crates/camel-processor/src/wire_tap.rs:1386` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 75 | `crates/camel-processor/src/wire_tap.rs:1391` | test — `mod tests` (cfg(test) at 417, `mod tests` at 418) |
| 76 | `crates/camel-processor/src/zip_splitter.rs:790` | test — `mod tests` (cfg(test) at 412, `mod tests` at 413) |
| 77 | `crates/camel-processor/src/zip_splitter.rs:806` | test — `mod tests` (cfg(test) at 412, `mod tests` at 413) |
| 78 | `crates/camel-processor/src/zip_splitter.rs:839` | test — `mod tests` (cfg(test) at 412, `mod tests` at 413) |
| 79 | `crates/camel-processor/src/zip_splitter.rs:851` | test — `mod tests` (cfg(test) at 412, `mod tests` at 413) |
| 80 | `crates/camel-processor/src/zip_splitter.rs:864` | test — `mod tests` (cfg(test) at 412, `mod tests` at 413) |
| 81 | `crates/camel-processor/src/zip_splitter.rs:882` | test — `mod tests` (cfg(test) at 412, `mod tests` at 413) |
| 82 | `crates/camel-processor/src/aggregator.rs:1829` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 83 | `crates/camel-processor/src/aggregator.rs:1853` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 84 | `crates/camel-processor/src/aggregator.rs:1873` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 85 | `crates/camel-processor/src/aggregator.rs:1878` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 86 | `crates/camel-processor/src/aggregator.rs:1886` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 87 | `crates/camel-processor/src/aggregator.rs:1931` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 88 | `crates/camel-processor/src/aggregator.rs:2024` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 89 | `crates/camel-processor/src/aggregator.rs:2047` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 90 | `crates/camel-processor/src/aggregator.rs:2083` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 91 | `crates/camel-processor/src/aggregator.rs:2277` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 92 | `crates/camel-processor/src/aggregator.rs:2454` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 93 | `crates/camel-processor/src/aggregator.rs:2458` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 94 | `crates/camel-processor/src/aggregator.rs:2465` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 95 | `crates/camel-processor/src/aggregator.rs:2561` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 96 | `crates/camel-processor/src/aggregator.rs:2587` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 97 | `crates/camel-processor/src/aggregator.rs:2599` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 98 | `crates/camel-processor/src/aggregator.rs:2602` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 99 | `crates/camel-processor/src/aggregator.rs:2779` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 100 | `crates/camel-processor/src/aggregator.rs:2854` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 101 | `crates/camel-processor/src/aggregator.rs:2870` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 102 | `crates/camel-processor/src/aggregator.rs:3336` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 103 | `crates/camel-processor/src/aggregator.rs:3412` | test — `mod tests` (cfg(test) at 1322, `mod tests` at 1323) |
| 104 | `crates/camel-processor/src/cache_eip.rs:897` | PROD — exempt (line above is `// clock-seam exemption: CacheEntry::expires_at is std SystemTime`) |
| 105 | `crates/camel-processor/src/cache_eip.rs:1862` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 106 | `crates/camel-processor/src/cache_eip.rs:1895` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 107 | `crates/camel-processor/src/cache_eip.rs:2719` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 108 | `crates/camel-processor/src/cache_eip.rs:2726` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 109 | `crates/camel-processor/src/cache_eip.rs:2734` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 110 | `crates/camel-processor/src/cache_eip.rs:2742` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 111 | `crates/camel-processor/src/cache_eip.rs:2783` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 112 | `crates/camel-processor/src/cache_eip.rs:2836` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 113 | `crates/camel-processor/src/cache_eip.rs:2889` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 114 | `crates/camel-processor/src/cache_eip.rs:2897` | test — `mod tests` (cfg(test) at 1220, `mod tests` at 1221) |
| 115 | `crates/camel-processor/src/circuit_breaker.rs:818` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 116 | `crates/camel-processor/src/circuit_breaker.rs:848` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 117 | `crates/camel-processor/src/circuit_breaker.rs:971` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 118 | `crates/camel-processor/src/circuit_breaker.rs:1000` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 119 | `crates/camel-processor/src/circuit_breaker.rs:1092` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 120 | `crates/camel-processor/src/circuit_breaker.rs:1166` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 121 | `crates/camel-processor/src/circuit_breaker.rs:1225` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 122 | `crates/camel-processor/src/circuit_breaker.rs:1233` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 123 | `crates/camel-processor/src/circuit_breaker.rs:1306` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 124 | `crates/camel-processor/src/circuit_breaker.rs:1346` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 125 | `crates/camel-processor/src/circuit_breaker.rs:1380` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 126 | `crates/camel-processor/src/circuit_breaker.rs:1407` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 127 | `crates/camel-processor/src/circuit_breaker.rs:1443` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 128 | `crates/camel-processor/src/circuit_breaker.rs:1497` | test — `mod tests` (cfg(test) at 666, `mod tests` at 667) |
| 129 | `crates/camel-processor/src/delayer.rs:29` | comment |
| 130 | `crates/camel-processor/src/delayer.rs:74` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 131 | `crates/camel-processor/src/delayer.rs:92` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 132 | `crates/camel-processor/src/delayer.rs:106` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 133 | `crates/camel-processor/src/delayer.rs:123` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 134 | `crates/camel-processor/src/delayer.rs:140` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 135 | `crates/camel-processor/src/delayer.rs:157` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 136 | `crates/camel-processor/src/delayer.rs:170` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 137 | `crates/camel-processor/src/delayer.rs:200` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 138 | `crates/camel-processor/src/delayer.rs:227` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 139 | `crates/camel-processor/src/delayer.rs:240` | comment |
| 140 | `crates/camel-processor/src/delayer.rs:245` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 141 | `crates/camel-processor/src/delayer.rs:253` | test — `mod tests` (cfg(test) at 59, `mod tests` at 60) |
| 142 | `crates/camel-processor/src/error_handler.rs:1395` | test — `mod tests` (cfg(test) at 1081, `mod tests` at 1082) |
| 143 | `crates/camel-processor/src/idempotent_consumer_tests.rs:152` | test — external `*_tests.rs` file |
| 144 | `crates/camel-processor/src/idempotent_consumer_tests.rs:173` | test — external `*_tests.rs` file |
| 145 | `crates/camel-processor/src/idempotent_consumer_tests.rs:587` | test — external `*_tests.rs` file |
| 146 | `crates/camel-processor/src/idempotent_consumer_tests.rs:671` | test — external `*_tests.rs` file |
| 147 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2129` | test — external `*_tests.rs` file |
| 148 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2179` | test — external `*_tests.rs` file |
| 149 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2267` | test — external `*_tests.rs` file |
| 150 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2278` | test — external `*_tests.rs` file |
| 151 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2322` | test — external `*_tests.rs` file |
| 152 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2338` | test — external `*_tests.rs` file |
| 153 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2381` | test — external `*_tests.rs` file |
| 154 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2396` | test — external `*_tests.rs` file |
| 155 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2435` | test — external `*_tests.rs` file |
| 156 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2451` | test — external `*_tests.rs` file |
| 157 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2474` | test — external `*_tests.rs` file |
| 158 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2508` | test — external `*_tests.rs` file |
| 159 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2534` | test — external `*_tests.rs` file |
| 160 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2557` | test — external `*_tests.rs` file |
| 161 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2727` | test — external `*_tests.rs` file |
| 162 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2756` | test — external `*_tests.rs` file |
| 163 | `crates/camel-processor/src/idempotent_consumer_tests.rs:2993` | test — external `*_tests.rs` file |
| 164 | `crates/camel-processor/src/idempotent_consumer_tests.rs:3012` | test — external `*_tests.rs` file |
| 165 | `crates/camel-processor/src/idempotent_consumer_tests.rs:3035` | test — external `*_tests.rs` file |
| 166 | `crates/camel-processor/src/idempotent_consumer_tests.rs:3076` | test — external `*_tests.rs` file |
| 167 | `crates/camel-processor/src/idempotent_consumer_tests.rs:3102` | test — external `*_tests.rs` file |
| 168 | `crates/camel-processor/src/idempotent_consumer_tests.rs:3124` | test — external `*_tests.rs` file |
| 169 | `crates/languages/camel-language-simple/src/lib.rs:1400` | test — `mod tests` (cfg(test) at 101, `mod tests` at 102) |
| 170 | `crates/languages/camel-language-simple/src/lib.rs:1410` | test — `mod tests` (cfg(test) at 101, `mod tests` at 102) |

PROD-hit count: **1**. The only PROD hit is `crates/camel-processor/src/cache_eip.rs:897` (`SystemTime::now()`), and the line directly above it (line 896) is the indented comment `// clock-seam exemption: CacheEntry::expires_at is std SystemTime` — verified by direct file read. Every other hit is `test` or `comment`.

## 2. Scope invariants

All commands run from the worktree root at HEAD `d3f082469`.

| invariant | command | output | exit code | result |
|---|---|---|---|---|
| Landed requirement bytes untouched | `git diff --stat 8c1bf87fb..HEAD -- openspec/specs/` | `(empty)` | `0` | PASS (empty) |
| Frozen clock seam | `git diff 8c1bf87fb..HEAD -- crates/camel-api/src/clock.rs` | `(empty)` | `0` | PASS (empty) |
| No out-of-scope crate (`camel-core`, `camel-component-api`) | `git diff --name-only 8c1bf87fb..HEAD \| grep -E "camel-core\|camel-component-api"` | `(empty)` | `1` | PASS (empty; `grep` exits 1 on no match) |
| Only this task's `verification.md` untracked at end | `git status --short` | see final status below | `0` | PASS |

Final `git status --short` (recorded after writing this file; worktree clean except this untracked evidence file):

```text
?? openspec/changes/clock-call-sites/verification.md
```

## 3. Changed-files confirmation (`--stat` diff)

Command: `git diff 8c1bf87fb..HEAD --stat -- crates/`

```text
 crates/camel-processor/src/aggregator.rs           | 17 ++++---
 crates/camel-processor/src/cache_eip.rs            |  1 +
 crates/camel-processor/src/circuit_breaker.rs      | 17 ++++---
 crates/camel-processor/src/delayer.rs              | 31 +++++++++++-
 crates/camel-processor/src/dynamic_router.rs       |  6 +--
 crates/camel-processor/src/error_handler.rs        |  5 +-
 crates/camel-processor/src/idempotent_consumer.rs  | 12 ++---
 crates/camel-processor/src/multicast_segment.rs    |  3 +-
 crates/camel-processor/src/resequencer/batch.rs    |  3 +-
 crates/camel-processor/src/resequencer/mod.rs      | 13 +++--
 crates/camel-processor/src/resequencer/stream.rs   |  3 +-
 crates/camel-processor/src/throttler.rs            | 59 ++++++++++++++++++++--
 crates/camel-processor/src/wire_tap.rs             |  3 +-
 crates/languages/camel-language-simple/src/date.rs |  4 +-
 14 files changed, 132 insertions(+), 45 deletions(-)
```

Exit code: `0`. Every changed source file is named in design.md's audit table (with the annotation-only entries included in its annotation paragraph):

- `crates/camel-processor/src/throttler.rs` — audit table + annotation paragraph (`last_refill`)
- `crates/camel-processor/src/delayer.rs` — audit table + Task 1.6 determinism test
- `crates/camel-processor/src/circuit_breaker.rs` — audit table + annotation paragraph (`opened_at`, `with_transition`)
- `crates/camel-processor/src/aggregator.rs` — audit table + annotation paragraph (`last_updated`)
- `crates/camel-processor/src/resequencer/mod.rs` — audit table + annotation paragraph (`last_inout_warn`)
- `crates/camel-processor/src/resequencer/batch.rs` — audit table
- `crates/camel-processor/src/resequencer/stream.rs` — audit table
- `crates/camel-processor/src/wire_tap.rs` — audit table
- `crates/camel-processor/src/multicast_segment.rs` — audit table
- `crates/camel-processor/src/dynamic_router.rs` — audit table
- `crates/camel-processor/src/idempotent_consumer.rs` — audit table + annotation paragraph (`entries`, `now`, `new` parameter)
- `crates/camel-processor/src/error_handler.rs` — audit table
- `crates/camel-processor/src/cache_eip.rs` — exempt site comment (Kept on std/tokio table + Task 1.5)
- `crates/languages/camel-language-simple/src/date.rs` — audit table

File-level confirmation: PASS — 14 files changed, all 14 named in design.md's audit table / annotation paragraph / exempt-site table; no unlisted crate file changed. The `--name-only` out-of-scope check above is empty.

## 4. Mission gate results

All ten commands run in the worktree at HEAD `d3f082469`; outputs tail-checked, exit codes recorded verbatim.

| # | command | exit code |
|---|---|---|
| 1 | `cargo test -p camel-processor` | `0` |
| 2 | `cargo test -p camel-language-simple` | `0` |
| 3 | `cargo test -p camel-api` | `0` |
| 4 | `cargo clippy -p camel-processor -p camel-language-simple -p camel-api --all-targets -- -D warnings` | `0` |
| 5 | `cargo fmt --check --all` | `0` |
| 6 | `cargo xtask lint-unwrap` | `0` |
| 7 | `cargo xtask lint-test-sleep` | `0` |
| 8 | `cargo xtask lint-unbounded-wait` | `0` |
| 9 | `cargo xtask lint-context-citations` | `0` |
| 10 | `openspec validate clock-call-sites --type change` | `0` |

Result: all ten gates exited `0`.

## 5. Per-task operation table (reconciled against design.md audit table)

Design.md audit table count: **27 processor operations + 1 camel-language-simple operation**, **8 type annotations** (not counted as operations), and **1 kept/exempt site** (`cache_eip.rs`, comment only).

| task | file:line (audit anchor) | before | after | kind | verification |
|---|---|---|---|---|---|
| 1.1 | `throttler.rs:22,27` | `Instant::now()` ×2 | `clock::now()` | op | grep clean; test+clippy pass |
| 1.1 | `throttler.rs:142` | `tokio::time::sleep(wait_time)` | `clock::sleep(wait_time)` | op | grep clean |
| 1.1 | `throttler.rs:12` | `last_refill: Instant` | `last_refill: clock::Instant` | annotation | diff stat |
| 1.1 | `delayer.rs:51` | `tokio::time::sleep(from_millis)` | `clock::sleep(...)` | op | grep clean |
| 1.2 | `circuit_breaker.rs:353,380,612,638` | `Instant::now()` ×4 | `clock::now()` | op | grep clean |
| 1.2 | `circuit_breaker.rs:72` | `at.elapsed() >= open_duration` | `clock::now().duration_since(at) >= open_duration` | op | diff |
| 1.2 | `circuit_breaker.rs:32` | `opened_at: Mutex<Option<Instant>>` | `opened_at: Mutex<Option<clock::Instant>>` | annotation | diff stat |
| 1.2 | `circuit_breaker.rs:59` | `with_transition(&mut Option<Instant>)` | `with_transition(&mut Option<clock::Instant>)` | annotation | diff stat |
| 1.2 | `aggregator.rs:219,226,236` | `Instant::now()` ×3 | `clock::now()` | op | grep clean |
| 1.2 | `aggregator.rs:563` | `tokio::time::timeout(5s, …)` | `clock::timeout(...)` | op | grep clean |
| 1.2 | `aggregator.rs:695,1192` | `tokio::time::sleep` (select arms) | `clock::sleep` | op | grep clean |
| 1.2 | `aggregator.rs:211` | `last_updated: Instant` | `last_updated: clock::Instant` | annotation | diff stat |
| 1.3 | `resequencer/mod.rs:350` | `Instant::now()` | `clock::now()` | op | grep clean |
| 1.3 | `resequencer/mod.rs:451,499` | `tokio::time::timeout(5s, handle)` ×2 | `clock::timeout(...)` | op | grep clean |
| 1.3 | `resequencer/mod.rs:122` | `last_inout_warn: Arc<TokioMutex<Option<Instant>>>` | `Arc<TokioMutex<Option<clock::Instant>>>` | annotation | diff stat |
| 1.3 | `resequencer/batch.rs:302` | `tokio::time::sleep` (gap select arm) | `clock::sleep` | op | grep clean |
| 1.3 | `resequencer/stream.rs:206` | `tokio::time::sleep` (gap select arm) | `clock::sleep` | op | grep clean |
| 1.3 | `wire_tap.rs:239` | `tokio::time::timeout(grace, …)` | `clock::timeout` | op | grep clean |
| 1.3 | `multicast_segment.rs:219` | `tokio::time::timeout(dur, outcome)` | `clock::timeout` | op | grep clean |
| 1.3 | `dynamic_router.rs:48` | `let start = Instant::now()` | `let start = clock::now()` | op | grep clean |
| 1.3 | `dynamic_router.rs:63` | `start.elapsed() > timeout` | `clock::now().duration_since(start) > timeout` | op | diff |
| 1.4 | `idempotent_consumer.rs:428` | `AbandonedTokenRegistry::new(Instant::now)` | `AbandonedTokenRegistry::new(clock::now)` | op | grep clean |
| 1.4 | `idempotent_consumer.rs:208` | `entries: HashMap<ReservationToken, Instant>` | `HashMap<ReservationToken, clock::Instant>` | annotation | diff stat |
| 1.4 | `idempotent_consumer.rs:211` | `now: Box<dyn Fn() -> Instant + Send + Sync>` | `Box<dyn Fn() -> clock::Instant + Send + Sync>` | annotation | diff stat |
| 1.4 | `idempotent_consumer.rs:216` | `new(now: impl Fn() -> Instant + Send + Sync + 'static)` | `impl Fn() -> clock::Instant + Send + Sync + 'static` | annotation | diff stat |
| 1.4 | `error_handler.rs:446,890` | `tokio::time::sleep(delay)` ×2 | `clock::sleep(delay)` | op | grep clean |
| 1.5 | `camel-language-simple/src/date.rs:222` | `std::time::SystemTime::now().duration_since(UNIX_EPOCH)` | `camel_api::wall_now().duration_since(camel_api::clock::UNIX_EPOCH)` | op (Simple) | grep clean |
| 1.5 | `cache_eip.rs:897 (design ≈896)` | `.map(|t| t <= SystemTime::now())` | kept on std; exemption comment added at line 896 | exempt site | 1 PROD hit, exempt comment directly above |

Reconciliation: processor operations = 4 (Task 1.1: throttler 3 + delayer 1) + 11 (Task 1.2: circuit breaker 5 + aggregator 6) + 9 (Task 1.3: resequencer 3+1+1, wire_tap 1, multicast_segment 1, dynamic_router 2) + 3 (Task 1.4: idempotent_consumer 1 + error_handler 2) = **27**; camel-language-simple operations = **1** (`date.rs`); total rewired operations = **28** (27 + 1). Type annotations = 1 (throttler) + 3 (circuit_breaker 2 + aggregator 1) + 1 (resequencer) + 3 (idempotent_consumer) = **8**. Exempt site = **1** (`cache_eip.rs`, comment only).

Task 1.6 (determinism proofs) touched only `delayer.rs` and `throttler.rs` test modules with two new paused-time tests; both crates' test suites exited 0 (section 4).

**Authority chain**: design.md `## Audit table — rewired production operations` and `## Kept on std/tokio directly (with reason)`; tasks.md Task 1.7. Reviewer `r_glm` checks the diff against the audit table and the 8 annotation lines.
