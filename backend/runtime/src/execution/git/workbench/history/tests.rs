use super::*;

fn object(id: &str, parents: &[String], message: &str) -> String {
    let mut text = format!("tree {}\n", "a".repeat(id.len()));
    for parent in parents {
        text.push_str(&format!("parent {parent}\n"));
    }
    text.push_str("author Fixture <fixture@example.test> 123 +0000\ncommitter Fixture <fixture@example.test> 124 +0000\ngpgsig first\n continuation\n\n");
    text.push_str(message);
    text
}
fn record(id: &str, text: &[u8]) -> Vec<u8> {
    let mut bytes = format!("{id} commit {}\n", text.len()).into_bytes();
    bytes.extend_from_slice(text);
    bytes.push(b'\n');
    bytes
}

#[test]
fn batch_framing_preserves_raw_parents_crlf_multiline_and_no_final_newline() {
    for width in [40, 64] {
        let ids = vec!["b".repeat(width), "c".repeat(width)];
        let parents = vec!["d".repeat(width), "e".repeat(width), "f".repeat(width)];
        // Header-like text, NUL and blank lines in a message cannot frame records.
        let message = format!(
            "Merge 界\r\n\r\n{} missing\n{} commit 0\n\0tail",
            ids[1], ids[0]
        );
        let first = object(&ids[0], &parents, &message);
        let second = object(&ids[1], &[], "root\r\n");
        let mut bytes = record(&ids[0], first.as_bytes());
        bytes.extend(record(&ids[1], second.as_bytes()));
        let check = format!(
            "{} commit {}\n{} commit {}\n",
            ids[0],
            first.len(),
            ids[1],
            second.len()
        );
        let sizes = parse_batch_check(&check, &ids).unwrap();
        let wrapped = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let commits = parse_batch(
            &decode_batch(&format!("{}\n", wrapped)).unwrap(),
            &ids,
            &sizes,
        )
        .unwrap();
        assert_eq!(commits[0].parents, parents);
        assert_eq!(commits[0].message, message);
        assert_eq!(commits[0].subject, "Merge 界");
        assert_eq!(commits[0].timestamp, 123);
        assert!(commits[1].parents.is_empty());
        assert_eq!(commits[1].message, "root\r\n");
    }
}

#[test]
fn incomplete_extra_missing_wrong_type_size_and_lossy_records_fail_closed() {
    let id = "b".repeat(40);
    let ids = vec![id.clone()];
    let text = object(&id, &[], "Exact\nbody");
    let good = record(&id, text.as_bytes());
    let sizes = vec![text.len()];
    for end in 0..good.len() {
        assert!(
            parse_batch(&good[..end], &ids, &sizes).is_err(),
            "truncation at {end}"
        );
    }
    let mut extra = good.clone();
    extra.push(b'\n');
    assert!(parse_batch(&extra, &ids, &sizes).is_err());
    let mut extra = good.clone();
    extra.extend_from_slice(&good);
    assert!(parse_batch(&extra, &ids, &sizes).is_err());
    let mut terminator = good.clone();
    *terminator.last_mut().unwrap() = b'\r';
    assert!(parse_batch(&terminator, &ids, &sizes).is_err());
    assert!(parse_batch(&good, &ids, &[text.len() + 1]).is_err());
    let mut non_utf8 = text.into_bytes();
    *non_utf8.last_mut().unwrap() = 255;
    assert!(parse_batch(&record(&id, &non_utf8), &ids, &[non_utf8.len()]).is_err());
    for header in [
        format!("{id} missing\n"),
        format!("{id} ambiguous\n"),
        format!("{id} filtered\n"),
        format!("{id} blob 0\n"),
        format!("{} commit 0\n", "c".repeat(40)),
        format!("{id} commit -1\n"),
        format!("{id} commit +1\n"),
        format!("{id} commit 999999999999999999999999999999\n"),
        format!("{id} commit  1\n"),
        format!("{id} commit {}\n", FILE_LIMIT + 1),
        format!("{id} commit 0"),
    ] {
        assert!(parse_batch_check(&header, &ids).is_err(), "{header:?}");
        assert!(
            parse_batch(header.as_bytes(), &ids, &[0]).is_err(),
            "{header:?}"
        );
    }
    assert!(parse_batch_check("", &ids).is_err());
    assert!(parse_batch_check(&format!("{id} commit 0\n{id} commit 0\n"), &ids).is_err());
    assert!(decode_batch("not base64").is_err());
    assert!(parse_batch(&[], &ids, &[]).is_err());
    assert!(parse_batch(&[], &[], &[]).unwrap().is_empty());
}

