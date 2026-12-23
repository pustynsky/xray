//! Tests for git handler cache, noCache, date validation -- extracted from handlers_tests.rs.

use super::*;
use super::handlers_test_utils::make_empty_ctx;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
// ═══════════════════════════════════════════════════════════════════════
// Git handler cache tests
// ═══════════════════════════════════════════════════════════════════════

/// Helper: create a HandlerContext with a populated GitHistoryCache.
fn make_ctx_with_git_cache() -> HandlerContext {
    use crate::git::cache::*;
    use std::io::Cursor;

    // Build a mock cache from git-log-style input.
    // CACHE-002: production parser expects NUL-separated records (`git log -z`).
    // Fixture is written with `\n` for readability, then translated to NUL below.
    let log = concat!(
        "COMMIT:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa␞1700000000␞alice@example.com␞Alice␞Initial commit\n",
        "src/main.rs\n",
        "Cargo.toml\n",
        "\n",
        "COMMIT:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb␞1700001000␞bob@example.com␞Bob␞Add feature\n",
        "src/main.rs\n",
        "src/lib.rs\n",
        "\n",
        "COMMIT:cccccccccccccccccccccccccccccccccccccccc␞1700002000␞alice@example.com␞Alice␞Fix bug\n",
        "src/main.rs\n",
        "\n",
    );
    let nul_input: Vec<u8> = log.bytes().map(|b| if b == b'\n' { 0 } else { b }).collect();
    let reader = Cursor::new(nul_input);
    let mut builder = GitHistoryCache::builder();
    parse_git_log_stream(reader, &mut builder).expect("parse should succeed");
    let cache = GitHistoryCache::from_builder(
        builder,
        "abc123def456abc123def456abc123def456abc1".to_string(),
        "release/test".to_string(),
    );

    let mut ctx = make_empty_ctx();
    *ctx.git_cache.write().unwrap() = Some(cache);
    ctx.git_cache_ready = Arc::new(AtomicBool::new(true));
    ctx
}

fn run_fixture_git(repo: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git command");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn commit_fixture(repo: &Path, name: &str, email: &str, message: &str) {
    run_fixture_git(repo, &["add", "-A"]);
    let name_config = format!("user.name={name}");
    let email_config = format!("user.email={email}");
    run_fixture_git(
        repo,
        &[
            "-c",
            &name_config,
            "-c",
            &email_config,
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
}

fn commit_fixture_with_body(
    repo: &Path,
    name: &str,
    email: &str,
    subject: &str,
    body: &str,
) {
    run_fixture_git(repo, &["add", "-A"]);
    let name_config = format!("user.name={name}");
    let email_config = format!("user.email={email}");
    run_fixture_git(
        repo,
        &[
            "-c",
            &name_config,
            "-c",
            &email_config,
            "commit",
            "-q",
            "-m",
            subject,
            "-m",
            body,
        ],
    );
}

fn make_rename_history_repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::TempDir::new().expect("tempdir");
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);

    std::fs::write(repo.join("original.txt"), "content\n").unwrap();
    std::fs::write(repo.join("stable.txt"), "stable\n").unwrap();
    commit_fixture(
        &repo,
        "Original Author",
        "original@example.com",
        "add original",
    );

    run_fixture_git(&repo, &["mv", "original.txt", "middle.txt"]);
    commit_fixture_with_body(
        &repo,
        "Rename Author",
        "rename@example.com",
        "rename original to middle",
        "body-only-fallback-marker",
    );

    run_fixture_git(&repo, &["mv", "middle.txt", "final.txt"]);
    commit_fixture_with_body(
        &repo,
        "Rename Author",
        "rename@example.com",
        "rename middle to final",
        "body-only-tools-marker",
    );

    (temp, repo)
}

fn refresh_fixture_cache(ctx: &HandlerContext, repo: &Path) {
    let cache = crate::git::cache::GitHistoryCache::build(repo, "main")
        .expect("build git cache");
    *ctx.git_cache.write().unwrap() = Some(cache);
}

fn make_fixture_ctx(repo: &Path) -> HandlerContext {
    let mut ctx = make_empty_ctx();
    ctx.workspace
        .write()
        .unwrap()
        .set_dir(repo.to_string_lossy().into_owned());
    refresh_fixture_cache(&ctx, repo);
    ctx.git_cache_ready = Arc::new(AtomicBool::new(true));
    ctx
}

fn dispatch_git_json(ctx: &HandlerContext, tool: &str, args: Value) -> Value {
    let result = dispatch_tool(ctx, tool, &args);
    assert!(!result.is_error, "{tool} failed: {}", result.content[0].text);
    serde_json::from_str(&result.content[0].text).unwrap()
}

fn assert_git_timing(output: &Value, metrics: bool) {
    let summary = &output["summary"];
    let inner = summary["searchTimeMs"].as_f64()
        .unwrap_or_else(|| panic!("missing Git handler timing: {output}"));
    assert!(inner.is_finite() && inner >= 0.0, "{summary}");
    if let Some(elapsed) = summary["elapsedMs"].as_f64() {
        assert!(elapsed <= inner, "{summary}");
    }
    if metrics {
        let total = summary["totalTimeMs"].as_f64().expect("outer dispatch timing");
        assert!(inner <= total, "{summary}");
    } else {
        assert!(summary.get("totalTimeMs").is_none(), "{summary}");
    }
}

#[test]
fn test_git_timing_success_and_handler_errors() {
    let (_temp, repo) = make_rename_history_repo();
    let mut ctx = make_fixture_ctx(&repo);
    for metrics in [false, true] {
        ctx.metrics = metrics;
        for (tool, args, payload) in [
            ("xray_git_history", json!({"repo": repo, "file": "final.txt"}), "commits"),
            ("xray_git_diff", json!({"repo": repo, "file": "final.txt"}), "commits"),
            ("xray_git_authors", json!({"repo": repo}), "authors"),
            ("xray_git_activity", json!({"repo": repo}), "activity"),
            ("xray_git_blame", json!({"repo": repo, "file": "final.txt", "startLine": 1}), "blame"),
            ("xray_branch_status", json!({"repo": repo}), "currentBranch"),
        ] {
            let output = dispatch_git_json(&ctx, tool, args);
            assert!(!output[payload].is_null(), "{tool}: {output}");
            assert!(output["summary"]["elapsedMs"].is_number(), "{output}");
            assert_git_timing(&output, metrics);
            if tool == "xray_git_history" {
                assert_cached_history_contract(&output);
            }
            if tool == "xray_branch_status" {
                let phases = output["summary"]["subTimings"].as_object().unwrap();
                let elapsed = output["summary"]["elapsedMs"].as_f64().unwrap();
                assert!(!phases.is_empty());
                assert!(phases.values().all(|phase| phase.as_f64().unwrap() <= elapsed));
            }
        }

        let result = dispatch_tool(&ctx, "xray_git_blame", &json!({
            "repo": repo, "file": "final.txt", "startLine": 0,
        }));
        assert!(result.is_error);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["error"], "startLine must be >= 1");
        assert!(output["summary"].get("elapsedMs").is_none());
        assert_git_timing(&output, metrics);
    }
}

#[test]
fn test_git_timing_follow_empty_and_stale_cache_fallback() {
    let (_temp, repo) = make_rename_history_repo();
    let mut ctx = make_fixture_ctx(&repo);
    ctx.metrics = true;

    let followed = dispatch_git_json(&ctx, "xray_git_history", json!({
        "repo": repo, "file": "final.txt", "noCache": true,
    }));
    assert_followed_history_contract(&followed);
    assert_eq!(history_messages(&followed), [
        "rename middle to final", "rename original to middle", "add original",
    ]);
    assert_git_timing(&followed, true);

    let args = json!({"repo": repo, "file": "final.txt", "author": "New Author"});
    let empty = dispatch_git_json(&ctx, "xray_git_history", args.clone());
    assert_cached_history_contract(&empty);
    assert_eq!(empty["commits"], json!([]));
    assert!(empty.get("warning").is_none(), "{empty}");
    assert_git_timing(&empty, true);

    std::fs::write(repo.join("final.txt"), "new content\n").unwrap();
    commit_fixture(&repo, "New Author", "new@example.com", "edit after cache build");
    let fallback = dispatch_git_json(&ctx, "xray_git_history", args);
    assert_followed_history_contract(&fallback);
    assert_eq!(history_messages(&fallback), ["edit after cache build"]);
    assert_git_timing(&fallback, true);

    let never_tracked = dispatch_git_json(&ctx, "xray_git_history", json!({
        "repo": repo, "file": "never-tracked.txt", "noCache": true,
    }));
    assert_followed_history_contract(&never_tracked);
    assert_eq!(never_tracked["commits"], json!([]));
    assert!(never_tracked["warning"].as_str().unwrap().contains("File never tracked in git"));
    assert_git_timing(&never_tracked, true);
}

