//! In-app updates from the project's GitHub releases.
//!
//! The app asks GitHub for the list of releases, and if one is newer than
//! the running version it downloads that release's `.exe`, checks it, and
//! swaps it in for the running one. Nothing is contacted until the user
//! presses the button.

use anyhow::{anyhow, bail, Context, Result};
use std::cmp::Ordering;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as Atomic};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

/// Name of the release file that is the app itself.
pub const ASSET: &str = "quick-photo-resizer.exe";

/// A version such as `0.1.0` or `0.1.0-beta.2`, ordered the semver way:
/// a version with a suffix comes before the same version without one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    // Declared first: numbers sort before words.
    Number(u64),
    Word(String),
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches(['v', 'V']);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.').map(|n| n.parse::<u64>().ok());
        let core = [numbers.next()??, numbers.next()??, numbers.next()??];
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) if pre.is_empty() => return None,
            Some(pre) => pre
                .split('.')
                .map(|part| part.parse::<u64>().map(Part::Number).unwrap_or_else(|_| Part::Word(part.to_owned())))
                .collect(),
        };
        Some(Self { core, pre })
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is valid")
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.core[0], self.core[1], self.core[2])?;
        for (i, part) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match part {
                Part::Number(n) => write!(f, "{n}")?,
                Part::Word(w) => f.write_str(w)?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Direct download address of the `.exe`.
    pub url: String,
    pub size: u64,
    /// `sha256:<hex>` when GitHub provides it.
    pub digest: Option<String>,
    pub prerelease: bool,
}

/// The newest release in GitHub's JSON list that is newer than `current`
/// and carries the app's `.exe`. Test builds are only offered when
/// `include_prereleases` is set.
pub fn newest(json: &str, current: &Version, include_prereleases: bool) -> Result<Option<Release>> {
    let list: serde_json::Value = serde_json::from_str(json).context("GitHub's answer wasn't understood")?;
    let list = list.as_array().ok_or_else(|| anyhow!("GitHub's answer wasn't a list of releases"))?;
    let mut best: Option<Release> = None;
    for entry in list {
        if entry["draft"].as_bool().unwrap_or(false) {
            continue;
        }
        let Some(version) = entry["tag_name"].as_str().and_then(Version::parse) else { continue };
        let prerelease = entry["prerelease"].as_bool().unwrap_or(false) || version.is_prerelease();
        if (prerelease && !include_prereleases) || version <= *current {
            continue;
        }
        let Some(asset) = entry["assets"].as_array().and_then(|assets| assets.iter().find(|a| a["name"].as_str() == Some(ASSET)))
        else {
            continue;
        };
        let Some(url) = asset["browser_download_url"].as_str() else { continue };
        let release = Release {
            version,
            url: url.to_owned(),
            size: asset["size"].as_u64().unwrap_or(0),
            digest: asset["digest"].as_str().map(str::to_owned),
            prerelease,
        };
        if best.as_ref().is_none_or(|b| release.version > b.version) {
            best = Some(release);
        }
    }
    Ok(best)
}

/// Address of the release list, derived from the repository in Cargo.toml.
pub fn releases_url() -> String {
    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let slug = repo.rsplit("github.com/").next().unwrap_or(repo);
    format!("https://api.github.com/repos/{slug}/releases?per_page=30")
}

fn agent(use_proxy: bool) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    let mut config = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent(concat!("quick-photo-resizer/", env!("CARGO_PKG_VERSION")));
    if !use_proxy {
        config = config.proxy(None);
    }
    config.build().into()
}

fn check(url: &str, include_prereleases: bool, use_proxy: bool) -> Result<Option<Release>> {
    let response = agent(use_proxy).get(url).header("Accept", "application/vnd.github+json").call();
    let mut response = match response {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) => {
            bail!("No releases were found. If the project's repository is private, the app can't see its releases.")
        }
        Err(ureq::Error::StatusCode(403 | 429)) => bail!("GitHub is limiting requests right now. Try again in a few minutes."),
        Err(error) => return Err(anyhow!("Couldn't reach GitHub: {error}")),
    };
    let json = response.body_mut().read_to_string().context("Couldn't read GitHub's answer")?;
    newest(&json, &Version::current(), include_prereleases)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download `release` next to `target` and make sure it is the file GitHub described.