#[test]
fn byte_budgets_validation_and_unborn_detached_revision_arguments_are_explicit() {
    let ids = vec!["b".repeat(40), "c".repeat(40)];
    assert_eq!(
        parse_batch_check(
            &format!(
                "{} commit {FILE_LIMIT}\n{} commit {FILE_LIMIT}\n",
                ids[0], ids[1]
            ),
            &ids,
        )
        .unwrap(),
        [FILE_LIMIT],
    );
    assert!(batch_input(&vec![ids[0].clone(); 101]).is_err());
    for id in ["HEAD", "--all", "HEAD:path", "a\nrefs/heads/main"] {
        assert!(batch_input(&[id.into()]).is_err());
        assert!(revision_page_args(0, 1, Some(id)).is_err());
    }
    for (skip, limit) in [(0, 0), (0, 101), (100_001, 1)] {
        assert!(revision_page_args(skip, limit, None).is_err());
    }
    let args = revision_page_args(0, 2, None).unwrap();
    assert!(args.contains(&"--all".into()));
    assert!(!args.contains(&"HEAD".into()));
    assert_eq!(
        revision_page_args(2, 2, Some(&ids[0])).unwrap().last(),
        Some(&ids[0])
    );
    for output in [
        format!("{}", ids[0]),
        format!("{}\n{}\n", ids[0], ids[0]),
        format!("{}\r\n", ids[0]),
        "HEAD\n".into(),
    ] {
        assert!(parse_revision_page(&output, 1).is_err());
    }
    assert!(parse_revision_page("", 1).unwrap().is_empty());
    assert!(parse_shallow(Some(b"not-an-oid\n")).is_err());
}

#[test]
fn typed_history_guard_cannot_masquerade_as_saved_state_or_accept_commands() {
    let guard = GitHistoryGuard {
        state: "observation".into(),
    };
    require_history_guard(&guard, &guard).unwrap();
    assert!(require_history_guard(
        &guard,
        &GitHistoryGuard {
            state: "changed".into()
        }
    )
    .is_err());
    let query = GitQuery::Graph {
        cursor: Some(GitHistoryCursor {
            guard: guard.clone(),
            skip: 2,
        }),
        limit: 1,
    };
    assert_eq!(
        serde_json::from_slice::<GitQuery>(&serde_json::to_vec(&query).unwrap()).unwrap(),
        query
    );
    assert!(serde_json::from_value::<GitQuery>(
        serde_json::json!({"Graph":{"cursor":null,"limit":1,"command":"git log"}})
    )
    .is_err());
    assert!(serde_json::from_value::<GitHistoryCursor>(
        serde_json::json!({"guard":{"state":"s","clean":true},"skip":1})
    )
    .is_err());
    let head = "b".repeat(40);
    assert_eq!(
        resolve_history_head("ref: refs/heads/main\n", &[], None).unwrap(),
        (Some("refs/heads/main".into()), None)
    );
    assert_eq!(
        resolve_history_head(&format!("{head}\n"), &[], None).unwrap(),
        (None, Some(head.clone()))
    );
    assert!(resolve_history_head(
        "ref: refs/heads/main\n",
        &[],
        Some(format!("{head} refs/heads/main\n").as_bytes())
    )
    .is_err());
}

use super::super::tests::{resources as setup, Repo};

impl Repo {
    fn commit(&self, tree: &str, parents: &[String], message: &[u8]) -> String {
        let mut content = format!("tree {tree}\n");
        for parent in parents {
            content.push_str(&format!("parent {parent}\n"));
        }
        content.push_str("author Fixture <fixture@example.test> 1234567890 +0000\ncommitter Fixture <fixture@example.test> 1234567890 +0000\n\n");
        let mut bytes = content.into_bytes();
        bytes.extend_from_slice(message);
        self.input(
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            Some(&bytes),
        )
        .trim()
        .into()
    }
}
async fn graph(
    resources: &RuntimeResources,
    owner: &Principal,
    scope: &GitScope,
    cursor: Option<GitHistoryCursor>,
    limit: u16,
) -> Result<GitHistoryPage> {
    let result = query(
        resources,
        "test-machine",
        owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Graph { cursor, limit },
            expected_state: None,
        },
        || async { Ok(()) },
    )
    .await?;
    let GitQueryResult::Graph(page) = result else {
        bail!("Expected graph page")
    };
    Ok(page)
}

