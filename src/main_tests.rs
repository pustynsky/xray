    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::io::Write;
    #[cfg(windows)]
    use std::path::Path;
    use regex::Regex;

    // ─── clean_path tests ────────────────────────────────
    // NOTE: test_clean_path_strips_prefix and test_clean_path_no_prefix
    // are canonical in lib.rs::lib_tests — only unique tests remain here.

    #[test]
    fn test_clean_path_unix_style() {
        assert_eq!(clean_path("/usr/bin/ls"), "/usr/bin/ls");
    }

    // ─────────────────────────────────────────────────────────────────

    // NOTE: test_tokenize_basic, test_tokenize_code, test_tokenize_min_length
    // are canonical in lib.rs::lib_tests — only unique tests remain here.

    #[test]
    fn test_tokenize_with_numbers() {
        let tokens = tokenize("var x2 = getValue(item3);", 2);
        assert!(tokens.contains(&"x2".to_string()));
        assert!(tokens.contains(&"getvalue".to_string()));
        assert!(tokens.contains(&"item3".to_string()));
    }

    #[test]
    fn test_tokenize_underscores() {
        let tokens = tokenize("my_variable = some_func()", 2);
        assert!(tokens.contains(&"my_variable".to_string()));
        assert!(tokens.contains(&"some_func".to_string()));
    }

    #[test]
    fn test_tokenize_empty_string() {
        let tokens = tokenize("", 2);
        assert!(tokens.is_empty());
    }

    #[test]
    fn test_file_index_not_stale() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let index = FileIndex {
            root: ".".to_string(),
            format_version: FILE_INDEX_VERSION,
            created_at: now,
            max_age_secs: 3600,
            entries: vec![],
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        };
        assert!(!index.is_stale());
    }

    #[test]
    fn test_file_index_stale() {
        let index = FileIndex {
            root: ".".to_string(),
            format_version: FILE_INDEX_VERSION,
            created_at: 0, // epoch = definitely stale
            max_age_secs: 3600,
            entries: vec![],
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        };
        assert!(index.is_stale());
    }

    #[test]
    fn test_content_index_not_stale() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let index = ContentIndex {
            root: ".".to_string(),
            created_at: now,
            ..Default::default()
        };
        assert!(!index.is_stale());
    }

    #[test]
    fn test_content_index_stale() {
        let index = ContentIndex {
            root: ".".to_string(),
            ..Default::default()
        };
        assert!(index.is_stale());
    }

    #[test]
    fn test_build_and_search_content_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("file1.cs")).unwrap();
        writeln!(f1, "using System;").unwrap();
        writeln!(f1, "public class HttpClient {{ }}").unwrap();

        let mut f2 = fs::File::create(dir.join("file2.cs")).unwrap();
        writeln!(f2, "private HttpClient _client;").unwrap();
        writeln!(f2, "private ILogger _logger;").unwrap();

        let index = build_content_index(&ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            threads: 1,
            ..Default::default()
        }).unwrap();

        assert_eq!(index.files.len(), 2);
        assert!(index.index.contains_key("httpclient"));

        let postings = &index.index["httpclient"];
        assert_eq!(postings.len(), 2, "HttpClient should appear in both files");
    }

    #[test]
    fn test_build_file_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        fs::write(dir.join("file1.cs"), "public class Foo {}").unwrap();
        fs::write(dir.join("file2.rs"), "fn main() {}").unwrap();

        let index = build_index(&IndexArgs {
            dir: dir.to_string_lossy().to_string(),
            threads: 1,
            ..Default::default()
        }).unwrap();

        assert!(index.entries.len() >= 2, "Should find at least 2 files");
        assert!(!index.is_stale());

        let names: Vec<&str> = index.entries.iter()
            .filter_map(|e| std::path::Path::new(&e.path).file_name().and_then(|n| n.to_str()))
            .collect();
        assert!(names.contains(&"file1.cs"), "Should contain file1.cs");
        assert!(names.contains(&"file2.rs"), "Should contain file2.rs");
    }

    #[cfg(windows)]
    #[test]
    fn windows_symlink_fixture_reports_unavailable_privilege() {
        let result = Err(std::io::Error::from_raw_os_error(1314));
        assert!(!crate::test_symlinks::created(result, Path::new("target"), Path::new("link"), false));
    }

    #[cfg(windows)]
    #[test]
    #[should_panic(expected = "Cannot create Windows test symlink")]
    fn windows_symlink_fixture_requires_privilege_in_strict_mode() {
        let result = Err(std::io::Error::from_raw_os_error(1314));
        crate::test_symlinks::created(result, Path::new("target"), Path::new("link"), true);
    }

    #[cfg(windows)]
    #[test]
    #[should_panic(expected = "Cannot create Windows test symlink")]
    fn windows_symlink_fixture_rejects_unexpected_permission_error() {
        let result = Err(std::io::Error::from_raw_os_error(5));
        crate::test_symlinks::created(result, Path::new("target"), Path::new("link"), false);
    }

    #[test]
    fn test_build_file_index_follows_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let target = tmp.path().join("target");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&target).unwrap();

        // Put a file in the target directory
        fs::write(target.join("linked.cs"), "public class Linked {}").unwrap();

        // Create a symlink: root/ext -> target
        #[cfg(windows)]
        if !crate::try_test_dir_symlink(&target, root.join("ext")) {
            return;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, root.join("ext")).unwrap();

        let index = build_index(&IndexArgs {
            dir: root.to_string_lossy().to_string(),
            threads: 1,
            ..Default::default()
        }).unwrap();

        let names: Vec<&str> = index.entries.iter()
            .filter_map(|e| std::path::Path::new(&e.path).file_name().and_then(|n| n.to_str()))
            .collect();
        assert!(names.contains(&"linked.cs"), "Should find file through symlink, got: {:?}", names);
    }

    #[test]
    fn test_build_content_index_follows_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let target = tmp.path().join("target");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&target).unwrap();

        // Put a file with unique content in the target directory
        fs::write(target.join("linked.rs"), "fn symlink_unique_token_xyzzy() {}").unwrap();

        // Create a symlink: root/ext -> target
        #[cfg(windows)]
        if !crate::try_test_dir_symlink(&target, root.join("ext")) {
            return;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, root.join("ext")).unwrap();

        let index = build_content_index(&ContentIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "rs".to_string(),
            threads: 1,
            ..Default::default()
        }).unwrap();

        // The unique token should be found in the index
        assert!(
            index.index.contains_key("symlink_unique_token_xyzzy"),
            "Should find content through symlink, tokens: {:?}",
            index.index.keys().collect::<Vec<_>>()
        );
    }

    // ── ContentIndex staleness tests / Serialization roundtrip tests ────────

    #[test]
    fn test_file_index_serialization_roundtrip() {
        let index = FileIndex {
            root: "C:\\test".to_string(),
            format_version: FILE_INDEX_VERSION,
            created_at: 1000000,
            max_age_secs: 3600,
            entries: vec![
                FileEntry {
                    path: "C:\\test\\file1.txt".to_string(),
                    size: 1024,
                    modified: 999999,
                    is_dir: false,
                },
                FileEntry {
                    path: "C:\\test\\subdir".to_string(),
                    size: 0,
                    modified: 999998,
                    is_dir: true,
                },
            ],
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        };
        let encoded = bincode::serialize(&index).unwrap();
        let decoded: FileIndex = bincode::deserialize(&encoded).unwrap();
        assert_eq!(decoded.root, "C:\\test");
        assert_eq!(decoded.entries.len(), 2);
        assert_eq!(decoded.entries[0].path, "C:\\test\\file1.txt");
        assert_eq!(decoded.entries[0].size, 1024);
        assert!(!decoded.entries[0].is_dir);
        assert!(decoded.entries[1].is_dir);
    }

    #[test]
    fn test_content_index_serialization_roundtrip() {
        let mut idx = HashMap::new();
        idx.insert(
            "httpclient".to_string(),
            vec![Posting {
                file_id: 0,
                lines: vec![5, 12, 30],
            }],
        );
        let index = ContentIndex {
            root: "C:\\test".to_string(),
            created_at: 1000000,
            files: vec!["C:\\test\\Program.cs".to_string()],
            index: idx,
            total_tokens: 100,
            extensions: vec!["cs".to_string()],
            file_token_counts: vec![50],
            ..Default::default()
        };
        let encoded = bincode::serialize(&index).unwrap();
        let decoded: ContentIndex = bincode::deserialize(&encoded).unwrap();
        assert_eq!(decoded.root, "C:\\test");
        assert_eq!(decoded.files.len(), 1);
        assert_eq!(decoded.total_tokens, 100);
        assert_eq!(decoded.file_token_counts, vec![50]);
        let postings = decoded.index.get("httpclient").unwrap();
        assert_eq!(postings.len(), 1);
        assert_eq!(postings[0].file_id, 0);
        assert_eq!(postings[0].lines, vec![5, 12, 30]);
    }

    // ─────────────────────────────────────────────────────────────────

    #[test]
    fn test_regex_token_matching() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("caches.cs")).unwrap();
        writeln!(f1, "ITenantCache IUserCache ISessionCache INotAMatch").unwrap();

        let args = ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            no_ignore: true,
            threads: 1,
            ..Default::default()
        };
        let index = build_content_index(&args).unwrap();

        // Regex "i.*cache" should match itenantcache, iusercache, isessioncache
        let re = Regex::new("(?i)^i.*cache$").unwrap();
        let matching_tokens: Vec<&String> = index.index.keys()
            .filter(|k| re.is_match(k))
            .collect();

        assert!(matching_tokens.len() >= 3,
            "Should match at least 3 cache tokens, got {}: {:?}", matching_tokens.len(), matching_tokens);

        // "inotamatch" should NOT match the cache regex
        assert!(
            !matching_tokens.contains(&&"inotamatch".to_string()),
            "inotamatch should not match i.*cache pattern"
        );
    }

    #[test]
    fn test_regex_no_match() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("simple.cs")).unwrap();
        writeln!(f1, "class Foo {{ int x; }}").unwrap();

        let args = ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            no_ignore: true,
            threads: 1,
            ..Default::default()
        };
        let index = build_content_index(&args).unwrap();

        let re = Regex::new("(?i)^zzzznonexistent$").unwrap();
        let matching: Vec<&String> = index.index.keys()
            .filter(|k| re.is_match(k))
            .collect();

        assert_eq!(matching.len(), 0, "Non-existent pattern should match 0 tokens");
    }

    #[test]
    fn test_regex_matches_partial_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("async.cs")).unwrap();
        writeln!(f1, "GetAsync PostAsync SendAsync SyncMethod").unwrap();

        let args = ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            no_ignore: true,
            threads: 1,
            ..Default::default()
        };
        let index = build_content_index(&args).unwrap();

        // Pattern ".*async" should match getasync, postasync, sendasync
        let re = Regex::new("(?i)^.*async$").unwrap();
        let matching: Vec<&String> = index.index.keys()
            .filter(|k| re.is_match(k))
            .collect();

        assert!(matching.len() >= 3, "Should match at least 3 async tokens, got {}: {:?}", matching.len(), matching);
        assert!(
            !matching.contains(&&"syncmethod".to_string()),
            "syncmethod should not match .*async$ pattern"
        );
    }

    // ─── cleanup_indexes_for_dir tests ───────────────────

    #[test]
    fn test_cleanup_indexes_for_dir_removes_matching() {
        let tmp = tempfile::tempdir().unwrap();
        let idx_base = tmp.path().join("indexes");
        fs::create_dir_all(&idx_base).unwrap();

        // Create a test directory to act as the "root"
        let test_root = tmp.path().join("myproject");
        fs::create_dir_all(&test_root).unwrap();
        fs::write(test_root.join("hello.cs"), "class Hello {}").unwrap();

        // Build and save indexes for this directory
        let root_str = test_root.to_string_lossy().to_string();

        // Save a file index
        let file_idx = build_index(&IndexArgs {
            dir: root_str.clone(),
            threads: 1,
            ..Default::default()
        }).unwrap();
        save_index(&file_idx, &idx_base).unwrap();

        // Save a content index
        let content_idx = build_content_index(&ContentIndexArgs {
            dir: root_str.clone(),
            threads: 1,
            ..Default::default()
        }).unwrap();
        save_content_index(&content_idx, &idx_base).unwrap();

        // Verify index files exist
        let count_before: usize = fs::read_dir(&idx_base).unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|ext|
                ext == "file-list" || ext == "word-search" || ext == "code-structure"))
            .count();
        assert!(count_before >= 2, "Expected at least 2 index files, got {}", count_before);

        // Run cleanup for that directory
        let removed = cleanup_indexes_for_dir(&root_str, &idx_base);
        assert_eq!(removed, count_before, "Should remove all indexes for the directory");

        // Verify no index files remain
        let count_after: usize = fs::read_dir(&idx_base).unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|ext|
                ext == "file-list" || ext == "word-search" || ext == "code-structure"))
            .count();
        assert_eq!(count_after, 0, "No index files should remain");
    }

    #[test]
    fn test_cleanup_indexes_for_dir_preserves_other() {
        let tmp = tempfile::tempdir().unwrap();
        let idx_base = tmp.path().join("indexes");
        fs::create_dir_all(&idx_base).unwrap();

        // Create two test directories
        let dir_a = tmp.path().join("project_a");
        let dir_b = tmp.path().join("project_b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::write(dir_a.join("a.cs"), "class A {}").unwrap();
        fs::write(dir_b.join("b.cs"), "class B {}").unwrap();

        let root_a = dir_a.to_string_lossy().to_string();
        let root_b = dir_b.to_string_lossy().to_string();

        // Build indexes for both directories
        let idx_a = build_index(&IndexArgs {
            dir: root_a.clone(),
            threads: 1,
            ..Default::default()
        }).unwrap();
        save_index(&idx_a, &idx_base).unwrap();

        let idx_b = build_index(&IndexArgs {
            dir: root_b.clone(),
            threads: 1,
            ..Default::default()
        }).unwrap();
        save_index(&idx_b, &idx_base).unwrap();

        // Cleanup only dir_a
        let removed = cleanup_indexes_for_dir(&root_a, &idx_base);
        assert_eq!(removed, 1, "Should remove exactly 1 index for dir_a");

        // dir_b index should still exist
        let remaining: usize = fs::read_dir(&idx_base).unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|ext|
                ext == "file-list" || ext == "word-search" || ext == "code-structure"))
            .count();
        assert_eq!(remaining, 1, "dir_b index should still exist");
    }

    // ─────────────────────────────────────────────────────────────────

    #[test]
    fn test_phrase_xray_finds_exact_phrase() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("has_phrase.cs")).unwrap();
        writeln!(f1, "using System;").unwrap();
        writeln!(f1, "var client = new HttpClient();").unwrap();
        writeln!(f1, "client.GetAsync(\"/api\");").unwrap();

        let mut f2 = fs::File::create(dir.join("has_words_but_not_phrase.cs")).unwrap();
        writeln!(f2, "// HttpClient is useful").unwrap();
        writeln!(f2, "// but we use new patterns here").unwrap();
        writeln!(f2, "var x = new Something();").unwrap();

        let mut f3 = fs::File::create(dir.join("no_match.cs")).unwrap();
        writeln!(f3, "class Empty {{ }}").unwrap();

        let args = ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            no_ignore: true,
            threads: 1,
            ..Default::default()
        };
        let index = build_content_index(&args).unwrap();

        // Simulate phrase search: tokenize, AND search, then verify
        let phrase = "new HttpClient";
        let phrase_lower = phrase.to_lowercase();
        let phrase_tokens = tokenize(&phrase_lower, 2);

        assert_eq!(phrase_tokens, vec!["new", "httpclient"]);

        // AND search: find files with both "new" AND "httpclient"
        let mut candidate_ids: Option<std::collections::HashSet<u32>> = None;
        for token in &phrase_tokens {
            if let Some(postings) = index.index.get(token.as_str()) {
                let ids: std::collections::HashSet<u32> = postings.iter().map(|p| p.file_id).collect();
                candidate_ids = Some(match candidate_ids {
                    Some(existing) => existing.intersection(&ids).cloned().collect(),
                    None => ids,
                });
            }
        }
        let candidates = candidate_ids.unwrap_or_default();
        // Both files 1 and 2 have "new" and "httpclient" (but not as adjacent phrase in file 2)
        assert!(!candidates.is_empty(), "Should find at least 1 candidate");

        // Verify: only file 1 has the exact phrase
        let mut verified = Vec::new();
        for &fid in &candidates {
            let path = &index.files[fid as usize];
            if let Ok(content) = fs::read_to_string(path)
                && content.to_lowercase().contains(&phrase_lower) {
                    verified.push(fid);
                }
        }

        assert_eq!(verified.len(), 1, "Only 1 file should contain exact phrase 'new HttpClient'");
        assert!(
            index.files[verified[0] as usize].contains("has_phrase"),
            "The verified file should be has_phrase.cs"
        );
    }

    #[test]
    fn test_phrase_search_no_match() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("file.cs")).unwrap();
        writeln!(f1, "class Foo {{ int x; string y; }}").unwrap();

        let args = ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            no_ignore: true,
            threads: 1,
            ..Default::default()
        };
        let index = build_content_index(&args).unwrap();

        let phrase = "new HttpClient";
        let phrase_lower = phrase.to_lowercase();
        let phrase_tokens = tokenize(&phrase_lower, 2);

        // "new" and "httpclient" are not in the index for this file
        let has_all = phrase_tokens.iter().all(|t| index.index.contains_key(t.as_str()));
        assert!(!has_all, "Not all phrase tokens should exist in index");
    }

    #[test]
    fn test_phrase_search_case_insensitive() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let mut f1 = fs::File::create(dir.join("mixed.cs")).unwrap();
        writeln!(f1, "var c = New HTTPCLIENT();").unwrap();

        let args = ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            no_ignore: true,
            threads: 1,
            ..Default::default()
        };
        let index = build_content_index(&args).unwrap();

        let phrase = "new HttpClient";
        let phrase_lower = phrase.to_lowercase();

        // Verify case-insensitive match
        let fid = 0u32;
        let content = fs::read_to_string(&index.files[fid as usize]).unwrap();
        assert!(
            content.to_lowercase().contains(&phrase_lower),
            "Case-insensitive phrase match should work"
        );
    }

    // ─────────────────────────────────────────────────────────────────────
    // Tests for `code_xray::is_path_within` — symlink-aware workspace
    // boundary check used by xray_edit (sync reindex), xray_fast (cache reuse),
    // and xray_grep (validate_search_dir).
    //
    // Regression: previously each call site canonicalized the input path,
    // which resolved symlinked subdirectories like `docs/personal` to their
    // real target (e.g. `D:\Personal`) and falsely classified them as outside
    // the workspace. `is_path_within` does a logical comparison first to match
    // what the indexer (`WalkBuilder::follow_links`) actually sees on disk.
    // ─────────────────────────────────────────────────────────────────────

    #[test]
    fn test_is_path_within_through_symlinked_subdir() {
        // Setup: <tmp>/root + <tmp>/external/file.md, then root/personal -> external.
        // A file accessed via root/personal/file.md must be classified as
        // belonging to root (the indexer sees it under the logical path).
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let external = tmp.path().join("external");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&external).unwrap();
        fs::write(external.join("file.md"), "# external doc").unwrap();

        #[cfg(windows)]
        if !crate::try_test_dir_symlink(&external, root.join("personal")) {
            return;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, root.join("personal")).unwrap();

        let logical_path = root.join("personal").join("file.md");
        let logical_str = logical_path.to_string_lossy().to_string();
        let root_str = root.to_string_lossy().to_string();

        assert!(
            code_xray::is_path_within(&logical_str, &root_str),
            "File reached via symlinked subdir must be inside workspace. \
             logical_path={}, root={}",
            logical_str, root_str
        );
    }

    #[test]
    fn test_is_path_within_genuine_outside_rejected() {
        // Two real sibling directories — one is NOT a subdirectory of the other.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("file.md"), "x").unwrap();

        let outside_file = outside.join("file.md").to_string_lossy().to_string();
        let root_str = root.to_string_lossy().to_string();

        assert!(
            !code_xray::is_path_within(&outside_file, &root_str),
            "Sibling-directory file must NOT be classified inside workspace. \
             outside_file={}, root={}",
            outside_file, root_str
        );
    }

    #[test]
    fn test_is_path_within_traversal_rejected() {
        // Path containing `..` segments that escape the workspace must be
        // rejected even when the textual prefix happens to match (the helper
        // forces a canonical fallback whenever `..` is present).
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        // Real file outside root that the traversal resolves to.
        fs::write(tmp.path().join("escape.txt"), "x").unwrap();

        let traversal = sub.join("..").join("..").join("escape.txt");
        let traversal_str = traversal.to_string_lossy().to_string();
        let root_str = root.to_string_lossy().to_string();

        assert!(
            !code_xray::is_path_within(&traversal_str, &root_str),
            "Path traversal escaping workspace must be rejected. \
             traversal={}, root={}",
            traversal_str, root_str
        );
    }

    #[test]
    fn test_is_path_within_exact_root_accepted() {
        // The workspace root itself is considered "within" the workspace.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let root_str = root.to_string_lossy().to_string();

        assert!(
            code_xray::is_path_within(&root_str, &root_str),
            "Workspace root itself must be inside the workspace. root={}",
            root_str
        );
        // Also accept root with trailing slash.
        let with_slash = format!("{}/", root_str);
        assert!(
            code_xray::is_path_within(&with_slash, &root_str),
            "Workspace root with trailing slash must be inside the workspace."
        );
    }

    // ─── FileIndex.format_version migration & field-order tests ───────────────
    //
    // Resolves MAJOR-2 from the 2026-04-20 full-snapshot review:
    // FileIndex previously had no format_version, leaving its on-disk
    // layout undetectably stale after schema changes. The field is now
    // serialized immediately after `root` so the existing fast header
    // readers (`read_root_from_index_file` / `read_format_version_from_index_file`)
    // work without modification.

    /// Compile-time guard: every field must be listed in this constructor.
    /// Adding a new FileIndex field forces the test author to think about
    /// where it goes relative to `root` / `format_version` (which MUST stay
    /// in slots 0 and 1 to preserve the bincode header-reader contract).
    #[test]
    fn test_file_index_field_count_guard() {
        let _guard = FileIndex {
            // ── Slot 0: root — MUST be first (read_root_from_index_file).
            root: String::new(),
            // ── Slot 1: format_version — MUST be second (read_format_version_from_index_file).
            format_version: 0,
            // ── Remaining fields: order is internal, but adding new fields
            //    BEFORE root or BETWEEN root and format_version breaks both readers.
            created_at: 0,
            max_age_secs: 0,
            entries: Vec::new(),
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        };
        drop(_guard);
    }

    /// Migration regression: `load_index` must reject an on-disk index whose
    /// `format_version` does not match the current `FILE_INDEX_VERSION`. The
    /// caller (`cli/mod.rs`, `mcp/handlers/definitions.rs`) treats `Err(_)`
    /// as "no usable index" and rebuilds, matching the existing pattern for
    /// ContentIndex and DefinitionIndex.
    #[test]
    fn test_load_index_rejects_format_version_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let index_base = tmp.path();

        let dir = tmp.path().join("project");
        fs::create_dir_all(&dir).unwrap();
        let dir_str = clean_path(&dir.to_string_lossy());

        // Save a FileIndex stamped with a deliberately-wrong format_version.
        let stale = FileIndex {
            root: dir_str.clone(),
            format_version: FILE_INDEX_VERSION.wrapping_add(99), // != current
            created_at: 0,
            max_age_secs: 86_400,
            entries: Vec::new(),
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        };
        crate::index::save_index(&stale, index_base).unwrap();

        // load_index must NOT return Ok for a stale-version file.
        let result = crate::index::load_index(&dir_str, index_base);
        assert!(
            result.is_err(),
            "load_index must reject FileIndex with format_version mismatch (got Ok = silent corruption risk)"
        );
    }
    /// Round-trip sanity: a freshly-built FileIndex written by `save_index`
    /// stamps the current `FILE_INDEX_VERSION` and is loaded back successfully.
    #[test]
    fn test_load_index_accepts_current_format_version() {
        let tmp = tempfile::tempdir().unwrap();
        let index_base = tmp.path();

        let dir = tmp.path().join("project");
        fs::create_dir_all(&dir).unwrap();
        let dir_str = clean_path(&dir.to_string_lossy());

        let idx = FileIndex {
            root: dir_str.clone(),
            format_version: FILE_INDEX_VERSION,
            created_at: 1_700_000_000,
            max_age_secs: 86_400,
            entries: Vec::new(),
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        };
        crate::index::save_index(&idx, index_base).unwrap();

        let loaded = crate::index::load_index(&dir_str, index_base)
            .expect("current-version FileIndex must load successfully");
        assert_eq!(loaded.format_version, FILE_INDEX_VERSION);
        assert_eq!(loaded.root, dir_str);
    }
    // ─── End-to-end propagation: --respect-git-exclude ─────────────────
    //
    // Regression test for `docs/bug-reports/2026-04-23_consolidated-fix-plan.md` (Bug 4).
    // PR #128 plumbed `--respect-git-exclude` only into `build_index` /
    // `build_content_index` but NOT into the watcher / incremental / definition
    // walkers. This batch of tests asserts the flag now reaches every walker
    // construction site, AND that the persisted value (Bug 2) is preferred over
    // the CLI flag on auto-rebuild.

    fn init_repo_with_exclude(dir: &std::path::Path, exclude_pattern: &str) {
        std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(dir)
            .status()
            .expect("git init must succeed for the propagation test");
        let info_dir = dir.join(".git").join("info");
        std::fs::create_dir_all(&info_dir).expect("create .git/info");
        std::fs::write(info_dir.join("exclude"), format!("{}\n", exclude_pattern))
            .expect("write .git/info/exclude");
    }

    #[test]
    fn build_index_respects_git_info_exclude() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "public class PublicService {}").unwrap();
        std::fs::write(dir.join("secret.cs"), "public class SecretService {}").unwrap();

        let with_flag = build_index(&IndexArgs {
            dir: dir.to_string_lossy().to_string(),
            respect_git_exclude: true,
            threads: 1,
            ..Default::default()
        }).unwrap();
        assert!(with_flag.entries.iter().all(|e| !e.path.ends_with("secret.cs")),
            "build_index with --respect-git-exclude must skip files in .git/info/exclude (got {:?})",
            with_flag.entries.iter().map(|e| &e.path).collect::<Vec<_>>());
        assert!(with_flag.respect_git_exclude,
            "FileIndex.respect_git_exclude must be persisted so auto-rebuild can preserve it");

        let without_flag = build_index(&IndexArgs {
            dir: dir.to_string_lossy().to_string(),
            respect_git_exclude: false,
            threads: 1,
            ..Default::default()
        }).unwrap();
        assert!(without_flag.entries.iter().any(|e| e.path.ends_with("secret.cs")),
            "without --respect-git-exclude, secret.cs must be present (sanity check on .git/info/exclude wiring)");
    }

    #[test]
    fn build_content_index_respects_git_info_exclude() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "fn marker_public_token() {}").unwrap();
        std::fs::write(dir.join("secret.cs"), "fn marker_secret_token() {}").unwrap();

        let idx = build_content_index(&ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            ext: "cs".to_string(),
            respect_git_exclude: true,
            threads: 1,
            ..Default::default()
        }).unwrap();

        assert!(idx.index.contains_key("marker_public_token"),
            "public token must be indexed");
        assert!(!idx.index.contains_key("marker_secret_token"),
            "secret token in excluded file must NOT be indexed (Bug 4 regression)");
        assert!(idx.respect_git_exclude,
            "ContentIndex.respect_git_exclude must be persisted (Bug 2)");
    }

    #[cfg(feature = "lang-csharp")]
    #[test]
    fn build_definition_index_respects_git_info_exclude() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "public class PublicService {}").unwrap();
        std::fs::write(dir.join("secret.cs"), "public class SecretService {}").unwrap();

        let idx = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            ext: "cs".to_string(),
            threads: 1,
            respect_git_exclude: true,
        });

        assert!(idx.name_index.contains_key("publicservice"),
            "public class must be indexed");
        assert!(!idx.name_index.contains_key("secretservice"),
            "class in excluded file must NOT be indexed (Bug 4 regression: \
             definitions/mod.rs walker hardcoded git_exclude(false))");
        assert!(idx.respect_git_exclude,
            "DefinitionIndex.respect_git_exclude must be persisted (Bug 2)");
    }

    #[cfg(feature = "lang-csharp")]
    #[test]
    fn incremental_reconcile_respects_git_info_exclude() {
        // Bug 4: definitions/incremental.rs had two walker sites hardcoded to
        // git_exclude(false). Even if the initial build excluded a file, a
        // reconcile would re-add it. This test asserts the flag is propagated
        // through the reconcile path.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "public class PublicService {}").unwrap();

        let mut idx = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            ext: "cs".to_string(),
            threads: 1,
            respect_git_exclude: true,
        });

        // Now drop the excluded file on disk AFTER index build, then reconcile.
        // Without the fix, reconcile would walk it (.git_exclude(false) hardcoded)
        // and add SecretService to the index.
        std::fs::write(dir.join("secret.cs"), "public class SecretService {}").unwrap();

        let extensions = vec!["cs".to_string()];
        let (added, _modified, _removed) = crate::definitions::reconcile_definition_index(
            &mut idx,
            &dir.to_string_lossy(),
            &extensions,
            true,
        );

        assert_eq!(added, 0, "reconcile must NOT pick up files in .git/info/exclude when respect_git_exclude=true");
        assert!(!idx.name_index.contains_key("secretservice"),
            "excluded class must remain absent after reconcile (Bug 4 regression)");
    }

    #[test]
    fn auto_rebuild_preserves_persisted_respect_git_exclude() {
        // Bug 2: `xray fast` / `xray grep` auto-rebuild paths previously
        // hardcoded args.respect_git_exclude (default=false), silently
        // dropping the user's original choice on stale indexes.
        // Now the value is persisted in *.meta + bincode struct, and
        // resolve_respect_git_exclude() prefers persisted over CLI arg.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "fn marker_public() {}").unwrap();
        std::fs::write(dir.join("secret.cs"), "fn marker_secret() {}").unwrap();

        let idx_base = tmp.path().join("idx");
        std::fs::create_dir_all(&idx_base).unwrap();

        // Build & save a content index WITH the flag honoured.
        let original = build_content_index(&ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            ext: "cs".to_string(),
            respect_git_exclude: true,
            threads: 1,
            ..Default::default()
        }).unwrap();
        save_content_index(&original, &idx_base).unwrap();

        // Reload from disk — the flag must round-trip via bincode.
        let loaded = load_content_index(
            &dir.to_string_lossy(),
            "cs",
            &idx_base,
        ).expect("content index must load with current format_version");

        assert!(loaded.respect_git_exclude,
            "ContentIndex.respect_git_exclude must round-trip via bincode (Bug 2)");
        assert!(!loaded.index.contains_key("marker_secret"),
            "loaded index must still exclude secret tokens — sanity check");
    }