fn history_messages(output: &Value) -> Vec<String> {
    output["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|commit| commit["message"].as_str().unwrap().to_string())
        .collect()
}

fn history_hashes(output: &Value) -> Vec<String> {
    output["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|commit| commit["hash"].as_str().unwrap().to_string())
        .collect()
}

fn assert_cached_history_contract(output: &Value) {
    assert_eq!(output["summary"]["source"], "git-cache");
    assert_eq!(output["summary"]["lineage"], "direct-path");
    assert_eq!(output["summary"]["safeForFullHistory"], false);
    assert_eq!(
        output["summary"]["hint"],
        "Fast direct-path cache; may omit history before renames/copies. Set noCache=true for git --follow."
    );
}

fn assert_followed_history_contract(output: &Value) {
    assert_eq!(output["summary"]["source"], "git-cli");
    assert_eq!(output["summary"]["lineage"], "follow");
    assert_eq!(output["summary"]["safeForFullHistory"], true);
    assert!(output["summary"]["cacheBranch"].is_null());
    assert!(output["summary"]["cacheHead"].is_null());
}

/// xray_git_authors with populated cache returns non-empty firstChange and lastChange.
#[test]
fn test_git_authors_cached_has_first_and_last_change() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_authors", &json!({
        "repo": ".",
        "file": "src/main.rs"
    }));
    assert!(!result.is_error, "xray_git_authors should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should use cache path (hint contains "from cache")
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("cache"), "Should use cache path, hint: {}", hint);
    assert_eq!(output["summary"]["source"], "git-cache");
    assert_eq!(output["summary"]["cacheBranch"], "release/test");
    assert_eq!(output["summary"]["cacheHead"], "abc123def456abc123def456abc123def456abc1");

    let authors = output["authors"].as_array().unwrap();
    assert!(authors.len() >= 2, "Should have at least 2 authors, got {}", authors.len());

    for author in authors {
        let first = author["firstChange"].as_str().unwrap();
        let last = author["lastChange"].as_str().unwrap();
        assert!(!first.is_empty(), "firstChange should not be empty for author {}", author["name"]);
        assert!(!last.is_empty(), "lastChange should not be empty for author {}", author["name"]);
        // Verify date format (YYYY-MM-DD HH:MM:SS +0000)
        assert!(first.len() > 10, "firstChange should be a full date, got: {}", first);
        assert!(last.len() > 10, "lastChange should be a full date, got: {}", last);
    }

    // Alice: first commit at 1700000000, last at 1700002000
    let alice = authors.iter().find(|a| a["name"] == "Alice").unwrap();
    assert_ne!(alice["firstChange"], alice["lastChange"],
        "Alice has commits at different times, firstChange should differ from lastChange");
}

/// xray_git_history with populated cache returns commits from cache.
#[test]
fn test_git_history_cached_direct_path_contract() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "maxResults": 5
    }));
    assert!(!result.is_error, "xray_git_history should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["source"], "git-cache");
    assert_eq!(output["summary"]["lineage"], "direct-path");
    assert_eq!(output["summary"]["safeForFullHistory"], false);
    assert_eq!(
        output["summary"]["hint"],
        "Fast direct-path cache; may omit history before renames/copies. Set noCache=true for git --follow."
    );

    let commits = output["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 3, "src/main.rs should have 3 commits");

    let limited_result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "maxResults": 2
    }));
    assert!(!limited_result.is_error, "{}", limited_result.content[0].text);
    let limited_output: Value = serde_json::from_str(&limited_result.content[0].text).unwrap();
    assert_eq!(limited_output["summary"]["totalCommits"], 3);
    assert_eq!(limited_output["summary"]["returned"], 2);
    assert_eq!(limited_output["summary"]["hasMoreCommits"], true);
    assert_eq!(limited_output["summary"]["totalCommitsExact"], false);
    assert_eq!(limited_output["summary"]["cacheBranch"], "release/test");
    assert_eq!(
        limited_output["summary"]["cacheHead"],
        "abc123def456abc123def456abc123def456abc1"
    );


    // Verify commits are sorted newest first
    let ts0 = commits[0]["date"].as_str().unwrap();
    let ts2 = commits[2]["date"].as_str().unwrap();
    assert!(ts0 > ts2, "Commits should be sorted newest first");
}


#[test]
fn test_git_diff_preserves_merge_only_and_multiple_path_records() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    let git = |args: &[&str]| crate::git::git_in(&repo, args);
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    git(&["checkout", "-qb", "side"]);
    git(&["commit", "--allow-empty", "-qm", "side"]);
    git(&["checkout", "-q", "main"]);
    git(&["merge", "--no-ff", "--no-commit", "side"]);
    std::fs::write(repo.join("merged.txt"), "merge-only\n").unwrap();
    commit_fixture(&repo, "Fixture", "fixture@example.com", "merge");
    std::fs::create_dir_all(repo.join("folder/sub")).unwrap();
    std::fs::write(repo.join("folder/one"), "one\n").unwrap();
    std::fs::write(repo.join("folder/sub/two"), "two\n").unwrap();
    std::fs::write(repo.join("folder/sub/three"), "three\n").unwrap();
    std::fs::write(repo.join("folder/sub/other"), "unrelated\n").unwrap();
    commit_fixture(&repo, "Fixture", "fixture@example.com", "directory");
    git(&["mv", "folder/one", "folder/sub/one"]);
    std::fs::write(repo.join("folder/sub/two"), "edited\n").unwrap();
    commit_fixture(&repo, "Fixture", "fixture@example.com", "internal move");
    git(&["rm", "-qr", "folder"]);
    std::fs::write(repo.join("folder"), "replacement\n").unwrap();
    commit_fixture(&repo, "Fixture", "fixture@example.com", "replace");
    git(&["mv", "folder", "final.txt"]);
    commit_fixture(&repo, "Fixture", "fixture@example.com", "move replacement");
    git(&["mv", "final.txt", "[id].ts"]);
    commit_fixture(&repo, "Fixture", "fixture@example.com", "bracketed name");

    let ctx = make_fixture_ctx(&repo);
    let query = |file| dispatch_git_json(&ctx, "xray_git_diff", json!({
        "repo": repo.to_string_lossy(), "file": file,
    }));
    let merged = query("merged.txt");
    assert_eq!(history_messages(&merged), ["merge"]);
    assert!(merged["commits"][0]["patch"].as_str().unwrap().contains("+merge-only"));
    let replaced = query("[id].ts");
    assert_eq!(history_messages(&replaced), ["bracketed name", "move replacement", "replace", "internal move", "directory"]);
    assert!(replaced["commits"][2]["patch"].as_str().unwrap().contains("+replacement"));
    let directory = replaced["commits"][4]["patch"].as_str().unwrap();
    assert!(directory.contains("+one") && directory.contains("+two"));
    let filtered = dispatch_git_json(&ctx, "xray_git_diff", json!({
        "repo": repo.to_string_lossy(), "file": if cfg!(windows) { r".\[id].ts" } else { "./[id].ts" },
        "message": "internal move",
    }));
    let patch = filtered["commits"][0]["patch"].as_str().unwrap();
    assert_eq!(replaced["commits"][3]["patch"], patch);
    assert!(patch.contains("rename from folder/one"), "{patch}");
    assert!(patch.contains("rename to folder/sub/one") && patch.contains("+edited"));
    assert!(!patch.contains("new file mode"));
    let glob = dispatch_git_json(&ctx, "xray_git_diff", json!({
        "repo": repo.to_string_lossy(), "file": "folder/sub/t*", "message": "directory",
    }));
    let matches = glob["commits"][0]["patch"].as_str().unwrap();
    assert!(matches.contains("+two") && matches.contains("+three") && !matches.contains("+unrelated"));
}

