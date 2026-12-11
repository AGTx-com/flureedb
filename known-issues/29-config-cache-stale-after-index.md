# 29 — A state loaded after an index install can get the policy config the index replaced

Found on 27 November 2026 by a deployment probe of named-graph history reads, on a build of this fork; the code involved is unchanged from stock v4.2.9. Fixed by this change.

**Effect.** After a write changes a ledger's configuration (its config graph: `f:defaultAllow`, the policy source and the rest) and a background index build covers that write, a request served from a ledger state loaded without the ledger cache can run under the configuration the write replaced. History queries load the ledger that way. In the case found, a ledger's config allowed reads by default until one write set `f:defaultAllow false` and added a required read policy; once the index covered that write, a history query with no token read a named graph's history that the new policy closes. Queries of the current state, which go through the cached ledger, were refused as they should be. The probe caught it in about 3% of runs; once it waited for the background index to cover the policy write, it failed on every run.

**Cause.** `resolve_ledger_config_cached` (`fluree-db-api/src/policy_view.rs`) keeps one resolved config per loaded ledger (`fluree-db-api/src/ledger_manager.rs`), keyed by `Novelty::config_write_t`, the `t` of the last config write still in novelty. That marker is `0` whenever the last config write is at or below the index, so two different states share the key `0`:

1. A read resolves the config while the last config write is already indexed (after a restart, for example) and caches it under `0`.
2. A write changes the config, and a background index build covers it before any read resolves the config again.
3. A state loaded without the ledger cache now also carries marker `0`, hits the entry from step 1 and gets the old config.

`LedgerHandle::config_cache_clear` empties the entry when a ledger is reloaded, but not on this path.

**Fix.** The key is now the snapshot's index `t` plus the marker (`ConfigCacheKey`), so a state loaded after an index install never matches an entry cached before it. A miss only re-resolves the config.

**Workaround on an unfixed build.** Restart the server after changing a ledger's configuration: the cache starts empty, and the first read resolves the current config.

**Regression coverage** (`fluree-db-api`):

- `ledger_manager::tests::config_cache_marker_gated_and_fail_safe` also checks that an entry stored at index `t` 5 with marker `0` misses at index `t` 6 with the same marker.
- `view::fluree_ext::tests::read_path_populates_the_config_cache` reads with the new key.

No engine-level reproduction is recorded here. The deployment probe failed 3 of 3 runs on the unfixed build and passed 10 of 10 on the fixed one.

```sh
cargo test -p fluree-db-api --lib config_cache
```