#[tokio::test]
#[ignore = "requires disposable SHA-1/SHA-256 Git plus non-root systemd command supervision"]
async fn real_batch_pages_cover_detached_head_multiple_roots_octopus_and_exact_messages() {
    for format in ["sha1", "sha256"] {
        let repo = Repo::with_format(format);
        let tree = repo.git(&["write-tree"]).trim().to_owned();
        let root = repo.commit(&tree, &[], b"Root\r\n\r\nraw tail");
        let other = repo.commit(&tree, &[], b"Unrelated root\n");
        let a = repo.commit(&tree, &[root.clone()], b"A\n");
        let b = repo.commit(&tree, &[root.clone()], b"B\n");
        let merge = repo.commit(
            &tree,
            &[a.clone(), b.clone(), other.clone()],
            b"Octopus\r\nbody",
        );
        let detached = repo.commit(&tree, &[], b"Detached and unreachable from refs\n");
        repo.git(&["update-ref", "refs/heads/main", &merge]);
        repo.git(&["update-ref", "refs/heads/topic", &b]);
        repo.git(&["update-ref", "--no-deref", "HEAD", &detached]);
        let expected: Vec<String> = repo
            .git(&["rev-list", "--all", "--topo-order", &detached])
            .lines()
            .map(str::to_owned)
            .collect();
        let (resources, owner, scope) = setup(&repo).await;
        let mut cursor = None;
        let mut all = Vec::new();
        loop {
            let page = graph(&resources, &owner, &scope, cursor, 2).await.unwrap();
            assert_eq!(page.scope, scope);
            assert_eq!(page.head, Some(detached.clone()));
            assert!(page.head_ref.is_none());
            cursor = page.next_cursor;
            all.extend(page.commits);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(
            all.iter().map(|c| c.object_id.clone()).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            all.iter().find(|c| c.object_id == merge).unwrap().parents,
            vec![a, b, other]
        );
        assert_eq!(
            all.iter().find(|c| c.object_id == root).unwrap().message,
            "Root\r\n\r\nraw tail"
        );
        let page = graph(&resources, &owner, &scope, None, 100).await.unwrap();
        assert_eq!(page.commits, all);
        assert!(page.next_cursor.is_none());
        let cursor = GitHistoryCursor {
            guard: page.guard,
            skip: 0,
        };
        repo.git(&["update-ref", "refs/heads/new", &detached]);
        assert!(graph(&resources, &owner, &scope, Some(cursor), 2)
            .await
            .is_err());
        resources
            .shutdown_owned_work(std::time::Duration::from_secs(3))
            .await;
    }
}

#[tokio::test]
#[ignore = "requires disposable Git and backend command supervision"]
async fn unborn_graph_is_empty_without_invalid_head_resolution() {
    let repo = Repo::new();
    let (resources, owner, scope) = setup(&repo).await;
    let page = graph(&resources, &owner, &scope, None, 1).await.unwrap();
    assert!(page.commits.is_empty() && page.head.is_none() && page.next_cursor.is_none());
    assert_eq!(page.head_ref.as_deref(), Some("refs/heads/main"));
    let tree = repo.git(&["write-tree"]).trim().to_owned();
    let side = repo.commit(&tree, &[], b"Only side exists\n");
    repo.git(&["update-ref", "refs/heads/side", &side]);
    let page = graph(&resources, &owner, &scope, None, 1).await.unwrap();
    assert!(page.head.is_none());
    assert_eq!(page.commits[0].object_id, side);
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires a disposable large Git repository and backend command supervision"]
async fn graph_does_not_hash_files_or_claim_cleanliness_when_mutation_snapshot_is_unavailable() {
    let repo = Repo::new();
    for i in 0..300 {
        std::fs::write(repo.0.join(format!("file-{i}")), "base\n").unwrap();
    }
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "Large tree"]);
    let (resources, owner, scope) = setup(&repo).await;
    let page = graph(&resources, &owner, &scope, None, 2).await.unwrap();
    assert_eq!(page.commits.len(), 1);
    assert!(query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Snapshot,
            expected_state: None,
        },
        || async { Ok(()) }
    )
    .await
    .is_err());
    std::fs::write(repo.0.join("file-0"), vec![b'x'; FILE_LIMIT + 1]).unwrap();
    std::fs::write(repo.0.join("untracked"), "dirty\n").unwrap();
    repo.git(&["add", "untracked"]);
    let next = graph(
        &resources,
        &owner,
        &scope,
        Some(GitHistoryCursor {
            guard: page.guard.clone(),
            skip: 0,
        }),
        2,
    )
    .await
    .unwrap();
    assert_eq!(
        next.guard, page.guard,
        "working and index edits are not a history/mutation guard"
    );
    assert!(preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope,
            operation: GitOperation::AddWorktree {
                branch: "must-not-use-graph-guard".into(),
                commit: page.commits[0].object_id.clone()
            },
        },
        || async { Ok(()) }
    )
    .await
    .is_err());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires disposable Git and backend command supervision"]