#[test]
fn test_git_diff_uses_historical_paths_across_renames_and_copy() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);
    let commit = |subject| commit_fixture(&repo, "Fixture", "fixture@example.com", subject);
    std::fs::write(repo.join("old name.txt"), "initial\n").unwrap();
    std::fs::write(repo.join("stable.txt"), "unchanged path\n").unwrap();
    commit("create");
    std::fs::write(repo.join("old name.txt"), "before moves\n").unwrap();
    std::fs::write(repo.join("other.txt"), "unrelated sentinel\n").unwrap();
    commit("early edit");
    run_fixture_git(&repo, &["mv", "old name.txt", "middle.txt"]);
    commit("first move");
    std::fs::write(repo.join("middle.txt"), "between moves\n").unwrap();
    commit("middle edit");
    run_fixture_git(&repo, &["mv", "middle.txt", "source.txt"]);
    commit("second move");
    std::fs::copy(repo.join("source.txt"), repo.join("final.txt")).unwrap();
    std::fs::write(repo.join("source.txt"), "independent source edit\n").unwrap();
    commit("copy");
    std::fs::write(repo.join("final.txt"), "after copy\n".repeat(250)).unwrap();
    commit("last edit");
    let followed = crate::git::git_in(&repo, &["log", "--follow", "--format=", "--name-status", "--", "final.txt"]);
    assert!(followed.contains("C100\tsource.txt\tfinal.txt"), "{followed}");

    let ctx = make_fixture_ctx(&repo);
    let query = |file: &str, mut args: Value| {
        args["repo"] = json!(repo.to_string_lossy());
        args["file"] = json!(file);
        dispatch_git_json(&ctx, "xray_git_diff", args)
    };
    let result = query("final.txt", json!({}));
    assert_followed_history_contract(&result);
    assert_eq!(result["summary"]["file"], "final.txt");
    assert_eq!(history_messages(&result), [
        "last edit", "copy", "second move", "middle edit", "first move", "early edit", "create",
    ]);
    let patch = |i: usize| result["commits"][i]["patch"].as_str().unwrap();
    assert!(patch(5).contains("+++ b/old name.txt"), "{}", patch(5));
    assert!(patch(5).contains("-initial") && patch(5).contains("+before moves"));
    assert!(patch(6).contains("--- /dev/null") && patch(6).contains("+initial"));
    assert!(patch(4).contains("rename from old name.txt") && patch(4).contains("rename to middle.txt"));
    assert!(patch(3).contains("+++ b/middle.txt") && patch(3).contains("+between moves"));
    assert!(patch(2).contains("rename from middle.txt") && patch(2).contains("rename to source.txt"));
    assert!(patch(1).contains("copy from source.txt") && patch(1).contains("copy to final.txt"));
    assert!(patch(0).contains("+++ b/final.txt") && patch(0).contains("+after copy"));
    assert_eq!(patch(0).lines().count(), 201);
    assert!(patch(0).ends_with("(truncated at 200 lines)"));
    for unwanted in ["unrelated sentinel", "independent source edit", "unchanged path"] {
        assert!(!result["commits"].to_string().contains(unwanted));
    }
    let filtered = query("final.txt", json!({"message": "early edit", "maxResults": 1}));
    assert_eq!(filtered["commits"][0], result["commits"][5]);
    let stable = query("stable.txt", json!({}));
    assert!(stable["commits"][0]["patch"].as_str().unwrap().contains("+unchanged path"));
}

#[test]
fn test_git_history_and_diff_filter_after_following_rename() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);
    let commit = |when: &str, name: &str, subject: &str, body: &str| {
        run_fixture_git(&repo, &["add", "-A"]);
        let out = std::process::Command::new("git")
            .current_dir(&repo)
            .env("GIT_COMMITTER_DATE", when)
            .env("GIT_AUTHOR_DATE", "2023-12-15T12:00:00Z")
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", format!("{name}@example.com"))
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.com")
            .args(["commit", "-q", "-m", subject, "-m", body])
            .output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    std::fs::write(repo.join("old.txt"), "original\n").unwrap();
    commit("2024-01-01T00:00:00Z", "Alice", "create", "shared [original]");
    run_fixture_git(&repo, &["mv", "old.txt", "new.txt"]);
    commit("2024-01-03T12:00:00Z", "Bob", "rename", "transition");
    std::fs::write(repo.join("new.txt"), "original\nedited\n").unwrap();
    commit("2024-01-06T01:59:59+02:00", "Carol", "edit", "shared change");

    let ctx = make_fixture_ctx(&repo);
    let query = |tool: &str, mut args: Value| {
        args["repo"] = json!(repo.to_string_lossy());
        args["file"] = json!("new.txt");
        if tool == "xray_git_history" { args["noCache"] = json!(true); }
        dispatch_git_json(&ctx, tool, args)
    };
    let all = query("xray_git_history", json!({"maxResults": 0}));
    assert_eq!(history_messages(&all), ["edit", "rename", "create"]);
    let hashes = history_hashes(&all);
    for tool in ["xray_git_history", "xray_git_diff"] {
        for (args, expected, total) in [
            (json!({"to": "2024-01-02"}), vec![2], 1),
            (json!({"date": "2024-01-01"}), vec![2], 1),
            (json!({"author": "ALICE@"}), vec![2], 1),
            (json!({"message": "[ORIGINAL]"}), vec![2], 1),
            (json!({"author": "alice", "message": "shared", "to": "2024-01-02", "maxResults": 1}), vec![2], 1),
            (json!({"to": "2024-01-03"}), vec![1, 2], 2),
            (json!({"from": "2024-01-03", "to": "2024-01-05"}), vec![0, 1], 2),
            (json!({"date": "2024-01-02"}), vec![], 0),
            (json!({"author": "Alice", "message": "transition"}), vec![], 0),
            (json!({"message": "shared", "maxResults": 1}), vec![0], 2),
        ] {
            let result = query(tool, args.clone());
            let wanted: Vec<_> = expected.into_iter().map(|i: usize| hashes[i].clone()).collect();
            assert_eq!(history_hashes(&result), wanted, "{tool} {args}: {result}");
            assert_followed_history_contract(&result);
            let summary = &result["summary"];
            assert_eq!(summary["returned"], wanted.len());
            assert_eq!(summary["totalCommits"], total);
            assert_eq!(summary["totalCommitsExact"], true);
            assert_eq!(summary["hasMoreCommits"], total > wanted.len());
        }
    }
}

