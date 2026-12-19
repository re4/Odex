//! Merge isolated workers in the object database. No checkout, index or
//! branch changes are made while computing or validating the combined patch.
use crate::{
    error::{GitError, Result},
    Git,
};
use std::path::{Path, PathBuf};

impl Git {
    async fn swarm_commit(&self, root: &Path, tree: &str, base: &str) -> Result<String> {
        self.cmd_at(root)
            .args(["commit-tree", "--no-gpg-sign", tree, "-p", base, "-m", "Odex swarm merge preview"])
            .env("GIT_AUTHOR_NAME", "Odex")
            .env("GIT_COMMITTER_NAME", "Odex")
            .env("GIT_AUTHOR_EMAIL", "odex@localhost")
            .env("GIT_COMMITTER_EMAIL", "odex@localhost")
            .run_line()
            .await
    }

    async fn require_clean(&self, root: &Path, base: &str) -> Result<()> {
        if self.head_sha().await?.as_deref() != Some(base)
            || !self
                .cmd_at(root)
                .args(["status", "--porcelain", "--untracked-files=normal"])
                .env("GIT_OPTIONAL_LOCKS", "0")
                .run()
                .await?
                .stdout
                .is_empty()
        {
            return Err(GitError::Invalid(
                "The destination changed or contains local edits. Save those changes before combining.".into(),
            ));
        }
        Ok(())
    }

    pub async fn combine_worktrees(&self, base: &str, paths: &[(PathBuf, String)]) -> Result<String> {
        let root = self.repo_root().await?;
        self.require_clean(&root, base).await?;
        let known = self.worktree_list().await?;
        let mut merged = base.to_owned();
        let destination = root.canonicalize()?;
        for (path, branch) in paths {
            let real = path.canonicalize()?;
            let registered = known
                .iter()
                .any(|(p, name)| name.as_ref() == Some(branch) && p.canonicalize().is_ok_and(|v| v == real));
            let git = Git::new(path);
            if real == destination || !registered || git.head_sha().await?.as_deref() != Some(base) {
                return Err(GitError::Invalid(
                    "A worker checkout is missing, switched branches or moved from the base commit. Review it manually.".into()
                ));
            }
            let tree = git.worktree_tree(path).await?;
            let next = self.swarm_commit(&root, &tree, base).await?;
            let out =
                self.cmd_at(&root).args(["merge-tree", "--write-tree", "--name-only", &merged, &next]).output().await?;
            if !out.success() {
                let detail = if out.code == Some(1) {
                    out.stdout_str().lines().skip(1).take_while(|l| !l.is_empty()).collect::<Vec<_>>().join(", ")
                } else {
                    out.stderr_str()
                };
                return Err(GitError::Invalid(format!(
                    "Could not combine the worktrees. No changes applied. Review {detail}"
                )));
            }
            let combined = out.stdout_line();
            let tree =
                combined.lines().next().ok_or_else(|| GitError::Invalid("Git returned no merge tree.".into()))?;
            if !matches!(tree.len(), 40 | 64) || !tree.bytes().all(|x| x.is_ascii_hexdigit()) {
                return Err(GitError::Invalid("Git returned an invalid merge tree.".into()));
            }
            merged = self.swarm_commit(&root, tree, base).await?;
        }
        let patch = self
            .cmd_at(&root)
            .args(["diff", "--no-ext-diff", "--no-textconv", "--binary", "--full-index", base, &merged, "--"])
            .run()
            .await?
            .stdout;
        if patch.is_empty() {
            return Ok("unchanged".into());
        }
        self.require_clean(&root, base).await?;
        self.cmd_at(&root).args(["apply", "--check", "--whitespace=nowarn", "-"]).stdin(patch.clone()).run().await?;
        self.cmd_at(&root).args(["apply", "--whitespace=nowarn", "-"]).stdin(patch).run().await?;
        Ok("applied".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestRepo;

    #[tokio::test]
    async fn clean_merge_handles_disjoint_hunks_and_new_files_without_committing() {
        let repo = TestRepo::new();
        repo.write("same.txt", "a\nb\nc\nd\ne\nf\ng\n");
        repo.commit_all("base");
        let g = Git::new(&repo.path);
        let base = g.head_sha().await.unwrap().unwrap();
        let a = repo.sibling("first");
        let b = repo.sibling("second");
        g.worktree_add(&a, "first", &base).await.unwrap();
        g.worktree_add(&b, "second", &base).await.unwrap();
        std::fs::write(a.join("same.txt"), "A\nb\nc\nd\ne\nf\ng\n").unwrap();
        std::fs::write(b.join("same.txt"), "a\nb\nc\nd\ne\nf\nG\n").unwrap();
        std::fs::write(b.join("new.txt"), "new\n").unwrap();
        let paths = [(a, "first".into()), (b, "second".into())];
        assert_eq!(g.combine_worktrees(&base, &paths).await.unwrap(), "applied");
        assert_eq!(repo.read("same.txt"), "A\nb\nc\nd\ne\nf\nG\n");
        assert_eq!(repo.read("new.txt"), "new\n");
        assert!(repo.git(&["diff", "--cached", "--name-only"]).is_empty());
        assert_eq!(g.head_sha().await.unwrap().unwrap(), base);
        assert!(g.combine_worktrees(&base, &paths).await.is_err());
    }

    #[tokio::test]
    async fn changed_worker_branch_or_commit_is_rejected() {
        let repo = TestRepo::new();
        repo.write("sample", "original\n");
        repo.commit_all("base");
        let g = Git::new(&repo.path);
        let base = g.head_sha().await.unwrap().unwrap();
        let worker = repo.sibling("worker");
        g.worktree_add(&worker, "worker", &base).await.unwrap();
        std::fs::write(worker.join("sample"), "changed\n").unwrap();
        assert!(g.combine_worktrees(&base, &[(worker.clone(), "other".into())]).await.is_err());
        repo.git(&["-C", worker.to_str().unwrap(), "commit", "-am", "change the base"]);
        assert!(g.combine_worktrees(&base, &[(worker, "worker".into())]).await.is_err());
        assert_eq!(repo.read("sample"), "original\n");
    }

    #[tokio::test]
    async fn conflict_does_not_touch_leader_checkout() {
        let repo = TestRepo::new();
        repo.write("file", "before\n");
        repo.commit_all("base");
        let g = Git::new(&repo.path);
        let base = g.head_sha().await.unwrap().unwrap();
        let a = repo.sibling("first");
        let b = repo.sibling("second");
        g.worktree_add(&a, "first", &base).await.unwrap();
        g.worktree_add(&b, "second", &base).await.unwrap();
        std::fs::write(a.join("file"), "A\n").unwrap();
        std::fs::write(b.join("file"), "B\n").unwrap();
        std::fs::write(b.join("extra"), "new\n").unwrap();
        assert!(g.combine_worktrees(&base, &[(a, "first".into()), (b, "second".into())]).await.is_err());
        assert_eq!(repo.read("file"), "before\n");
        assert!(!repo.exists("extra"));
        assert!(repo.git(&["status", "--porcelain"]).is_empty());
    }
}
