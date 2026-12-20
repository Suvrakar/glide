//! Pinned whisper.cpp models: registry, verification and the one downloader.
//!
//! whisper.cpp parses model files in C, so a file is checked against its
//! pinned size and SHA-256 after download **and before every load**.
use crate::VoiceError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Hugging Face commit of `ggerganov/whisper.cpp` the URLs are pinned to.
pub const HF_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub name: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub english_only: bool,
}

/// Quantized (q5_1) ggml models; hashes are the HF `lfs.oid` values.
pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        name: "tiny",
        file: "ggml-tiny-q5_1.bin",
        size: 32_152_673,
        sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
        english_only: false,
    },
    ModelSpec {
        name: "tiny.en",
        file: "ggml-tiny.en-q5_1.bin",
        size: 32_166_155,
        sha256: "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b",
        english_only: true,
    },
    ModelSpec {
        name: "base",
        file: "ggml-base-q5_1.bin",
        size: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
        english_only: false,
    },
    ModelSpec {
        name: "base.en",
        file: "ggml-base.en-q5_1.bin",
        size: 59_721_011,
        sha256: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
        english_only: true,
    },
    ModelSpec {
        name: "small",
        file: "ggml-small-q5_1.bin",
        size: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        english_only: false,
    },
    ModelSpec {
        name: "small.en",
        file: "ggml-small.en-q5_1.bin",
        size: 190_098_681,
        sha256: "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30",
        english_only: true,
    },
];

pub const DEFAULT_MODEL: &str = "base";

impl ModelSpec {
    pub fn by_name(name: &str) -> Result<&'static ModelSpec, VoiceError> {
        MODELS
            .iter()
            .find(|m| m.name == name)
            .ok_or_else(|| VoiceError::UnknownModel(name.to_string()))
    }

    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{HF_REVISION}/{}",
            self.file
        )
    }

    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(self.file)
    }
}

/// Streaming SHA-256 + size check. Ok(false) on mismatch, Err only for I/O.
pub fn verify_file(path: &Path, spec: &ModelSpec) -> Result<bool, VoiceError> {
    let mut f = std::fs::File::open(path)?;
    if f.metadata()?.len() != spec.size {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()) == spec.sha256)
}

/// Returns the installed, verified model path, or `ModelMissing` /
/// `Checksum` (corrupt file: re-download with `--force`).
pub fn installed_model(dir: &Path, spec: &ModelSpec) -> Result<PathBuf, VoiceError> {
    let path = spec.path_in(dir);
    if !path.is_file() {
        return Err(VoiceError::ModelMissing {
            name: spec.name.to_string(),
        });
    }
    if !verify_file(&path, spec)? {
        return Err(corrupt(&path, spec));
    }
    Ok(path)
}

/// Reads an installed model into memory and verifies those exact bytes, so
/// what gets parsed is what was checked (no window to swap the file).
/// `ModelMissing` / `Checksum` like [`installed_model`].
pub fn read_verified(dir: &Path, spec: &ModelSpec) -> Result<Vec<u8>, VoiceError> {
    let path = spec.path_in(dir);
    if !path.is_file() {
        return Err(VoiceError::ModelMissing {
            name: spec.name.to_string(),
        });
    }
    let bytes = std::fs::read(&path)?;
    if bytes.len() as u64 != spec.size || hex(&Sha256::digest(&bytes)) != spec.sha256 {
        return Err(corrupt(&path, spec));
    }
    Ok(bytes)
}