#[test]
fn test_git_history_rename_direct_path_and_follow_contracts() {
    let (_temp, repo) = make_rename_history_repo();
    let ctx = make_fixture_ctx(&repo);
    let repo_arg = repo.to_string_lossy();

    let authors = dispatch_git_json(
        &ctx,
        "xray_git_authors",
        json!({
            "repo": repo_arg,
            "message": "BODY-ONLY-TOOLS-MARKER",
        }),
    );
    assert_eq!(authors["authors"].as_array().unwrap().len(), 1, "{authors}");
    assert_eq!(authors["authors"][0]["name"], "Rename Author");
    assert_eq!(authors["authors"][0]["commits"], 1);
    assert!(!authors["summary"]["hint"].as_str().unwrap_or("").contains("cache"));

    let activity = dispatch_git_json(
        &ctx,
        "xray_git_activity",
        json!({
            "repo": repo_arg,
            "author": "RENAME AUTHOR",
            "message": "BODY-ONLY-TOOLS-MARKER",
        }),
    );
    let activity_files = activity["activity"].as_array().unwrap();
    assert!(!activity_files.is_empty(), "{activity}");
    assert!(
        activity_files.iter().all(|file| {
            file["commits"].as_array().unwrap().iter().all(|commit| {
                commit["message"] == "rename middle to final"
            })
        }),
        "{activity}"
    );
    assert!(!activity["summary"]["hint"].as_str().unwrap_or("").contains("cache"));

    for no_cache in [false, true] {
        let body_filtered = dispatch_git_json(
            &ctx,
            "xray_git_history",
            json!({
                "repo": repo_arg,
                "file": "final.txt",
                "message": "body-only-fallback-marker",
                "maxResults": 0,
                "noCache": no_cache,
            }),
        );
        assert_eq!(
            history_messages(&body_filtered),
            vec!["rename original to middle"],
            "noCache={no_cache}: {body_filtered}"
        );
        assert_followed_history_contract(&body_filtered);
    }

    let limited_body = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "final.txt",
            "message": "BODY-ONLY",
            "author": "Rename Author",
            "maxResults": 1,
        }),
    );
    assert_eq!(history_messages(&limited_body), vec!["rename middle to final"]);
    assert_eq!(limited_body["summary"]["totalCommits"], 2);
    assert_eq!(limited_body["summary"]["hasMoreCommits"], true);
    assert_eq!(limited_body["summary"]["totalCommitsExact"], true);
    assert_followed_history_contract(&limited_body);

    let existing_cached = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({ "repo": repo_arg, "file": "final.txt", "maxResults": 0 }),
    );
    assert_eq!(history_messages(&existing_cached), vec!["rename middle to final"]);
    assert_cached_history_contract(&existing_cached);

    run_fixture_git(&repo, &["rm", "-q", "final.txt"]);
    commit_fixture(
        &repo,
        "Delete Author",
        "delete@example.com",
        "delete final",
    );
    refresh_fixture_cache(&ctx, &repo);

    let deleted_cached = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({ "repo": repo_arg, "file": "final.txt", "maxResults": 0 }),
    );
    assert_eq!(
        history_messages(&deleted_cached),
        vec!["delete final", "rename middle to final"]
    );
    assert_cached_history_contract(&deleted_cached);

    let unlimited = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "final.txt",
            "maxResults": 0,
            "noCache": true
        }),
    );
    assert_eq!(
        history_messages(&unlimited),
        vec![
            "delete final",
            "rename middle to final",
            "rename original to middle",
            "add original"
        ]
    );
    assert_eq!(unlimited["summary"]["totalCommits"], 4);
    assert_eq!(unlimited["summary"]["hasMoreCommits"], false);
    assert_eq!(unlimited["summary"]["totalCommitsExact"], true);
    assert_followed_history_contract(&unlimited);

    let limited = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "final.txt",
            "maxResults": 3,
            "noCache": true
        }),
    );
    assert_eq!(
        history_messages(&limited),
        vec![
            "delete final",
            "rename middle to final",
            "rename original to middle"
        ]
    );
    assert_eq!(limited["summary"]["totalCommits"], 4);
    assert_eq!(limited["summary"]["hasMoreCommits"], true);
    assert_eq!(limited["summary"]["totalCommitsExact"], false);
    assert_followed_history_contract(&limited);

    let author_filtered = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "final.txt",
            "author": "Original Author",
            "maxResults": 0,
            "noCache": true
        }),
    );
    assert_eq!(history_messages(&author_filtered), vec!["add original"]);
    assert_followed_history_contract(&author_filtered);

    let limited_author = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "final.txt",
            "author": "Rename Author",
            "maxResults": 1,
            "noCache": true
        }),
    );
    assert_eq!(history_messages(&limited_author), vec!["rename middle to final"]);
    assert_eq!(limited_author["summary"]["totalCommits"], 2);
    assert_eq!(limited_author["summary"]["hasMoreCommits"], true);
    assert_eq!(limited_author["summary"]["totalCommitsExact"], true);
    assert_followed_history_contract(&limited_author);

    let message_filtered = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "final.txt",
            "message": "original to middle",
            "maxResults": 0,
            "noCache": true
        }),
    );
    assert_eq!(
        history_messages(&message_filtered),
        vec!["rename original to middle"]
    );
    assert_followed_history_contract(&message_filtered);

    let first = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({ "repo": repo_arg, "file": "final.txt", "firstCommit": true }),
    );
    assert_eq!(first["firstCommit"]["message"], "add original");
    assert_followed_history_contract(&first);

    let stable_cached = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({ "repo": repo_arg, "file": "stable.txt", "maxResults": 0 }),
    );
    let stable_cli = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({
            "repo": repo_arg,
            "file": "stable.txt",
            "maxResults": 0,
            "noCache": true
        }),
    );
    assert_eq!(history_hashes(&stable_cached), history_hashes(&stable_cli));
    assert_cached_history_contract(&stable_cached);
    assert_followed_history_contract(&stable_cli);
}

#[test]
fn test_git_cache_is_scoped_to_workspace_repo() {
    let (_workspace_temp, workspace_repo) = make_rename_history_repo();
    let ctx = make_fixture_ctx(&workspace_repo);

    let other_temp = tempfile::TempDir::new().expect("tempdir");
    let other_repo = crate::canonicalize_test_root(other_temp.path());
    run_fixture_git(&other_repo, &["init", "-q", "-b", "main"]);
    std::fs::write(other_repo.join("stable.txt"), "other\n").unwrap();
    commit_fixture(
        &other_repo,
        "Second Author",
        "second@example.com",
        "second repo commit",
    );
    let repo_arg = other_repo.to_string_lossy();

    let history = dispatch_git_json(
        &ctx,
        "xray_git_history",
        json!({ "repo": repo_arg, "file": "stable.txt", "maxResults": 0 }),
    );
    assert_eq!(history_messages(&history), vec!["second repo commit"]);
    assert_followed_history_contract(&history);

    let authors = dispatch_git_json(
        &ctx,
        "xray_git_authors",
        json!({ "repo": repo_arg, "path": "stable.txt" }),
    );
    let author_names: Vec<&str> = authors["authors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|author| author["name"].as_str().unwrap())
        .collect();
    assert_eq!(author_names, vec!["Second Author"]);
    assert!(!authors["summary"]["hint"]
        .as_str()
        .unwrap_or("")
        .contains("cache"));

    let activity = dispatch_git_json(
        &ctx,
        "xray_git_activity",
        json!({ "repo": repo_arg }),
    );
    let activity_paths: Vec<&str> = activity["activity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert_eq!(activity_paths, vec!["stable.txt"]);
    assert!(!activity["summary"]["hint"]
        .as_str()
        .unwrap_or("")
        .contains("cache"));
}

fn commit_at(repo: &Path, when: &str, message: &str) {
    run_fixture_git(repo, &["add", "-A"]);
    let out = std::process::Command::new("git")
        .current_dir(repo)
        .env("GIT_AUTHOR_DATE", when)
        .env("GIT_COMMITTER_DATE", when)
        .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.com",
            "commit", "-q", "-m", message])
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn make_utc_window_repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);
    for (when, message) in [
        ("2024-01-30T23:59:59Z", "before"),
        ("2024-01-30T19:00:00-05:00", "start"),
        ("2024-02-01T01:59:59+02:00", "end"),
        ("2024-01-31T19:00:00-05:00", "next"),
    ] {
        std::fs::write(repo.join("stable.txt"), message).unwrap();
        commit_at(&repo, when, message);
    }
    (temp, repo)
}

#[test]
fn test_git_activity_utc_window() {
    let (_temp, repo) = make_utc_window_repo();
    let ctx = make_fixture_ctx(&repo);
    let all = dispatch_git_json(&ctx, "xray_git_activity", json!({"repo": repo, "noCache": true}));
    let file = &all["activity"][0];
    assert_eq!(history_messages(file), ["next", "end", "start", "before"]);
    let hashes = history_hashes(file);
    for (no_cache, source) in [(false, "git-cache"), (true, "git-cli")] {
        for mut args in [
            json!({"date": "2024-01-31", "from": "2024-01-30", "to": "2024-02-01"}),
            json!({"from": "2024-01-31", "to": "2024-01-31"}),
        ] {
            args["repo"] = json!(repo);
            args["noCache"] = json!(no_cache);
            let out = dispatch_git_json(&ctx, "xray_git_activity", args);
            let summary = &out["summary"];
            assert_eq!(summary["source"], source);
            assert_eq!(summary["filesChanged"], 1);
            let file = &out["activity"][0];
            assert_eq!(file["path"], "stable.txt");
            if no_cache {
                assert_eq!(history_messages(file), ["end", "start"]);
                assert_eq!(history_hashes(file), hashes[1..3]);
                assert_eq!(summary["commitsProcessed"], 2);
            } else {
                assert_eq!(file["lastModified"], "2024-01-31 23:59:59 +0000");
                assert_eq!(summary["commitsProcessed"], 4); // Entire cache snapshot.
            }
            assert_eq!(file["commitCount"], 2);
            assert_eq!(summary["totalEntries"], 2);
        }
    }
}