async fn changed_refs_head_config_and_shallow_invalidate_cursor_and_postread_guard() {
    let repo = Repo::new();
    let tree = repo.git(&["write-tree"]).trim().to_owned();
    let root = repo.commit(&tree, &[], b"Root\n");
    let tip = repo.commit(&tree, &[root.clone()], b"Tip\n");
    repo.git(&["update-ref", "refs/heads/main", &tip]);
    let (resources, owner, scope) = setup(&repo).await;
    let page = graph(&resources, &owner, &scope, None, 1).await.unwrap();
    let cursor = page.next_cursor.unwrap();
    repo.git(&["update-ref", "refs/heads/side", &root]);
    assert!(graph(&resources, &owner, &scope, Some(cursor), 1)
        .await
        .is_err());
    // The same guard check used AFTER reading detects each observed change too.
    let bench = Workbench::open(
        &resources,
        "test-machine",
        &owner,
        scope.clone(),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    let captured = bench.history_observation().await.unwrap();
    repo.git(&["update-ref", "refs/heads/during-read", &root]);
    assert!(
        bench.graph_from_observation(captured, 0, 2).await.is_err(),
        "changed refs must fail the postread check, not return a mixed page"
    );
    let before = bench.history_observation().await.unwrap();
    repo.git(&["update-ref", "--no-deref", "HEAD", &tip]);
    let after = bench.history_observation().await.unwrap();
    assert!(require_history_guard(&before.guard, &after.guard).is_err());
    let before = after;
    repo.git(&["config", "user.name", "Changed Fixture"]);
    let after = bench.history_observation().await.unwrap();
    assert!(require_history_guard(&before.guard, &after.guard).is_err());
    let before = after;
    std::fs::write(repo.0.join(".git/shallow"), format!("{tip}\n")).unwrap();
    let after = bench.history_observation().await.unwrap();
    assert!(require_history_guard(&before.guard, &after.guard).is_err());
    drop(bench);
    let page = graph(&resources, &owner, &scope, None, 10).await.unwrap();
    assert_eq!(page.shallow, vec![tip.clone()]);
    assert_eq!(
        page.commits
            .iter()
            .find(|c| c.object_id == tip)
            .unwrap()
            .parents,
        vec![root]
    );
    assert!(query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope,
            query: GitQuery::Graph {
                cursor: None,
                limit: 1
            },
            expected_state: Some(page.guard.state),
        },
        || async { Ok(()) }
    )
    .await
    .is_err());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires disposable SHA-256 Git and backend command supervision"]