fn corrupt(path: &Path, spec: &ModelSpec) -> VoiceError {
    VoiceError::Checksum(format!(
        "{}; re-download with `glide voice download-model {} --force`",
        path.display(),
        spec.name
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    AlreadyInstalled(PathBuf),
    Downloaded(PathBuf),
}

/// True unless a verified copy is already in `dir` (or `force`).
pub fn needs_download(dir: &Path, spec: &ModelSpec, force: bool) -> Result<bool, VoiceError> {
    let path = spec.path_in(dir);
    if force || !path.is_file() {
        return Ok(true);
    }
    Ok(!verify_file(&path, spec)?)
}

/// Production entry: HTTPS-only client (redirects too, at most 10), 30 s
/// connect / 60 s read timeouts. Skips if a verified file exists and `!force`.
pub async fn download_model(
    spec: &ModelSpec,
    dir: &Path,
    force: bool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<DownloadOutcome, VoiceError> {
    std::fs::create_dir_all(dir)?;
    let dest = spec.path_in(dir);
    if !needs_download(dir, spec, force)? {
        return Ok(DownloadOutcome::AlreadyInstalled(dest));
    }
    let client = download_client()?;
    fetch_verified(&client, &spec.url(), spec, &dest, progress).await?;
    Ok(DownloadOutcome::Downloaded(dest))
}

/// What to do with a redirect during a model download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectDecision {
    Follow,
    /// Too many redirects: stop and return the redirect response (fails as a non-2xx).
    Stop,
    /// A redirect to anything but https.
    Refuse,
}

/// Redirect rule for model downloads: https only, at most 10 hops.
pub fn redirect_decision(scheme: &str, previous_hops: usize) -> RedirectDecision {
    if scheme != "https" {
        RedirectDecision::Refuse
    } else if previous_hops >= 10 {
        RedirectDecision::Stop
    } else {
        RedirectDecision::Follow
    }
}

/// The model-download client: HTTPS only (redirects too, at most 10), 30 s
/// connect and 60 s read timeouts.
pub fn download_client() -> Result<reqwest::Client, VoiceError> {
    reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(
            |a| match redirect_decision(a.url().scheme(), a.previous().len()) {
                RedirectDecision::Follow => a.follow(),
                RedirectDecision::Stop => a.stop(),
                RedirectDecision::Refuse => a.error("non-https redirect"),
            },
        ))
        .build()
        .map_err(|e| VoiceError::Download(e.to_string()))
}

/// Testable core: fetch `url` with `client` into `dest` (via `dest.part`), hashing while
/// streaming; abort when bytes exceed `spec.size`; on any failure remove `.part`;
/// rename only after size and hash match.
pub async fn fetch_verified(
    client: &reqwest::Client,
    url: &str,
    spec: &ModelSpec,
    dest: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), VoiceError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    match stream_to(client, url, spec, &part, progress).await {
        Ok(()) => std::fs::rename(&part, dest).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            VoiceError::Io(e)
        }),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

/// English-only (`.en`) models need language `None`/auto or `en`.
pub fn language_ok(spec: &ModelSpec, language: Option<&str>) -> Result<(), String> {
    match language {
        Some(l) if spec.english_only && !l.eq_ignore_ascii_case("en") && !l.eq_ignore_ascii_case("auto") => {
            Err(format!(
                "voice model {} is English-only; use language en or auto, or a multilingual model (tiny, base, small)",
                spec.name
            ))
        }
        _ => Ok(()),
    }
}