#[test]
fn test_git_authors_utc_window() {
    let (_temp, repo) = make_utc_window_repo();
    let ctx = make_fixture_ctx(&repo);
    for (no_cache, source) in [(false, "git-cache"), (true, "git-cli")] {
        let mut args = json!({"repo": repo, "path": "stable.txt", "noCache": no_cache,
            "from": "2024-01-31", "to": "2024-01-30"});
        let err = dispatch_tool(&ctx, "xray_git_authors", &args);
        assert!(err.is_error && err.content[0].text.contains("after"));

        args["to"] = json!("2024-01-31");
        let out = dispatch_git_json(&ctx, "xray_git_authors", args);
        assert_eq!(out["summary"]["source"], source);
        assert_eq!(out["summary"]["totalCommits"], 2, "{out}");
        assert_eq!(out["summary"]["totalAuthors"], 1);
        let author = &out["authors"][0];
        assert_eq!(author["commits"], 2);
        let (first, last) = if no_cache {
            ("2024-01-30 19:00:00 -0500", "2024-02-01 01:59:59 +0200")
        } else {
            ("2024-01-31 00:00:00 +0000", "2024-01-31 23:59:59 +0000")
        };
        assert_eq!(author["firstChange"], first);
        assert_eq!(author["lastChange"], last);
    }
}

#[test]
fn test_git_utc_window_rejects_impossible_dates() {
    let (_temp, repo) = make_utc_window_repo();
    let ctx = make_fixture_ctx(&repo);
    for no_cache in [false, true] {
        for (tool, field, date) in [
            ("xray_git_activity", "date", "2025-02-29"),
            ("xray_git_activity", "to", "2026-04-31"),
            ("xray_git_authors", "to", "2026-04-31"),
            ("xray_git_authors", "from", "2025-02-29"),
        ] {
            let mut args = json!({"repo": repo, "noCache": no_cache});
            args[field] = json!(date);
            let result = dispatch_tool(&ctx, tool, &args);
            let text = &result.content[0].text;
            assert!(result.is_error && text.contains("Invalid day") && text.contains(date),
                "{tool} {args}: {text}");
        }
        let out = dispatch_git_json(&ctx, "xray_git_activity",
            json!({"repo": repo, "noCache": no_cache, "date": "2024-02-29"}));
        assert_eq!(out["activity"], json!([]));
    }
}

#[test]
fn test_git_utc_window_before_rename() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("old.txt"), "original\n").unwrap();
    commit_at(&repo, "2024-01-01T00:00:00Z", "day1");
    run_fixture_git(&repo, &["mv", "old.txt", "new.txt"]);
    commit_at(&repo, "2024-01-03T00:00:00Z", "day3");
    let ctx = make_fixture_ctx(&repo);
    for (no_cache, source) in [(false, "git-cache"), (true, "git-cli")] {
        let mut args = json!({"repo": repo, "to": "2024-01-02", "noCache": no_cache});
        let out = dispatch_git_json(&ctx, "xray_git_activity", args.clone());
        assert_eq!(out["summary"]["source"], source);
        assert_eq!(out["summary"]["totalEntries"], 1, "{out}");
        assert_eq!(out["activity"][0]["path"], "old.txt");
        if no_cache {
            assert_eq!(history_messages(&out["activity"][0]), ["day1"]);
            assert_eq!(out["summary"]["commitsProcessed"], 1);
        }
        args["file"] = json!("new.txt");
        let out = dispatch_git_json(&ctx, "xray_git_authors", args.clone());
        assert_eq!(out["summary"]["source"], source);
        // Git --follow cannot cross a rename excluded by --before.
        assert_eq!(out["summary"]["totalCommits"], 0, "{out}");
        assert_eq!(out["authors"], json!([]));

        args["to"] = json!("2024-01-03");
        let out = dispatch_git_json(&ctx, "xray_git_authors", args);
        assert_eq!(out["summary"]["source"], source);
        assert_eq!(out["summary"]["totalCommits"], if no_cache { 2 } else { 1 });
        assert_eq!(out["authors"][0]["lastChange"], "2024-01-03 00:00:00 +0000");
    }
}

#[test]
fn test_git_activity_counts_both_paths_of_renames() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);
    let commit = |when, message| commit_at(&repo, when, message);
    std::fs::write(repo.join("old.txt"), "original\n").unwrap();
    std::fs::write(repo.join("removed.txt"), "removed\n").unwrap();
    commit("2026-01-10T12:00:00Z", "add");
    run_fixture_git(&repo, &["mv", "old.txt", "middle.txt"]);
    commit("2026-02-10T12:00:00Z", "first rename");
    run_fixture_git(&repo, &["mv", "middle.txt", "new.txt"]);
    commit("2026-02-11T12:00:00Z", "second rename");
    run_fixture_git(&repo, &["rm", "removed.txt"]);
    commit("2026-02-12T12:00:00Z", "remove");

    let expected: &[(&str, &[&str])] = &[
        ("old.txt", &["first rename"]),
        ("middle.txt", &["second rename", "first rename"]),
        ("removed.txt", &["remove"]),
    ];
    for renames in ["true", "false"] {
        run_fixture_git(&repo, &["config", "diff.renames", renames]);
        let ctx = make_fixture_ctx(&repo);
        for (no_cache, source) in [(false, "git-cache"), (true, "git-cli")] {
            for deleted_only in [true, false] {
                let mut args = json!({"repo": repo, "from": "2026-02-01", "noCache": no_cache});
                let mut paths = expected.to_vec();
                if deleted_only {
                    args["includeDeleted"] = json!(true);
                } else {
                    paths.push(("new.txt", &["second rename"]));
                }
                let out = dispatch_git_json(&ctx, "xray_git_activity", args);
                let files = out["activity"].as_array().unwrap();
                assert_eq!(out["summary"]["source"], source);
                assert_eq!(files.len(), paths.len(), "diff.renames={renames}: {out}");
                assert_eq!(out["summary"]["filesChanged"], paths.len());
                assert_eq!(out["summary"]["totalEntries"], if deleted_only { 4 } else { 5 });
                for (path, messages) in paths {
                    let file = files.iter().find(|f| f["path"] == path).unwrap();
                    assert_eq!(file["commitCount"], messages.len(), "{out}");
                    if no_cache {
                        assert_eq!(history_messages(file), messages);
                    }
                }
            }
        }
    }
}

/// xray_git_activity with populated cache returns activity from cache.
#[test]
fn test_git_activity_cached_returns_files() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": "."
    }));
    assert!(!result.is_error, "xray_git_activity should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("cache"), "Should use cache path, hint: {}", hint);
    assert_eq!(output["summary"]["source"], "git-cache");
    assert_eq!(output["summary"]["cacheBranch"], "release/test");
    assert_eq!(output["summary"]["cacheHead"], "abc123def456abc123def456abc123def456abc1");

    let activity = output["activity"].as_array().unwrap();
    assert_eq!(activity.len(), 3, "Should have 3 files in activity");
}