async fn maximum_batch_page_uses_bounded_transport_and_retains_the_next_commit() {
    let repo = Repo::with_format("sha256");
    let tree = repo.git(&["write-tree"]).trim().to_owned();
    let mut head = None;
    for i in 0..101 {
        let parents: Vec<String> = head.iter().cloned().collect();
        head = Some(repo.commit(&tree, &parents, format!("Commit {i} 界\r\ntail").as_bytes()));
    }
    repo.git(&["update-ref", "refs/heads/main", head.as_deref().unwrap()]);
    let expected: Vec<String> = repo
        .git(&["rev-list", "--all", "--topo-order"])
        .lines()
        .map(str::to_owned)
        .collect();
    let (resources, owner, scope) = setup(&repo).await;
    let first = graph(&resources, &owner, &scope, None, 100).await.unwrap();
    assert_eq!(first.commits.len(), 100);
    let cursor = first.next_cursor.unwrap();
    assert_eq!(cursor.skip, 100);
    let second = graph(&resources, &owner, &scope, Some(cursor), 100)
        .await
        .unwrap();
    assert_eq!(second.commits.len(), 1);
    assert!(second.next_cursor.is_none());
    assert_eq!(
        first
            .commits
            .iter()
            .chain(&second.commits)
            .map(|c| c.object_id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires disposable Git and backend command supervision"]
async fn authority_revocation_after_observation_denies_the_next_protected_read() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let repo = Repo::new();
    let tree = repo.git(&["write-tree"]).trim().to_owned();
    let root = repo.commit(&tree, &[], b"Root\n");
    repo.git(&["update-ref", "refs/heads/main", &root]);
    let (resources, owner, scope) = setup(&repo).await;
    let revoked = std::sync::Arc::new(AtomicBool::new(false));
    let effect_revoked = revoked.clone();
    let bench = Workbench::open(&resources, "test-machine", &owner, scope, move || {
        let revoked = effect_revoked.clone();
        async move {
            ensure!(!revoked.load(Ordering::SeqCst), "session revoked");
            Ok(())
        }
    })
    .await
    .unwrap();
    let captured = bench.history_observation().await.unwrap();
    revoked.store(true, Ordering::SeqCst);
    assert!(bench.graph_from_observation(captured, 0, 1).await.is_err());
    drop(bench);
    assert_eq!(repo.git(&["rev-parse", "refs/heads/main"]).trim(), root);
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires disposable Git and backend command supervision"]
async fn missing_oversized_non_utf8_and_replacement_objects_never_become_fabricated_commits() {
    let repo = Repo::new();
    let tree = repo.git(&["write-tree"]).trim().to_owned();
    let raw = repo.commit(&tree, &[], b"RAW\r\n");
    let replacement = repo.commit(&tree, &[], b"Replacement must not substitute\n");
    repo.git(&["update-ref", "refs/heads/main", &raw]);
    repo.git(&["replace", &raw, &replacement]);
    let oversized = repo.commit(&tree, &[], &vec![b'x'; FILE_LIMIT + 1]);
    let non_utf8 = repo.commit(&tree, &[], b"bad \xff bytes\n");
    let large_a = repo.commit(&tree, &[], &vec![b'a'; 90 * 1024]);
    let large_b = repo.commit(&tree, &[], &vec![b'b'; 90 * 1024]);
    let (resources, owner, scope) = setup(&repo).await;
    let bench = Workbench::open(
        &resources,
        "test-machine",
        &owner,
        scope.clone(),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert_eq!(bench.commits(&[raw]).await.unwrap()[0].message, "RAW\r\n");
    for id in ["f".repeat(40), oversized, non_utf8, tree] {
        assert!(bench.commits(&[id]).await.is_err());
    }
    let commits = bench.commits(&[large_a.clone(), large_b]).await.unwrap();
    assert_eq!(commits.len(), 1, "only the bounded prefix is loaded");
    assert_eq!(commits[0].object_id, large_a);
    drop(bench);
    let request = GitQueryRequest {
        scope: scope.clone(),
        query: GitQuery::Graph {
            cursor: None,
            limit: 1,
        },
        expected_state: None,
    };
    assert!(query(
        &resources,
        "wrong-runtime",
        &owner,
        request.clone(),
        || async { Ok(()) }
    )
    .await
    .is_err());
    assert!(query(
        &resources,
        "test-machine",
        &Principal::verified("other".into(), "admin".into()),
        request.clone(),
        || async { Ok(()) }
    )
    .await
    .is_err());
    assert!(
        query(&resources, "test-machine", &owner, request, || async {
            bail!("session revoked")
        })
        .await
        .is_err()
    );
    std::fs::write(
        repo.0.join(".git/refs/heads/missing"),
        format!("{}\n", "f".repeat(40)),
    )
    .unwrap();
    assert!(
        graph(&resources, &owner, &scope, None, 10).await.is_err(),
        "a missing reachable object is not an empty/root graph or an implicit network fetch"
    );
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
