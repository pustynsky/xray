# Historical cache upgrade experiment (#483)

The consumer was Xray at `a434907d6911b10799101c21afd115d07718f24a`
(File v3, Content v5, Definition v22, Git v2). On Windows x64, all three
producer rows gave the expected load or refusal-and-recovery behavior for the
fixture below. This is a compatibility result for the measured layouts, not a
claim about all older releases or all repositories.

## Measured compatibility

| Producer | File list | Token content | Definitions | Git history |
|---|---|---|---|---|
| [v0.2.0 source](https://github.com/pustynsky/xray/tree/1db2aa6b14b75bb2b31d73ea45bbf69e12db8603), historical wire verified on this fixture | v2: refuse, explicit rebuild | v3: refuse in CLI, rebuild on MCP startup | v3: rebuild on MCP startup | v1: reject during decode, rebuild on MCP startup |
| [v0.9.3](https://github.com/pustynsky/xray/tree/a6ce766055e95157be3d6680b5d5ed680d0545e3), original lock | v2: refuse, explicit rebuild | v4: refuse in CLI, rebuild on MCP startup | v11: rebuild on MCP startup | v2: reuse |
| [v0.10.1](https://github.com/pustynsky/xray/tree/09e37ddd1e2d5fd2c3f7f2f6ad682165a5d21c16), original lock | v3: reuse | v5: reuse in CLI and MCP | v12: rebuild on MCP startup | v2: reuse |

- **Direct loaders:** The consumer rejected every incompatible artifact.
  The file, content and definition errors named the actual and expected
  versions. Git v1 returned `LZ4 deserialization failed: io error: failed to
  fill whole buffer`. Git deserializes before checking the version, so the
  diagnostic is a decode error rather than a version mismatch. The same
  artifact loaded in the historical reader.
- **CLI:** `fast` and `grep` exited 1 for selected incompatible caches,
  identified the mismatch and printed the corresponding `xray index` or
  `xray content-index` recovery command. Neither overwrote the old payload.
  Explicit rebuild restored the same results as a fresh build. Compatible
  CLI queries neither rejected nor rewrote the payload.
- **MCP:** For the pre-sharded row, startup recorded content, definitions and
  Git cache misses and built loadable replacements. v0.9.3 reused the Git
  cache, and v0.10.1 reused both content and Git. The measured cache hits
  left the payloads unchanged **while the server was live**. Graceful
  shutdown can reserialize content and definitions even on a hit, so
  post-shutdown hash equality is not a cache-hit oracle. All three restarts
  loaded the current content, definition and Git artifacts from disk.
- **Fresh control:** The expected filename was `Needle483.rs`; its sole
  `probe483` token and function were on line 1. The absent filename and
  token or definition query found no matches. The cached Git history
  returned the same two ordered commit hashes as `noCache: true` and
  identified the fixture HEAD and `source=git-cache`; a live Git fallback
  alone was not counted as a successful cache run.

## Reproduce the measurement

1. Use a disposable directory within the checkout's ignored `target`.
   Extract the full producer and consumer commits with
   `git archive --format=tar --output=<archive> <full-sha>` and
   `tar -xf <archive> -C <disposable-source-dir>`. Use the same canonical
   fixture path throughout, distinct cache directories, and a private
   `CARGO_TARGET_DIR`. The measurement used Rust 1.99.1
   (`58cf8f9c3`), `x86_64-pc-windows-msvc` and the default
   `lang-csharp`, `lang-typescript`, `lang-rust` and `lang-xml` features.
   The v0.9.3 and v0.10.1 releases built with
   `cargo build --locked --offline --bin xray`. For v0.10.1 a disposable
   Cargo cache reused already-available registry archives from two caches,
   verifying each reused archive's SHA-256 against its unmodified lock.
2. In a separate fixture directory, initialize `git init --object-format=sha1
   -b main` with no templates, hooks or external Git configuration. Stage
   `Needle483.rs` containing `pub fn probe483() {}` followed by LF and commit
   `First fixture commit` at `2026-01-01T10:00:00Z`. Append
   `// fixture updated` followed by LF and commit `Second fixture commit` at
   `2026-01-02T10:00:00Z`. Use `Fixture <fixture@example.invalid>` for
   author and committer, the same author/committer date and no CRLF
   conversion. The measured HEAD was
   `e291d03964b6971c491dd0f1a821de45bf018389`; its parent was
   `2c95207a0114402dccbf9520ed843e30a09866c8`.
3. Use a disposable Rust entry point with the archive's original modules
   (a second, auto-discovered `src/bin` target; no change to the original
   driver). With the canonical fixture root, set `threads=1`, `ext=rs`
   for content and definitions, and otherwise use normal traversal
   defaults. Call `build_index` / `save_index`,
   `build_content_index` / `save_content_index`,
   `build_definition_index` / `save_definition_index`, and
   `GitHistoryCache::build(root, "main")` / `save_to_disk` with
   `GitHistoryCache::cache_path_for(root, cache_dir)`. Use explicit cache
   directories for these calls. Build the entry point with
   `cargo build --locked --offline --bin issue483_probe`. Record the
   producer's actual versions and check positive fixture contents through
   the producer's own loaders. Preserve payloads, names and `.meta`
   sidecars for the consumer runs; do not rewrite the version fields.
4. First call the consumer's `load_index`, `load_content_index`,
   `load_definition_index` and `GitHistoryCache::load_from_disk` with the
   historical artifacts. Compare successful loads against fresh current
   payloads. For public Windows runs, the disposable consumer build
   changed only the implementation of `index_dir()` to require a
   canonical direct child of the experiment's scratch data directory
   and a matching marker. It has no fallback. Verify unset path, outside
   path, missing marker and wrong marker all fail at `xray info` before
   using the binary. Verify the valid `info` case reports the exact
   isolated directory. Build that disposable CLI with
   `cargo build --locked --offline --bin xray`; do not run the installed
   binary for this experiment. Disable update checks with
   `XRAY_CHECK_UPDATES=0`.
5. On one copy of each historical cache, run these public CLI commands.
   Use the explicit rebuild command only after a corresponding refusal;
   verify the payload hashes have not changed at the point of refusal.

   ```text
   xray fast Needle483 -d ROOT --files-only
   xray grep probe483 -d ROOT -e rs --exact --show-lines
   xray index -d ROOT
   xray content-index -d ROOT -e rs
   xray fast missing483 -d ROOT
   xray grep missing483 -d ROOT -e rs --exact
   ```

6. On separate untouched copies and an initially empty cache, run
   `xray serve --dir ROOT --ext rs --definitions --standalone --log-level
   debug --debug-log`. Initialize an MCP stdio connection, wait for
   `xray_info` to show content, definition and Git indexes ready in
   memory, and query:
   - `xray_grep`: `{"terms":["probe483"],"substring":false,"showLines":true}`;
     repeat with `missing483`.
   - `xray_definitions`: `{"name":["probe483"],"exactNameOnly":true}`;
     repeat with `missing483`.
   - `xray_git_history`: `{"repo":"ROOT","file":"Needle483.rs"}`; repeat
     with `noCache:true` for the live Git control.

   Compare exact result paths, line, symbol and ordered commit IDs with
   the fresh run. Check startup diagnostics plus `serveStartup`,
   `contentReady`, `definitionsReady` and `gitCacheReady` hit fields.
   Check hashes before EOF as well as after shutdown. Repeat startup
   with the recovered cache, verify hits, and use direct loaders again
   to check that saved replacements are usable.

### Pre-sharded producer proof

The complete v0.2.0 release did not build offline with its exact lock:
`crossbeam-epoch 0.9.18` was unavailable. The historical parallel walker
was not reproduced with its original dependencies. Instead the
experiment compiled the byte-verified v0.2.0 Rust sources in two
disposable harnesses, with independent builds and no changes to the
historical types, builder, saver or loader:

- The wire reference used the unchanged v0.9.3 manifest and lock. Its
  historical wire dependencies match v0.2.0 by version and registry
  checksum: `bincode 1.3.3`, `lz4_flex 0.11.6` (with frame support and
  `twox-hash 2.1.2`), `serde`, `serde_core` and `serde_derive 1.0.228`,
  and `serde_json 1.0.149`.
- The candidate used the unchanged consumer manifest and lock:
  the same bincode and LZ4 versions and frame features, but Serde
  1.0.230 and serde_json 1.0.157. It used the historical writer, not a
  downgraded current struct or a hand-written format.

Check `cargo tree --locked --offline --target x86_64-pc-windows-msvc
-e normal,build,features --format '{p} [{f}]'` on both harnesses.
For the single-file byte control, set the three index creation clocks
and Git build clock to `17`, retain only the `probe483` posting and
clear the content trigram tables. The four controlled LZ4S payloads and
four `.meta` sidecars were byte-identical across the two builds. Then
generate populated artifacts without those control changes. Load both
sets with the original v0.2.0 loaders, and independently decode each
entire frame after the `LZ4S` prefix using bincode fixed integers and
rejecting trailing decoded bytes. Require the exact fixture filename,
token line, definition and Git history stated above. Ordinary content
builds can serialize maps in different orders, so their output hashes
identify the measured artifacts, not a cross-run equality promise.

This proves historical wire validity on the fixture, including Git v1
from the original Git-log builder. It does not prove that the exact
v0.2.0 release's walker selects or orders every repository identically.
Other definition versions, pre-versioned caches and non-Windows
runtime behavior were not measured.

## Measured input payloads

These are SHA-256 values of the original payloads, before any consumer
run; `.meta` sidecars and output payloads were tracked separately for
the discovery and reuse checks.

| Producer | Cache (magic) | SHA-256 |
|---|---|---|
| v0.2.0 source | File (`LZ4S`) | `ec103915b831e62c6555b592b46a9efad5260f4c14ec678c3b29251513872ca5` |
| v0.2.0 source | Content (`LZ4S`) | `bfa064dda371032e60990b2cdcce51b8f23e8007bba68c770c6d2fd30daccbc3` |
| v0.2.0 source | Definitions (`LZ4S`) | `bffaa88ffdeddc25f69bfbd03ed6e0beac35e87bb3082da445bdecf3429ed9be` |
| v0.2.0 source | Git (`LZ4S`) | `f5e61405442b10f240bfbd537ee0f9147134881e1fd84327e066d763cf445f10` |
| v0.9.3 | File (`LZ4S`) | `415cd85652aec47fddd016d4d05f948fa44b19db4cab4b9cb8f8d8f97e2c1cfe` |
| v0.9.3 | Content (`XRYS`) | `f4ef2366e685fb73fdb70775fa1e450cda0fa216cfe9846b6d473bd45bbac190` |
| v0.9.3 | Definitions (`XRYS`) | `e65dba1ab7ae5ceca972d1df581a275d10fc2c8b2a7f4cf3774b22b04b775b3c` |
| v0.9.3 | Git (`LZ4S`) | `42e6e84c16a57132d1ec3e27b24cfde8c9261b0d1c0777fa7bc4cde7124676e6` |
| v0.10.1 | File (`LZ4S`) | `4ec281cd660105b77d03838eb93f1599e34605f37f4652d9c215261a2a9e63db` |
| v0.10.1 | Content (`XRYS`) | `f3b209b4f718ea983a5d5fdaea51459c4a38cca3be2105b6668e3225d30d44d8` |
| v0.10.1 | Definitions (`XRYS`) | `02f6688473b2c7aeb4493d6df850c85fada0e590912576de7ae740af6b5198c9` |
| v0.10.1 | Git (`LZ4S`) | `c7f4dc82faa20c438c60a891ef2a7b1f7ee07f2272f2e32a558a6a754322f6ee` |