/// xray_git_diff always uses CLI, never cache (cache has no patch data).
#[test]
fn test_git_diff_does_not_use_cache() {
    let (_temp, repo) = make_rename_history_repo();
    let ctx = make_fixture_ctx(&repo);
    let output = dispatch_git_json(
        &ctx,
        "xray_git_diff",
        json!({
            "repo": repo.to_string_lossy(),
            "file": "stable.txt",
            "maxResults": 1
        }),
    );

    assert_eq!(output["summary"]["source"], "git-cli");
    assert_eq!(output["summary"]["lineage"], "follow");
    assert_eq!(output["summary"]["safeForFullHistory"], true);
    assert_eq!(output["summary"]["hasMoreCommits"], false);
    assert_eq!(output["summary"]["totalCommitsExact"], true);
    let commits = output["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert!(commits[0]["patch"].as_str().is_some_and(|patch| !patch.is_empty()));
}
/// noCache: xray_git_history with noCache=true bypasses cache and uses CLI.
#[test]
fn test_git_history_no_cache_bypasses_cache() {
    let ctx = make_ctx_with_git_cache();
    // With noCache=true, the cache should be bypassed even though it's populated.
    // Since we're in a real git repo (the workspace), this should either succeed
    // via CLI or fail with a git error — but NOT use the cache (no "(from cache)" hint).
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "Cargo.toml",
        "maxResults": 2,
        "noCache": true
    }));
    // If it succeeds (real git repo), verify no cache hint
    if !result.is_error {
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let hint = output["summary"]["hint"].as_str().unwrap_or("");
        assert!(!hint.contains("cache"),
            "noCache=true should bypass cache, but hint says: {}", hint);
    }
    // If it errors (e.g., Cargo.toml not in mock repo), that's fine —
    // the key test is that it didn't use the cache path
}

/// noCache: xray_git_history without noCache uses cache when available.
#[test]
fn test_git_history_default_uses_cache() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "maxResults": 2
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("cache"),
        "Without noCache, should use cache. Hint: {}", hint);
}

/// noCache: xray_git_authors with noCache=true bypasses cache.
#[test]
fn test_git_authors_no_cache_bypasses_cache() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_authors", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "noCache": true
    }));
    assert!(!result.is_error, "authors CLI path failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(!hint.contains("cache"),
        "noCache=true should bypass cache for authors, but hint says: {}", hint);
    assert_eq!(output["summary"]["source"], "git-cli");
    assert!(output["summary"]["cacheBranch"].is_null());
    assert!(output["summary"]["cacheHead"].is_null());
}

/// noCache: xray_git_activity with noCache=true bypasses cache.
#[test]
fn test_git_activity_no_cache_bypasses_cache() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": ".",
        "noCache": true
    }));
    assert!(!result.is_error, "activity CLI path failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(!hint.contains("cache"),
        "noCache=true should bypass cache for activity, but hint says: {}", hint);
    assert_eq!(output["summary"]["source"], "git-cli");
    assert!(output["summary"]["cacheBranch"].is_null());
    assert!(output["summary"]["cacheHead"].is_null());
}

/// noCache: noCache=false should behave same as omitting — use cache.
#[test]
fn test_git_history_no_cache_false_uses_cache() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "maxResults": 2,
        "noCache": false
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("cache"),
        "noCache=false should use cache. Hint: {}", hint);
}

/// BUG-4: xray_git_history with reversed date range should return error (cache path).
#[test]
fn test_git_history_cached_reversed_dates_returns_error() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "from": "2026-12-31",
        "to": "2026-01-01"
    }));
    assert!(result.is_error, "Reversed date range should return error");
    assert!(result.content[0].text.contains("after"),
        "Error should mention 'after', got: {}", result.content[0].text);
}

// ─── HEAD-pinning: stale empty cache results auto-fall-through to CLI ──
// User story 2026-05-10. Mock cache is built with fake head_hash
// "abc123def456...". The workspace root (".") is a real git repo whose live
// HEAD differs from that fake hash. Querying a file that is NOT in the
// cache produces an empty cache result; the HEAD-pinning check detects
// the snapshot/live HEAD mismatch and falls through to the CLI fallback.
// The fingerprint of fall-through: the response hint does NOT contain
// "(from cache)" — it carries the CLI hint (or empty string) instead.
//
// Why this is a regression-killer for the user story scenario:
//  - Bug: file committed AFTER cache build → cache returns stale empty
//    → LLM reports "no history" (false negative).
//  - Fix: empty + HEAD moved → re-query via CLI → authoritative answer.

#[test]
fn test_git_history_empty_cache_with_stale_head_falls_through_to_cli() {
    let ctx = make_ctx_with_git_cache();
    // File definitely not in mock cache; workspace HEAD != fake "abc123...".
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "definitely_not_a_real_file_xyz_2026_05_10.rs",
        "maxResults": 5
    }));
    if !result.is_error {
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["summary"]["source"], "git-cli");
    }
    // Error path is also acceptable — CLI fallback may legitimately fail in some
    // sandboxed test environments. Either way, the bug-killer is the absence of
    // a stale cached empty being returned.
}

#[test]
fn test_git_authors_empty_cache_with_stale_head_falls_through_to_cli() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_authors", &json!({
        "repo": ".",
        "path": "definitely_not_a_real_dir_xyz_2026_05_10/",
    }));
    if !result.is_error {
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let hint = output["summary"]["hint"].as_str().unwrap_or("");
        assert!(!hint.contains("(from cache)"),
            "Empty cache authors with stale HEAD must fall through to CLI, got hint: {}", hint);
    }
}

#[test]
fn test_git_activity_empty_cache_with_stale_head_falls_through_to_cli() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": ".",
        "path": "definitely_not_a_real_dir_xyz_2026_05_10/",
        "from": "1970-01-01",
        "to": "1970-01-02",
    }));
    if !result.is_error {
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let hint = output["summary"]["hint"].as_str().unwrap_or("");
        assert!(!hint.contains("(from cache)"),
            "Empty cache activity with stale HEAD must fall through to CLI, got hint: {}", hint);
    }
}

/// Non-empty cache results are NOT subject to HEAD-pinning fall-through —
/// the cache is monotonic for files already known. This guards against an
/// over-eager invalidation that would defeat the purpose of caching.
#[test]
fn test_git_history_nonempty_cache_with_stale_head_still_uses_cache() {
    let ctx = make_ctx_with_git_cache();
    // src/main.rs IS in the mock cache (3 commits). Even though live HEAD != cache HEAD,
    // the non-empty branch must still serve from cache.
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "maxResults": 5
    }));
    assert!(!result.is_error, "should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("cache"),
        "Non-empty cache result must still serve from cache (HEAD-pinning is empty-only), got hint: {}", hint);
    assert_eq!(output["commits"].as_array().unwrap().len(), 3);
    assert_eq!(output["summary"]["totalCommitsExact"], false);
    assert_eq!(output["summary"]["cacheBranch"], "release/test");
    assert_eq!(
        output["summary"]["cacheHead"],
        "abc123def456abc123def456abc123def456abc1"
    );
}

/// REGRESSION-KILLER for code-reviewer's MAJOR finding (2026-05-10):
/// Author-filter on a KNOWN cached file with no matching commits in cache must
/// fall through to CLI when HEAD has moved \u2014 NOT serve a stale empty.
/// Mock cache contains only Alice and Bob commits on src/main.rs. A query for
/// `author=Carol` returns empty from cache; combined with a stale fake HEAD,
/// the gate must fire even though src/main.rs IS a known cache key.
///
/// Mutation guard: if the gate is narrowed back to `path_unknown_to_cache`
/// (i.e. the previous buggy version), this test fails because src/main.rs IS
/// in cache.file_commits and the stale empty would be returned with hint
/// `(from cache)`.
#[test]
fn test_git_history_known_path_author_filter_empty_with_stale_head_falls_through() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "src/main.rs",
        "author": "Carol",
        "maxResults": 5
    }));
    if !result.is_error {
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["summary"]["source"], "git-cli");
    }
    // CLI fallback may legitimately error in sandboxed envs \u2014 absence of stale
    // cached empty is what we assert.
}

