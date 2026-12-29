use base64::Engine;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const REGISTRY: &str = "Txuan2000/dungeon-registry";
const FORK_TRIES: u32 = 15;

pub struct Package<'a> {
    pub full: &'a str,
    pub version: &'a str,
    pub sha256: &'a str,
    pub tarball: &'a Path,
    pub entry: &'a [u8],
}

pub struct Release {
    repo: String,
    tag: String,
}

type Github<'a> = &'a dyn Fn(&[&str]) -> Result<String, String>;

pub fn gh(args: &[&str]) -> Result<String, String> {
    let out = Command::new("gh").args(args).output().map_err(|e| {
        format!("`--submit` cần GitHub CLI (`gh`): {e}\n  = cài tại https://cli.github.com rồi chạy `gh auth login`")
    })?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let answer = String::from_utf8_lossy(&out.stdout);
        return Err(format!("gh: {} {}", why.trim(), answer.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn release_of(url: &str, tarball_name: &str) -> Result<Release, String> {
    let parts: Vec<&str> = url.split('/').collect();
    match parts[..] {
        ["https:", "", "github.com", owner, repo, "releases", "download", tag, file]
            if file == tarball_name && !tag.is_empty() =>
        {
            Ok(Release {
                repo: format!("{owner}/{repo}"),
                tag: tag.into(),
            })
        }
        _ => Err(format!(
            "`--submit` chỉ tải lên được bản phát hành GitHub: `--url` phải có dạng https://github.com/<chủ>/<repo>/releases/download/<tag>/{tarball_name}"
        )),
    }
}

pub fn submit(p: &Package, release: &Release, gh: Github) -> Result<String, String> {
    upload(p, release, gh)?;
    let user = gh(&["api", "user", "--jq", ".login"])?;
    let fork = if REGISTRY.split('/').next() == Some(user.as_str()) {
        REGISTRY.to_string()
    } else {
        let to = format!("repos/{REGISTRY}/forks");
        gh(&["api", "-X", "POST", &to, "--jq", ".full_name"])?
    };
    let title = format!("{} {}", p.full, p.version);
    let branch = format!("{}-{}", p.full[1..].replace('/', "-"), p.version);
    let from = format!("repos/{REGISTRY}/git/ref/heads/main");
    let base = gh(&["api", &from, "--jq", ".object.sha"])?;
    create_branch(&fork, &branch, &base, gh)?;
    let path = format!("index/{}.json", &p.full[1..]);
    write_entry(p, &fork, &branch, &path, &title, gh)?;
    let head = format!("{user}:{branch}");
    let body = format!("`dg publish --submit`\n\nsha256 `{}`", p.sha256);
    gh(&[
        "pr", "create", "-R", REGISTRY, "--base", "main", "--head", &head, "--title", &title,
        "--body", &body,
    ])
}

fn upload(p: &Package, r: &Release, gh: Github) -> Result<(), String> {
    let at = format!("repos/{}/releases/tags/{}", r.repo, r.tag);
    let found = gh(&["api", &at]).map_err(|e| match e.contains("HTTP 404") {
        true => format!(
            "repo {0} chưa có bản phát hành `{1}`; hãy tạo trước: gh release create {1} -R {0}",
            r.repo, r.tag
        ),
        false => e,
    })?;
    let found: Value = serde_json::from_str(&found).map_err(|e| format!("gh: {e}"))?;
    let name = p.tarball.file_name().unwrap_or_default().to_string_lossy();
    let there = found["assets"]
        .as_array()
        .and_then(|all| all.iter().find(|a| a["name"] == *name));
    let Some(there) = there else {
        let file = p.tarball.to_string_lossy();
        return gh(&["release", "upload", &r.tag, &file, "-R", &r.repo]).map(drop);
    };
    if there["digest"] == format!("sha256:{}", p.sha256) {
        return Ok(());
    }
    Err(format!(
        "bản phát hành `{}` đã có file {name} khác nội dung với gói vừa đóng; xoá file đó hoặc tăng `version`",
        r.tag
    ))
}

fn create_branch(fork: &str, branch: &str, base: &str, gh: Github) -> Result<(), String> {
    let (to, name, sha) = (
        format!("repos/{fork}/git/refs"),
        format!("ref=refs/heads/{branch}"),
        format!("sha={base}"),
    );
    let mut tries = 1;
    loop {
        match gh(&["api", "-X", "POST", &to, "-f", &name, "-f", &sha]) {
            Ok(_) => return Ok(()),
            Err(e) if e.contains("Reference already exists") => return Ok(()),
            Err(e) if tries == FORK_TRIES || fork == REGISTRY => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_secs(2)),
        }
        tries += 1;
    }
}

fn write_entry(
    p: &Package,
    fork: &str,
    branch: &str,
    path: &str,
    title: &str,
    gh: Github,
) -> Result<(), String> {
    let to = format!("repos/{fork}/contents/{path}");
    let old = match gh(&["api", &format!("{to}?ref={branch}"), "--jq", ".sha"]) {
        Ok(sha) => Some(format!("sha={sha}")),
        Err(e) if e.contains("HTTP 404") => None,
        Err(e) => return Err(e),
    };
    let (message, branch) = (format!("message={title}"), format!("branch={branch}"));
    let content = base64::engine::general_purpose::STANDARD.encode(p.entry);
    let content = format!("content={content}");
    let mut args = vec!["api", "-X", "PUT", &to, "-f", &message, "-f", &branch];
    args.extend(["-f", &content]);
    if let Some(sha) = &old {
        args.extend(["-f", sha]);
    }
    gh(&args).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    const URL: &str = "https://github.com/acme/tools/releases/download/v1.2.0/hop-1.2.0.tar.gz";

    fn run(
        user: &str,
        assets: Value,
        answers: &[(&str, &str)],
    ) -> (Vec<String>, Result<String, String>) {
        let said = RefCell::new(vec![]);
        let fake = |args: &[&str]| {
            let line = args.join(" ");
            said.borrow_mut().push(line.clone());
            if let Some((_, e)) = answers.iter().find(|(part, _)| line.contains(part)) {
                return Err(e.to_string());
            }
            Ok(match line.as_str() {
                "api user --jq .login" => user.into(),
                l if l.contains("/releases/tags/") => json!({ "assets": assets }).to_string(),
                l if l.contains("/forks") => format!("{user}/dungeon-registry"),
                l if l.contains("git/ref/heads/main") => "b45e".into(),
                l if l.contains("?ref=") => "01d".into(),
                l if l.starts_with("pr create") => "https://github.com/pr/1".into(),
                _ => String::new(),
            })
        };
        let p = Package {
            full: "@acme/hop",
            version: "1.2.0",
            sha256: "feed",
            tarball: Path::new("hop-1.2.0.tar.gz"),
            entry: b"{}\n",
        };
        let release = release_of(URL, "hop-1.2.0.tar.gz").unwrap();
        let done = submit(&p, &release, &fake);
        (said.into_inner(), done)
    }

    #[test]
    fn a_package_goes_to_a_release_and_a_pull_request() {
        let (said, done) = run("acme", json!([]), &[("?ref=", "HTTP 404")]);
        assert_eq!(done.unwrap(), "https://github.com/pr/1");
        let entry = "repos/acme/dungeon-registry/contents/index/acme/hop.json";
        let expected = [
            "api repos/acme/tools/releases/tags/v1.2.0".to_string(),
            "release upload v1.2.0 hop-1.2.0.tar.gz -R acme/tools".into(),
            "api user --jq .login".into(),
            format!("api -X POST repos/{REGISTRY}/forks --jq .full_name"),
            format!("api repos/{REGISTRY}/git/ref/heads/main --jq .object.sha"),
            "api -X POST repos/acme/dungeon-registry/git/refs -f ref=refs/heads/acme-hop-1.2.0 -f sha=b45e".into(),
            format!("api {entry}?ref=acme-hop-1.2.0 --jq .sha"),
            format!("api -X PUT {entry} -f message=@acme/hop 1.2.0 -f branch=acme-hop-1.2.0 -f content=e30K"),
            format!("pr create -R {REGISTRY} --base main --head acme:acme-hop-1.2.0 --title @acme/hop 1.2.0 --body `dg publish --submit`\n\nsha256 `feed`"),
        ];
        assert_eq!(said, expected);
    }

    #[test]
    fn a_second_try_goes_on_where_the_first_stopped() {
        let same = json!([{ "name": "hop-1.2.0.tar.gz", "digest": "sha256:feed" }]);
        let (said, done) = run("acme", same, &[("git/refs", "Reference already exists")]);
        assert!(done.is_ok());
        assert!(!said.iter().any(|l| l.starts_with("release upload")));
        assert!(said
            .iter()
            .any(|l| l.contains("PUT") && l.ends_with("-f sha=01d")));
    }

    #[test]
    fn the_registry_owner_needs_no_fork() {
        let (said, done) = run("Txuan2000", json!([]), &[]);
        assert!(done.is_ok());
        assert!(!said.iter().any(|l| l.contains("/forks")));
    }

    #[test]
    fn a_problem_stops_before_the_pull_request() {
        let other = json!([{ "name": "hop-1.2.0.tar.gz", "digest": "sha256:dead" }]);
        let (said, done) = run("acme", other, &[]);
        assert!(done.unwrap_err().contains("khác nội dung"));
        assert_eq!(said.len(), 1);
        let (said, done) = run("acme", json!([]), &[("releases/tags", "HTTP 404")]);
        assert!(done
            .unwrap_err()
            .contains("gh release create v1.2.0 -R acme/tools"));
        assert_eq!(said.len(), 1);
    }

    #[test]
    fn only_a_github_release_can_be_filled() {
        assert!(release_of(URL, "other-1.0.0.tar.gz").is_err());
        assert!(release_of("https://example.com/hop-1.2.0.tar.gz", "hop-1.2.0.tar.gz").is_err());
    }
}