fn download(release: &Release, target: &Path, progress: &AtomicU64, use_proxy: bool) -> Result<PathBuf> {
    use sha2::Digest;
    let fresh = with_suffix(target, ".download");
    let response = agent(use_proxy).get(&release.url).call().map_err(|e| anyhow!("Couldn't download the update: {e}"))?;
    let mut reader = response.into_body().into_reader();
    let mut file = std::fs::File::create(&fresh)
        .with_context(|| format!("Can't write to {}. Is the app in a folder you may change?", fresh.display()))?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    let mut first = [0u8; 2];
    let result = (|| -> Result<()> {
        loop {
            let read = reader.read(&mut buffer).context("The download was interrupted")?;
            if read == 0 {
                break;
            }
            if total < 2 {
                for (i, byte) in buffer[..read].iter().enumerate().take(2 - total as usize) {
                    first[total as usize + i] = *byte;
                }
            }
            hasher.update(&buffer[..read]);
            file.write_all(&buffer[..read])?;
            total += read as u64;
            progress.store(total, Atomic::Relaxed);
        }
        file.flush()?;
        if release.size > 0 && total != release.size {
            bail!("The download is incomplete ({total} of {} bytes).", release.size);
        }
        // Every Windows program starts with "MZ"; anything else is an error page or a wrong file.
        if &first != b"MZ" {
            bail!("The downloaded file isn't a Windows program.");
        }
        if let Some(expected) = release.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
            let actual = hex(&hasher.finalize());
            if !actual.eq_ignore_ascii_case(expected) {
                bail!("The download doesn't match the release's checksum, so it was not installed.");
            }
        }
        Ok(())
    })();
    drop(file);
    if let Err(error) = result {
        let _ = std::fs::remove_file(&fresh);
        return Err(error);
    }
    Ok(fresh)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Put `fresh` where `current` is. The old program is kept as `<name>.old`
/// (Windows lets a running program be renamed but not deleted) and removed
/// the next time the app starts.
pub fn swap(current: &Path, fresh: &Path) -> Result<()> {
    let old = with_suffix(current, ".old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(current, &old)
        .with_context(|| format!("Can't replace {}. Is the app in a folder you may change?", current.display()))?;
    if let Err(error) = std::fs::rename(fresh, current) {
        // Put the working program back.
        let _ = std::fs::rename(&old, current);
        return Err(error).context("Couldn't move the new version into place");
    }
    Ok(())
}

/// Remove what a previous update left behind.
pub fn tidy() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(with_suffix(&exe, ".old"));
        let _ = std::fs::remove_file(with_suffix(&exe, ".download"));
    }
}

/// Start the freshly installed program.
pub fn relaunch() -> Result<()> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe).spawn().context("Couldn't start the new version")?;
    Ok(())
}

pub fn supported() -> bool {
    cfg!(windows)
}

pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading { release: Release, done: Arc<AtomicU64> },
    /// Installed; the new version runs after a restart.
    Installed(Version),
    Failed(String),
}

enum Message {
    Checked(Result<Option<Release>>),
    Installed(Result<Version>),
}

/// Runs update checks and installs off the interface thread.
pub struct Updater {
    pub state: State,
    rx: Option<Receiver<Message>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self { state: State::Idle, rx: None }
    }
}

impl Updater {
    pub fn busy(&self) -> bool {
        matches!(self.state, State::Checking | State::Downloading { .. })
    }

    pub fn check(&mut self, include_prereleases: bool, wake: impl Fn() + Send + 'static) {
        if self.busy() {
            return;
        }
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.state = State::Checking;
        std::thread::spawn(move || {
            let _ = tx.send(Message::Checked(check(&releases_url(), include_prereleases, true)));
            wake();
        });
    }