/// Same regression-killer for xray_git_authors: known whole-repo path with an
/// author-filter that matches nothing in cache. Author filter is applied at
/// the handler level via CLI, not via cache, but the message-filter case is
/// equivalent and exercises the same gate.
#[test]
fn test_git_authors_known_path_message_filter_empty_with_stale_head_falls_through() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_authors", &json!({
        "repo": ".",
        "path": "src/main.rs",
        "message": "this_pattern_will_not_match_any_cached_commit_xyz_2026"
    }));
    if !result.is_error {
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let hint = output["summary"]["hint"].as_str().unwrap_or("");
        assert!(!hint.contains("(from cache)"),
            "Empty cache authors for known path with message filter and stale HEAD must \
             fall through to CLI, got hint: {}", hint);
    }
}

/// MUTATION-KILLER for the `cache_head_stale` predicate itself (addresses
/// reviewer's MAJOR re: gate-mutation coverage):
/// when the cache's snapshot HEAD MATCHES the live repo HEAD, an empty cache
/// result must be served as `(from cache)` \u2014 the HEAD-pinning gate must NOT
/// fire. If the gate is weakened to `total_count == 0` alone (dropping
/// `cache_head_stale`), this test fails because the empty would fall through
/// to CLI and lose the cache hint.
#[test]
fn test_git_history_empty_cache_with_fresh_head_serves_cached_empty() {
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use crate::git::cache::*;
    use std::io::Cursor;
    use super::handlers_test_utils::make_empty_ctx;

    // Get the live HEAD of the workspace repo so the mock cache's head_hash
    // matches it \u2014 i.e. NOT stale.
    let head_out = Command::new("git").args(["rev-parse", "HEAD"]).output();
    let live_head = match head_out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => return, // not in a git repo \u2014 skip silently
    };
    if live_head.len() != 40 { return; }

    // Build a cache pinned to the LIVE HEAD with a single fake file the test repo
    // does not contain, so query_file_history returns empty for our query path.
    let log = concat!(
        "COMMIT:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\u{241E}1700000000\u{241E}alice@example.com\u{241E}Alice\u{241E}Initial\n",
        "fake_seed_file_for_fresh_head_test.rs\n",
        "\n",
    );
    let nul_input: Vec<u8> = log.bytes().map(|b| if b == b'\n' { 0 } else { b }).collect();
    let mut builder = GitHistoryCache::builder();
    parse_git_log_stream(Cursor::new(nul_input), &mut builder).unwrap();
    let cache = GitHistoryCache::from_builder(builder, live_head.clone(), "main".to_string());

    let mut ctx = make_empty_ctx();
    *ctx.git_cache.write().unwrap() = Some(cache);
    ctx.git_cache_ready = Arc::new(AtomicBool::new(true));

    // Query a path that is not in the (1-file) cache; result is empty BUT HEAD is fresh.
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "definitely_not_a_real_file_for_fresh_head_test_2026.rs",
        "maxResults": 5
    }));
    assert!(!result.is_error, "should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["source"], "git-cache");
    assert_eq!(output["summary"]["cacheBranch"], "main");
    assert_eq!(output["summary"]["cacheHead"], live_head);
    assert_eq!(output["summary"]["totalCommitsExact"], false);
    assert_eq!(output["commits"].as_array().unwrap().len(), 0);
}


// ─── includeDeleted parameter (cache path) ──────────────────────────
// Verifies that includeDeleted=true is wired through the cache code path,
// surfaces the includeDeleted field in summary, and updates the hint text.
// The actual file-set filtering uses git::list_tracked_files_under under
// the hood (single `git ls-files` spawn — see git_tests::test_list_tracked_files_under_*).

#[test]
fn test_git_activity_include_deleted_default_false() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": "."
    }));
    assert!(!result.is_error, "xray_git_activity should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let include_deleted = output["summary"]["includeDeleted"].as_bool();
    assert_eq!(include_deleted, Some(false), "includeDeleted must default to false, got {:?}", include_deleted);
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(!hint.contains("NOT in current HEAD"),
        "default hint should NOT mention 'NOT in current HEAD', got: {}", hint);
}

#[test]
fn test_git_activity_include_deleted_true_sets_field_and_hint() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": ".",
        "includeDeleted": true
    }));
    assert!(!result.is_error, "xray_git_activity should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let include_deleted = output["summary"]["includeDeleted"].as_bool();
    assert_eq!(include_deleted, Some(true), "includeDeleted=true must round-trip into summary, got {:?}", include_deleted);
    let hint = output["summary"]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("NOT in current HEAD"),
        "hint should mention 'NOT in current HEAD' when includeDeleted=true, got: {}", hint);
}


// ─── includeDeleted parameter (CLI path) ──────────────────────────
// Verifies summary.totalEntries is derived from the *filtered* files_array,
// not the unfiltered file_map. Pre-fix the CLI path used
//   total_entries = file_map.values().map(|v| v.len()).sum()
// while files_array was already filtered down to deleted-only files —
// producing a contract bug where summary.totalEntries reported commits for
// files no longer present in activity[]. The cache path was already correct.

/// Test helper: build a tiny git repo with one survivor file and one deleted
/// file (mirrors `git_tests::setup_repo_with_deleted_file`, kept private here
/// to avoid cross-module test-helper visibility churn).
fn setup_mixed_repo_for_include_deleted() -> tempfile::TempDir {
    fn run_git(repo: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C").arg(repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test Author")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test Author")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("failed to run git");
        assert!(status.success(), "git {:?} failed", args);
    }
    let dir = tempfile::TempDir::new().expect("create tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "test@example.com"]);
    run_git(repo, &["config", "user.name", "Test Author"]);
    // Survivor: 2 commits, still in HEAD.
    std::fs::write(repo.join("survivor.txt"), "survivor v1\n").unwrap();
    run_git(repo, &["add", "survivor.txt"]);
    run_git(repo, &["commit", "-m", "add survivor", "--quiet"]);
    std::fs::write(repo.join("survivor.txt"), "survivor v2\n").unwrap();
    run_git(repo, &["commit", "-am", "modify survivor", "--quiet"]);
    // Legacy: 3 commits (add, modify, delete), removed from HEAD.
    std::fs::write(repo.join("legacy.txt"), "legacy v1\n").unwrap();
    run_git(repo, &["add", "legacy.txt"]);
    run_git(repo, &["commit", "-m", "add legacy", "--quiet"]);
    std::fs::write(repo.join("legacy.txt"), "legacy v2\n").unwrap();
    run_git(repo, &["commit", "-am", "modify legacy", "--quiet"]);
    std::fs::remove_file(repo.join("legacy.txt")).unwrap();
    run_git(repo, &["commit", "-am", "delete legacy", "--quiet"]);
    dir
}

/// Regression: CLI path with includeDeleted=true must derive summary.totalEntries
/// from the filtered files_array, not the unfiltered file_map. Pre-fix,
/// summary.filesChanged correctly reflected only deleted files (1) but
/// summary.totalEntries still summed commits over both deleted AND surviving
/// files (2 + 3 = 5 instead of 3).
#[test]
fn test_git_activity_cli_include_deleted_total_entries_matches_filtered_activity() {
    let dir = setup_mixed_repo_for_include_deleted();
    let repo_path = dir.path().to_str().unwrap().to_string();

    // Empty ctx -> no git cache -> CLI path is taken.
    let ctx = make_empty_ctx();

    // Baseline (includeDeleted=false): both files present.
    let baseline = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": repo_path,
        "noCache": true
    }));
    assert!(!baseline.is_error, "baseline must succeed: {}", baseline.content[0].text);
    let baseline_out: Value = serde_json::from_str(&baseline.content[0].text).unwrap();
    let baseline_files = baseline_out["activity"].as_array().unwrap();
    assert_eq!(baseline_files.len(), 2,
        "baseline must list both survivor.txt and legacy.txt, got: {}",
        serde_json::to_string_pretty(&baseline_out).unwrap());
    let baseline_total: u64 = baseline_files.iter()
        .map(|f| f["commitCount"].as_u64().unwrap_or(0)).sum();
    let baseline_summary_total = baseline_out["summary"]["totalEntries"].as_u64().unwrap();
    assert_eq!(baseline_total, baseline_summary_total,
        "baseline: summary.totalEntries must equal sum of activity[].commitCount");

    // Filtered (includeDeleted=true): only legacy.txt survives the filter.
    let filtered = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": repo_path,
        "noCache": true,
        "includeDeleted": true
    }));
    assert!(!filtered.is_error, "filtered must succeed: {}", filtered.content[0].text);
    let filtered_out: Value = serde_json::from_str(&filtered.content[0].text).unwrap();
    let filtered_files = filtered_out["activity"].as_array().unwrap();
    assert_eq!(filtered_files.len(), 1,
        "includeDeleted=true must keep only legacy.txt, got: {}",
        serde_json::to_string_pretty(&filtered_out).unwrap());
    assert_eq!(filtered_files[0]["path"].as_str().unwrap(), "legacy.txt");

    let filtered_legacy_commits = filtered_files[0]["commitCount"].as_u64().unwrap();
    let filtered_summary_total = filtered_out["summary"]["totalEntries"].as_u64().unwrap();
    let filtered_summary_files = filtered_out["summary"]["filesChanged"].as_u64().unwrap();

    assert_eq!(filtered_summary_files, 1,
        "summary.filesChanged must equal activity.len() after filtering");
    assert_eq!(filtered_summary_total, filtered_legacy_commits,
        "BUG REGRESSION: summary.totalEntries ({}) must equal sum of returned commitCounts ({}) — pre-fix this also counted survivor.txt commits",
        filtered_summary_total, filtered_legacy_commits);
    assert!(filtered_summary_total < baseline_summary_total,
        "includeDeleted filter must shrink totalEntries (baseline={}, filtered={})",
        baseline_summary_total, filtered_summary_total);
}