/// Downloads into `part`, hashing as it goes; checks size and hash at the end.
async fn stream_to(
    client: &reqwest::Client,
    url: &str,
    spec: &ModelSpec,
    part: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), VoiceError> {
    let dl = |e: reqwest::Error| VoiceError::Download(e.to_string());
    let mut resp = client.get(url).send().await.map_err(dl)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(VoiceError::Download(format!("HTTP {status} from {url}")));
    }
    if let Some(len) = resp.content_length() {
        if len != spec.size {
            return Err(VoiceError::Download(format!(
                "{url} is {len} bytes, expected {}",
                spec.size
            )));
        }
    }
    let mut file = std::fs::File::create(part)?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    while let Some(chunk) = resp.chunk().await.map_err(dl)? {
        done += chunk.len() as u64;
        if done > spec.size {
            return Err(VoiceError::Download(format!(
                "{url} sent more than the expected {} bytes",
                spec.size
            )));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)?;
        progress(done, spec.size);
    }
    file.sync_all()?;
    if done != spec.size {
        return Err(VoiceError::Download(format!(
            "{url} ended after {done} of {} bytes",
            spec.size
        )));
    }
    if hex(&hasher.finalize()) != spec.sha256 {
        return Err(VoiceError::Checksum(spec.file.to_string()));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const HELLO: ModelSpec = ModelSpec {
        name: "hello",
        file: "hello.bin",
        size: 5,
        sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        english_only: false,
    };

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("glide-voice-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn part_of(p: &Path) -> PathBuf {
        PathBuf::from(format!("{}.part", p.display()))
    }

    #[test]
    fn registry_is_pinned_and_well_formed() {
        let prefix = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/{HF_REVISION}/");
        assert!(prefix.contains("/5359861c739e955e79d9a303bcbc70fb988958b1/"));
        let mut names = std::collections::HashSet::new();
        for m in MODELS {
            assert_eq!(m.url(), format!("{prefix}{}", m.file));
            assert_eq!(m.sha256.len(), 64, "{}", m.name);
            assert!(
                m.sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
                "{}",
                m.name
            );
            assert!(names.insert(m.name), "duplicate {}", m.name);
            assert_eq!(m.english_only, m.name.ends_with(".en"), "{}", m.name);
            assert!(m.size > 1_000_000);
        }
        assert_eq!(MODELS.len(), 6);
        assert_eq!(ModelSpec::by_name(DEFAULT_MODEL).unwrap().name, "base");
        assert_eq!(
            ModelSpec::by_name("small.en").unwrap().file,
            "ggml-small.en-q5_1.bin"
        );
        assert!(matches!(
            ModelSpec::by_name("huge"),
            Err(VoiceError::UnknownModel(n)) if n == "huge"
        ));
        assert_eq!(
            HELLO.path_in(Path::new("/m")),
            Path::new("/m").join("hello.bin")
        );
    }

    #[test]
    fn verify_file_checks_size_and_hash() {
        let d = tmp("verify");
        let f = d.join("hello.bin");
        std::fs::write(&f, b"hello").unwrap();
        assert!(verify_file(&f, &HELLO).unwrap());
        std::fs::write(&f, b"hellO").unwrap();
        assert!(!verify_file(&f, &HELLO).unwrap());
        std::fs::write(&f, b"hello!").unwrap();
        assert!(!verify_file(&f, &HELLO).unwrap());
        assert!(matches!(
            verify_file(&d.join("none"), &HELLO),
            Err(VoiceError::Io(_))
        ));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn installed_model_missing_and_corrupt() {
        let d = tmp("installed");
        assert!(matches!(
            installed_model(&d, &HELLO),
            Err(VoiceError::ModelMissing { name }) if name == "hello"
        ));
        std::fs::write(d.join("hello.bin"), b"jello").unwrap();
        let err = installed_model(&d, &HELLO).unwrap_err();
        assert!(matches!(err, VoiceError::Checksum(_)), "{err:?}");
        assert!(err.to_string().contains("--force"), "{err}");
        std::fs::write(d.join("hello.bin"), b"hello").unwrap();
        assert_eq!(installed_model(&d, &HELLO).unwrap(), d.join("hello.bin"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn read_verified_returns_checked_bytes() {
        let d = tmp("readv");
        assert!(matches!(
            read_verified(&d, &HELLO),
            Err(VoiceError::ModelMissing { .. })
        ));
        std::fs::write(d.join("hello.bin"), b"hellO").unwrap();
        assert!(matches!(
            read_verified(&d, &HELLO),
            Err(VoiceError::Checksum(_))
        ));
        std::fs::write(d.join("hello.bin"), b"hello!").unwrap();
        assert!(matches!(
            read_verified(&d, &HELLO),
            Err(VoiceError::Checksum(_))
        ));
        std::fs::write(d.join("hello.bin"), b"hello").unwrap();
        assert_eq!(read_verified(&d, &HELLO).unwrap(), b"hello");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn download_skips_verified_existing() {
        let d = tmp("needs");
        assert!(needs_download(&d, &HELLO, false).unwrap());
        std::fs::write(d.join("hello.bin"), b"hello").unwrap();
        assert!(!needs_download(&d, &HELLO, false).unwrap());
        assert!(needs_download(&d, &HELLO, true).unwrap());
        std::fs::write(d.join("hello.bin"), b"jello").unwrap();
        assert!(needs_download(&d, &HELLO, false).unwrap());
        std::fs::remove_dir_all(&d).ok();
    }

    async fn serve(status: u16, body: &'static [u8]) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/m.bin"))
            .respond_with(ResponseTemplate::new(status).set_body_bytes(body))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn fetch_verified_happy_path() {
        let server = serve(200, b"hello").await;
        let d = tmp("fetch-ok").join("nested");
        let dest = d.join("hello.bin");
        let mut seen = Vec::new();
        fetch_verified(
            &reqwest::Client::new(),
            &format!("{}/m.bin", server.uri()),
            &HELLO,
            &dest,
            &mut |done, total| seen.push((done, total)),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
        assert!(!part_of(&dest).exists());
        assert_eq!(seen.last(), Some(&(5, 5)));
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[tokio::test]
    async fn fetch_verified_bad_hash_leaves_nothing() {
        let server = serve(200, b"hellO").await;
        let d = tmp("fetch-hash");
        let dest = d.join("hello.bin");
        let r = fetch_verified(
            &reqwest::Client::new(),
            &format!("{}/m.bin", server.uri()),
            &HELLO,
            &dest,
            &mut |_, _| {},
        )
        .await;
        assert!(matches!(r, Err(VoiceError::Checksum(_))), "{r:?}");
        assert!(!dest.exists());
        assert!(!part_of(&dest).exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[tokio::test]
    async fn fetch_verified_oversize_aborts() {
        let server = serve(200, b"hello!").await;
        let d = tmp("fetch-big");
        let dest = d.join("hello.bin");
        let r = fetch_verified(
            &reqwest::Client::new(),
            &format!("{}/m.bin", server.uri()),
            &HELLO,
            &dest,
            &mut |_, _| {},
        )
        .await;
        assert!(matches!(r, Err(VoiceError::Download(_))), "{r:?}");
        assert!(!dest.exists());
        assert!(!part_of(&dest).exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[tokio::test]
    async fn fetch_verified_http_error() {
        let server = serve(404, b"nope").await;
        let d = tmp("fetch-404");
        let dest = d.join("hello.bin");
        let r = fetch_verified(
            &reqwest::Client::new(),
            &format!("{}/m.bin", server.uri()),
            &HELLO,
            &dest,
            &mut |_, _| {},
        )
        .await;
        match r {
            Err(VoiceError::Download(m)) => assert!(m.contains("404"), "{m}"),
            other => panic!("{other:?}"),
        }
        assert!(!dest.exists());
        assert!(!part_of(&dest).exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[tokio::test]
    async fn download_client_refuses_plain_http() {
        let server = serve(200, b"hello").await;
        let r = download_client()
            .unwrap()
            .get(format!("{}/m.bin", server.uri()))
            .send()
            .await;
        assert!(r.is_err(), "plain http must be refused");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn redirect_policy_is_https_only_and_bounded() {
        assert_eq!(redirect_decision("https", 0), RedirectDecision::Follow);
        assert_eq!(redirect_decision("https", 9), RedirectDecision::Follow);
        assert_eq!(redirect_decision("https", 10), RedirectDecision::Stop);
        assert_eq!(redirect_decision("http", 0), RedirectDecision::Refuse);
        assert_eq!(redirect_decision("ftp", 3), RedirectDecision::Refuse);
    }

    /// One-shot HTTP/1.1 server on 127.0.0.1 that streams `body` chunked (no
    /// Content-Length), so only the streaming size cap can catch an oversize body.
    fn chunked_server(body: &'static [u8]) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(sock.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            );
            for b in body.chunks(2) {
                let _ = write!(sock, "{:x}\r\n", b.len());
                let _ = sock.write_all(b);
                let _ = sock.write_all(b"\r\n");
            }
            let _ = sock.write_all(b"0\r\n\r\n");
        });
        format!("http://{addr}/m.bin")
    }

    #[tokio::test]
    async fn fetch_verified_streamed_oversize_aborts() {
        let url = chunked_server(b"hello, world");
        let d = tmp("fetch-chunked");
        let dest = d.join("hello.bin");
        let r = fetch_verified(&reqwest::Client::new(), &url, &HELLO, &dest, &mut |_, _| {}).await;
        match r {
            Err(VoiceError::Download(m)) => assert!(m.contains("more than"), "{m}"),
            other => panic!("{other:?}"),
        }
        assert!(!dest.exists());
        assert!(!part_of(&dest).exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn language_rules() {
        let base_en = ModelSpec::by_name("base.en").unwrap();
        let base = ModelSpec::by_name("base").unwrap();
        assert!(language_ok(base_en, Some("de")).is_err());
        assert!(language_ok(base_en, None).is_ok());
        assert!(language_ok(base_en, Some("EN")).is_ok());
        assert!(language_ok(base, Some("de")).is_ok());
        assert!(language_ok(base, None).is_ok());
    }
}