    pub fn install(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let State::Available(release) = &self.state else { return };
        let release = release.clone();
        let done = Arc::new(AtomicU64::new(0));
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.state = State::Downloading { release: release.clone(), done: done.clone() };
        std::thread::spawn(move || {
            let result = (|| -> Result<Version> {
                let exe = std::env::current_exe().context("Can't find where the app is running from")?;
                let fresh = download(&release, &exe, &done, true)?;
                swap(&exe, &fresh)?;
                Ok(release.version.clone())
            })();
            let _ = tx.send(Message::Installed(result));
            wake();
        });
    }

    /// Collect finished background work. Call once per frame.
    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        let Ok(message) = rx.try_recv() else { return };
        self.rx = None;
        self.state = match message {
            Message::Checked(Ok(Some(release))) => State::Available(release),
            Message::Checked(Ok(None)) => State::UpToDate,
            Message::Installed(Ok(version)) => State::Installed(version),
            Message::Checked(Err(error)) | Message::Installed(Err(error)) => State::Failed(format!("{error:#}")),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    #[test]
    fn versions_parse_and_order_like_semver() {
        assert_eq!(v("v0.1.0").to_string(), "0.1.0");
        assert_eq!(v("0.1.0-beta.2").to_string(), "0.1.0-beta.2");
        assert_eq!(v("1.2.3+build5").to_string(), "1.2.3");
        for bad in ["", "1.2", "1.2.x", "v1.2.3.4", "1.2.3-", "latest"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
        let ordered = ["0.1.0-alpha", "0.1.0-beta.1", "0.1.0-beta.2", "0.1.0-beta.10", "0.1.0-rc.1", "0.1.0", "0.1.1", "0.2.0", "1.0.0"];
        for pair in ordered.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert!(v("0.1.0-beta.2").is_prerelease());
        assert!(!v("0.1.0").is_prerelease());
        // The running build's own version is always readable.
        let _ = Version::current();
    }

    fn release_json(tag: &str, prerelease: bool, draft: bool, assets: &[&str]) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|name| {
                format!(
                    r#"{{"name":"{name}","size":1234,"digest":"sha256:abc","browser_download_url":"https://example.invalid/{tag}/{name}"}}"#
                )
            })
            .collect();
        format!(r#"{{"tag_name":"{tag}","prerelease":{prerelease},"draft":{draft},"assets":[{}]}}"#, assets.join(","))
    }

    #[test]
    fn picks_the_newest_usable_release() {
        let json = format!(
            "[{}]",
            [
                release_json("v0.3.0", false, true, &[ASSET]),                // draft: ignored
                release_json("v0.2.0", false, false, &["notes.zip"]),          // no exe: ignored
                release_json("v0.1.5", false, false, &["other.zip", ASSET]),
                release_json("v0.2.0-beta.1", true, false, &[ASSET]),
                release_json("v0.1.0", false, false, &[ASSET]),
                release_json("nightly", false, false, &[ASSET]),              // not a version: ignored
            ]
            .join(",")
        );
        let stable = newest(&json, &v("0.1.0"), false).unwrap().unwrap();
        assert_eq!(stable.version, v("0.1.5"));
        assert_eq!(stable.url, format!("https://example.invalid/v0.1.5/{ASSET}"));
        assert_eq!((stable.size, stable.digest.as_deref()), (1234, Some("sha256:abc")));

        let with_tests = newest(&json, &v("0.1.0"), true).unwrap().unwrap();
        assert_eq!(with_tests.version, v("0.2.0-beta.1"));
        assert!(with_tests.prerelease);

        // Already on the newest: nothing to offer.
        assert_eq!(newest(&json, &v("0.1.5"), false).unwrap(), None);
        assert_eq!(newest(&json, &v("0.2.0-beta.1"), true).unwrap(), None);
        assert_eq!(newest("[]", &v("0.1.0"), true).unwrap(), None);
        assert!(newest("{\"message\":\"Not Found\"}", &v("0.1.0"), true).is_err());
        assert!(newest("not json", &v("0.1.0"), true).is_err());
    }

    #[test]
    fn the_release_list_address_comes_from_the_repository() {
        let url = releases_url();
        assert!(url.starts_with("https://api.github.com/repos/"), "{url}");
        assert!(url.ends_with("/releases?per_page=30"), "{url}");
        assert!(!url.contains("github.com/https"), "{url}");
    }

    /// Serve one canned HTTP answer per connection on a local port.
    fn serve(answers: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (status, body) in answers {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok() && line != "\r\n" && !line.is_empty() {
                    line.clear();
                }
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        address
    }

    fn program(len: usize) -> Vec<u8> {
        let mut bytes = b"MZ".to_vec();
        bytes.extend((0..len).map(|i| (i % 251) as u8));
        bytes
    }

    fn sha256(bytes: &[u8]) -> String {
        use sha2::Digest;
        format!("sha256:{}", hex(&sha2::Sha256::digest(bytes)))
    }

    #[test]
    fn checks_downloads_verifies_and_swaps() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("app.exe");
        std::fs::write(&exe, b"MZ old program").unwrap();
        let fresh_bytes = program(200_000);

        let base = serve(vec![("200 OK", fresh_bytes.clone())]);
        let release = Release {
            version: v("9.9.9"),
            url: format!("{base}/app.exe"),
            size: fresh_bytes.len() as u64,
            digest: Some(sha256(&fresh_bytes)),
            prerelease: false,
        };
        let progress = AtomicU64::new(0);
        let fresh = download(&release, &exe, &progress, false).unwrap();
        assert_eq!(progress.load(Atomic::Relaxed), fresh_bytes.len() as u64);
        assert_eq!(fresh, dir.path().join("app.exe.download"));

        swap(&exe, &fresh).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), fresh_bytes, "new program is in place");
        assert_eq!(std::fs::read(dir.path().join("app.exe.old")).unwrap(), b"MZ old program", "old one kept until restart");
        assert!(!fresh.exists());
    }

    #[test]
    fn a_bad_download_is_refused_and_leaves_the_app_alone() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("app.exe");
        std::fs::write(&exe, b"MZ old program").unwrap();
        let good = program(5_000);
        let cases: Vec<(&str, Vec<u8>, u64, Option<String>)> = vec![
            ("wrong checksum", good.clone(), good.len() as u64, Some(sha256(b"something else"))),
            ("cut short", good.clone(), good.len() as u64 + 10, Some(sha256(&good))),
            ("not a program", b"<html>error</html>".to_vec(), 18, None),
        ];
        for (name, body, size, digest) in cases {
            let base = serve(vec![("200 OK", body)]);
            let release = Release { version: v("9.9.9"), url: format!("{base}/app.exe"), size, digest, prerelease: false };
            let error = download(&release, &exe, &AtomicU64::new(0), false).unwrap_err();
            assert!(!error.to_string().is_empty(), "{name}");
            assert!(!dir.path().join("app.exe.download").exists(), "{name}: no leftovers");
            assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old program", "{name}: app untouched");
        }
        // A server error is reported, not installed.
        let base = serve(vec![("500 Internal Server Error", b"oops".to_vec())]);
        let release = Release { version: v("9.9.9"), url: format!("{base}/app.exe"), size: 4, digest: None, prerelease: false };
        assert!(download(&release, &exe, &AtomicU64::new(0), false).is_err());
    }

    #[test]
    fn a_failed_swap_puts_the_old_program_back() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("app.exe");
        std::fs::write(&exe, b"MZ old program").unwrap();
        let missing = dir.path().join("never-downloaded");
        assert!(swap(&exe, &missing).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old program");
    }

    #[test]
    fn reads_the_release_list_over_http() {
        let json = format!("[{}]", release_json("v99.0.0", false, false, &[ASSET]));
        let base = serve(vec![("200 OK", json.into_bytes()), ("404 Not Found", b"{}".to_vec())]);
        let found = check(&format!("{base}/releases"), false, false).unwrap().unwrap();
        assert_eq!(found.version, v("99.0.0"));
        let missing = check(&format!("{base}/releases"), false, false).unwrap_err();
        assert!(missing.to_string().contains("private"), "{missing}");
    }
}