#[test]
fn test_git_activity_include_deleted_filters_existing_files_in_real_repo() {
    // Mock cache references src/main.rs, Cargo.toml, src/lib.rs — all of which
    // EXIST in the current xray repo. With includeDeleted=true the activity
    // list MUST be filtered down (these files are not deleted).
    let ctx = make_ctx_with_git_cache();
    let baseline = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": "."
    }));
    assert!(!baseline.is_error);
    let baseline_out: Value = serde_json::from_str(&baseline.content[0].text).unwrap();
    let baseline_count = baseline_out["activity"].as_array().unwrap().len();
    assert!(baseline_count > 0, "baseline must have files");

    let filtered = dispatch_tool(&ctx, "xray_git_activity", &json!({
        "repo": ".",
        "includeDeleted": true
    }));
    assert!(!filtered.is_error);
    let filtered_out: Value = serde_json::from_str(&filtered.content[0].text).unwrap();
    let filtered_count = filtered_out["activity"].as_array().unwrap().len();

    // src/main.rs and Cargo.toml exist in HEAD -> filtered out by includeDeleted=true.
    // src/lib.rs also exists. So filtered_count should be strictly less than baseline_count.
    assert!(filtered_count < baseline_count,
        "includeDeleted=true must filter out files that exist in current HEAD (baseline={}, filtered={})",
        baseline_count, filtered_count);
}

// ── firstCommit handler tests ─────────────────────────────────────────

/// firstCommit=true on xray_git_history: response shape is {firstCommit: {...}, summary: {...}},
/// NOT the usual {commits: [...], summary: {...}}. Hint mentions firstCommit mode.
/// Bypasses the populated cache (no "(from cache)" hint).
#[test]
fn test_git_history_first_commit_returns_creation_envelope() {
    let temp = tempfile::tempdir().unwrap();
    let repo = crate::canonicalize_test_root(temp.path());
    run_fixture_git(&repo, &["init", "-q", "-b", "main"]);
    let file = repo.join("story.txt");
    std::fs::write(&file, "original\n").unwrap();
    commit_fixture(&repo, "Author", "author@example.com", "create story");
    let creation = crate::git::current_head_hash(repo.to_str().unwrap()).unwrap();
    std::fs::write(&file, "edited\n").unwrap();
    commit_fixture(&repo, "Author", "author@example.com", "edit story");

    let ctx = make_fixture_ctx(&repo);
    let output = dispatch_git_json(&ctx, "xray_git_history", json!({
        "repo": repo, "file": "story.txt", "firstCommit": true
    }));
    assert_eq!(output["firstCommit"]["hash"], creation);
    assert_eq!(output["firstCommit"]["message"], "create story");
    assert!(output.get("commits").is_none(), "{output}");
    assert_eq!(output["summary"]["mode"], "firstCommit");
    assert_eq!(output["summary"]["source"], "git-cli");
    assert_eq!(output["summary"]["lineage"], "follow");
    assert!(!output["summary"]["hint"].as_str().unwrap().contains("(from cache)"));
}

/// firstCommit on xray_git_diff is rejected (no patch is returned in firstCommit mode).
#[test]
fn test_git_diff_first_commit_rejected() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_diff", &json!({
        "repo": ".",
        "file": "Cargo.toml",
        "firstCommit": true
    }));
    assert!(result.is_error,
        "firstCommit on xray_git_diff must return an error, got success: {}",
        result.content[0].text);
    let msg = &result.content[0].text;
    assert!(msg.contains("firstCommit") && msg.contains("xray_git_diff"),
        "error message must mention firstCommit and xray_git_diff, got: {}", msg);
}

/// firstCommit on a never-existed file: firstCommit=null and the empty-result
/// annotation kicks in (warning/info distinguishing never-existed vs deleted).
#[test]
fn test_git_history_first_commit_nonexistent_returns_null() {
    let ctx = make_ctx_with_git_cache();
    let result = dispatch_tool(&ctx, "xray_git_history", &json!({
        "repo": ".",
        "file": "definitely/does/not/exist/anywhere.txt",
        "firstCommit": true
    }));
    if result.is_error { return; } // see note in envelope test above
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["firstCommit"].is_null(),
        "firstCommit on a nonexistent path must be null, got: {}", output["firstCommit"]);
    assert_eq!(output["summary"]["mode"].as_str(), Some("firstCommit"));
}


// ─── Per-request shallow freshness gate (e2e) ─────────────────────
//
// These exercise the full handler path: a populated in-memory cache + a
// live repo whose shallow state has drifted away from the cache's stamp.
// The handler MUST bypass the cache and fall through to the `git log` CLI.

fn make_real_git_repo_with_one_commit() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["config", "user.email", "x@x"]);
    run(&["config", "user.name", "X"]);
    run(&["commit", "-q", "--allow-empty", "-m", "init"]);
    dir
}

#[test]
fn test_git_history_handler_bypasses_cache_when_shallow_drift() {
    crate::git::shallow_cache_clear();
    let dir = make_real_git_repo_with_one_commit();
    let ctx = make_ctx_with_git_cache();
    ctx.workspace
        .write()
        .unwrap()
        .set_dir(dir.path().to_string_lossy().into_owned());

    // Force the in-memory cache to look as if it was built from a shallow
    // repo. The live repo is NOT shallow (no `.git/shallow` file), so the
    // freshness gate must reject the cache and the handler must fall
    // through to `git log` CLI.
    {
        let mut g = ctx.git_cache.write().unwrap();
        g.as_mut().unwrap().shallow_fingerprint =
            Some("forced-shallow-mismatch".to_string());
    }

    let result = dispatch_tool(
        &ctx,
        "xray_git_history",
        &json!({
            "repo": dir.path().to_str().unwrap(),
            "file": "src/main.rs"
        }),
    );
    assert!(
        !result.is_error,
        "handler must succeed (CLI fall-through), got error: {}",
        result.content[0].text
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["source"], "git-cli");
}

#[test]
fn test_git_history_handler_uses_cache_when_shallow_state_matches() {
    crate::git::shallow_cache_clear();
    let dir = make_real_git_repo_with_one_commit();
    let ctx = make_ctx_with_git_cache();
    ctx.workspace
        .write()
        .unwrap()
        .set_dir(dir.path().to_string_lossy().into_owned());

    // Cache built as non-shallow (default), live repo is non-shallow too.
    // Freshness gate must NOT block: handler should use the cache.
    let result = dispatch_tool(
        &ctx,
        "xray_git_history",
        &json!({
            "repo": dir.path().to_str().unwrap(),
            "file": "src/main.rs"
        }),
    );
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["source"], "git-cache");
}

