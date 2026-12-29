//! This is a separate test binary because it changes the environment, which is
//! shared by the whole process.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use rattler_git::{GitUrl, git::GitReference, source::GitSource};
use rattler_networking::LazyClient;
use reqwest_middleware::ClientWithMiddleware;

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Creates a repository with a single commit that contains `file`.
fn init_repo(repo: &Path, file: &str) {
    std::fs::create_dir_all(repo).unwrap();
    git(repo, &["init"]);
    git(repo, &["config", "user.email", "test@example.com"]);
    git(repo, &["config", "user.name", "Test"]);
    // Commits must not depend on the developer's signing setup.
    git(repo, &["config", "commit.gpgSign", "false"]);
    std::fs::write(repo.join(file), file).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "initial"]);
}

/// Git sets variables like `GIT_DIR` for the hooks it runs, and they take
/// precedence over the working directory. Fetching from a hook must not touch
/// the repository the hook runs for.
#[test]
fn fetch_ignores_the_repository_of_a_git_hook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();

    let submodule = root.join("submodule");
    init_repo(&submodule, "submodule.txt");
    let dependency = root.join("dependency");
    init_repo(&dependency, "dependency.txt");
    let submodule_url = url::Url::from_directory_path(&submodule).unwrap();
    git(
        &dependency,
        &["submodule", "add", submodule_url.as_str(), "sub"],
    );
    git(&dependency, &["commit", "-m", "add submodule"]);

    // Only hooks in a linked worktree get an absolute `GIT_DIR`.
    let user = root.join("user");
    init_repo(&user, "user.txt");
    let worktree = root.join("worktree");
    git(
        &user,
        &["worktree", "add", "--detach", worktree.to_str().unwrap()],
    );
    std::fs::write(worktree.join("staged.txt"), "staged").unwrap();
    git(&worktree, &["add", "staged.txt"]);

    let git_dir = user.join(".git").join("worktrees").join("worktree");
    let files = [
        user.join(".git").join("config"),
        git_dir.join("HEAD"),
        git_dir.join("index"),
        worktree.join("user.txt"),
        worktree.join("staged.txt"),
    ];
    let read_files = || -> Vec<(&PathBuf, Option<Vec<u8>>)> {
        files.iter().map(|f| (f, std::fs::read(f).ok())).collect()
    };
    let before = read_files();

    // SAFETY: this is the only test in this binary and no other thread uses
    // the environment.
    unsafe {
        std::env::set_var("GIT_DIR", &git_dir);
        std::env::set_var("GIT_COMMON_DIR", user.join(".git"));
        std::env::set_var("GIT_INDEX_FILE", git_dir.join("index"));
        std::env::set_var("GIT_WORK_TREE", &worktree);
    }

    let result = GitSource::new(
        GitUrl::from_reference(
            url::Url::from_directory_path(&dependency).unwrap(),
            GitReference::DefaultBranch,
        ),
        LazyClient::new(|| -> ClientWithMiddleware {
            panic!("local repositories must not use HTTP")
        }),
        root.join("cache"),
    )
    .fetch();

    for ((path, before), (_, after)) in before.iter().zip(read_files()) {
        assert!(*before == after, "{} was changed", path.display());
    }
    let checkout = result.unwrap().into_path();
    assert!(checkout.join("dependency.txt").is_file());
    assert!(checkout.join("sub").join("submodule.txt").is_file());
}
