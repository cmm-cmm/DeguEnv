use super::{Release, cancel_check, file_hash, safe_relative};
use crate::model::Config;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::Path,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

const DOWNLOAD_LIMIT: u64 = 128 * 1024 * 1024;
const EXTRACT_LIMIT: u64 = 512 * 1024 * 1024;

pub(super) fn download(
    release: &Release,
    file: &mut File,
    config: &Config,
    cancel: &AtomicBool,
    progress: &impl Fn(&str),
) -> Result<()> {
    let started = Instant::now();
    let deadline = Duration::from_secs(config.timeout_seconds);
    let mut expected = None;
    for attempt in 0..=config.retries {
        cancel_check(cancel)?;
        let remaining = deadline.saturating_sub(started.elapsed());
        ensure!(!remaining.is_zero(), "Hết thời gian tải PHP");
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(remaining))
            .max_redirects(0)
            .user_agent(concat!("deguenv/", env!("CARGO_PKG_VERSION")))
            .tls_config(crate::process::tls())
            .build()
            .new_agent();
        let result = transfer(&agent, &release.url, file, &mut expected, cancel, progress);
        match result {
            Ok(()) => {
                file.seek(io::SeekFrom::Start(0))?;
                ensure!(
                    file_hash(&mut *file, cancel)? == release.sha256,
                    "SHA-256 của gói PHP không khớp"
                );
                file.seek(io::SeekFrom::Start(0))?;
                return Ok(());
            }
            Err(error) if attempt < config.retries && retryable(&error) => {
                let delay = Duration::from_secs(config.retry_delay_seconds * (1_u64 << attempt));
                progress(&format!(
                    "Tải bị gián đoạn · thử lại sau {} giây",
                    delay.as_secs()
                ));
                let wait = Instant::now();
                while wait.elapsed() < delay && started.elapsed() < deadline {
                    cancel_check(cancel)?;
                    thread::sleep(Duration::from_millis(100));
                }
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("download attempts return a result")
}

fn retryable(error: &anyhow::Error) -> bool {
    error.downcast_ref::<ureq::Error>().is_some_and(|error| {
        matches!(
            error,
            ureq::Error::StatusCode(429 | 500..=599) | ureq::Error::Timeout(_) | ureq::Error::Io(_)
        )
    }) || error.downcast_ref::<io::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::TimedOut
        )
    })
}

fn transfer(
    agent: &ureq::Agent,
    url: &str,
    file: &mut File,
    expected: &mut Option<u64>,
    cancel: &AtomicBool,
    progress: &impl Fn(&str),
) -> Result<()> {
    let mut size = file.metadata()?.len();
    let mut request = agent.get(url).header("Accept-Encoding", "identity");
    if size > 0 {
        request = request.header("Range", format!("bytes={size}-"));
    }
    let mut response = request.call()?;
    let length = response
        .headers()
        .get("Content-Length")
        .and_then(|value| value.to_str().ok())
        .map(str::parse::<u64>)
        .transpose()
        .context("Content-Length PHP không hợp lệ")?;
    match response.status().as_u16() {
        200 => {
            if size > 0 {
                file.set_len(0)?;
                size = 0;
            }
            *expected = length;
        }
        206 => {
            let value = response
                .headers()
                .get("Content-Range")
                .and_then(|value| value.to_str().ok())
                .context("Thiếu Content-Range PHP")?;
            let (range, total) = value
                .strip_prefix("bytes ")
                .and_then(|value| value.split_once('/'))
                .context("Content-Range PHP không hợp lệ")?;
            let (first, last) = range
                .split_once('-')
                .context("Khoảng tải PHP không hợp lệ")?;
            let (first, last, total) = (
                first.parse::<u64>()?,
                last.parse::<u64>()?,
                total.parse::<u64>()?,
            );
            ensure!(
                size > 0
                    && first == size
                    && total > size
                    && last == total - 1
                    && expected.is_none_or(|expected| expected == total)
                    && length.is_none_or(|length| length == total - size),
                "Content-Range PHP không khớp phần đã tải"
            );
            *expected = Some(total);
        }
        status => bail!("Tải PHP HTTP {status}"),
    }
    ensure!(
        expected.is_none_or(|total| total <= DOWNLOAD_LIMIT),
        "Gói PHP vượt giới hạn 128 MiB"
    );
    file.seek(io::SeekFrom::Start(size))?;
    let mut reader = response.body_mut().as_reader();
    let mut buffer = [0; 64 * 1024];
    let mut tick = Instant::now();
    progress("Đang tải gói PHP chính thức");
    loop {
        cancel_check(cancel)?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        ensure!(
            size <= DOWNLOAD_LIMIT && expected.is_none_or(|total| size <= total),
            "Gói PHP vượt dung lượng khai báo"
        );
        file.write_all(&buffer[..read])?;
        if tick.elapsed() >= Duration::from_millis(300) || *expected == Some(size) {
            let message = match *expected {
                Some(total) if total > 0 => format!(
                    "Tải PHP · {:.1} MiB / {:.1} MiB · {}%",
                    size as f64 / 1_048_576.0,
                    total as f64 / 1_048_576.0,
                    100 * size / total
                ),
                _ => format!("Tải PHP · {:.1} MiB", size as f64 / 1_048_576.0),
            };
            progress(&message);
            tick = Instant::now();
        }
    }
    if expected.is_some_and(|total| total != size) {
        return Err(
            io::Error::new(io::ErrorKind::UnexpectedEof, "Tải PHP chưa đủ dung lượng").into(),
        );
    }
    ensure!(size > 0, "Gói PHP rỗng");
    Ok(())
}

const CA_BUNDLE: &str = "https://curl.se/ca/cacert.pem";

/// Mozilla's CA certificates in the form cURL publishes, checked against the
/// hash beside it. The two files change together, so a mismatch is tried again.
pub(super) fn ca_bundle(config: &Config, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(config.timeout_seconds.min(60))))
        .max_redirects(0)
        .user_agent(concat!("deguenv/", env!("CARGO_PKG_VERSION")))
        .tls_config(crate::process::tls())
        .build()
        .new_agent();
    let fetch = |url: &str| -> Result<Vec<u8>> {
        cancel_check(cancel)?;
        Ok(agent
            .get(url)
            .call()?
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_vec()?)
    };
    let mut attempt = 0;
    loop {
        let result = (|| {
            let listed = String::from_utf8(fetch(&format!("{CA_BUNDLE}.sha256"))?)?;
            let bundle = fetch(CA_BUNDLE)?;
            ensure!(
                listed.split_whitespace().next()
                    == Some(&*file_hash(&mut bundle.as_slice(), cancel)?)
                    && bundle
                        .windows(27)
                        .any(|text| text == b"-----BEGIN CERTIFICATE-----"),
                "SHA-256 của bộ CA không khớp"
            );
            Ok(bundle)
        })();
        match result {
            Err(_) if attempt < config.retries.min(2) => attempt += 1,
            result => return result.context("Không tải được bộ CA từ curl.se"),
        }
        thread::sleep(Duration::from_secs(1));
    }
}

pub(super) fn extract(file: &mut File, directory: &Path, cancel: &AtomicBool) -> Result<()> {
    let mut archive = zip::ZipArchive::new(file)?;
    ensure!(archive.len() <= 20_000, "Gói PHP có quá nhiều mục");
    let mut unpacked = 0_u64;
    let mut names = BTreeSet::new();
    for index in 0..archive.len() {
        cancel_check(cancel)?;
        let mut entry = archive.by_index(index)?;
        let is_dir = entry.is_dir();
        let path = safe_relative(entry.name().trim_end_matches('/'))?;
        let key = path.to_string_lossy().replace('\\', "/").to_lowercase();
        ensure!(names.insert(key), "Gói PHP có đường dẫn trùng trên Windows");
        ensure!(
            entry
                .unix_mode()
                .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000 | 0o040000)),
            "Gói PHP chứa link hoặc file đặc biệt"
        );
        let destination = directory.join(path);
        if is_dir {
            fs::create_dir_all(destination)?;
            continue;
        }
        let entry_size = entry.size();
        unpacked = unpacked
            .checked_add(entry_size)
            .context("Kích thước gói PHP vượt giới hạn")?;
        ensure!(unpacked <= EXTRACT_LIMIT, "Gói PHP giải nén vượt 512 MiB");
        fs::create_dir_all(destination.parent().context("Đích ZIP không hợp lệ")?)?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&destination)?;
        let mut buffer = [0; 64 * 1024];
        let mut written = 0;
        loop {
            cancel_check(cancel)?;
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            written += read as u64;
            ensure!(
                written <= entry_size,
                "File trong ZIP vượt dung lượng khai báo"
            );
            output.write_all(&buffer[..read])?;
        }
        ensure!(
            written == entry_size,
            "Kích thước file trong ZIP không khớp"
        );
    }
    ensure!(
        directory.join("php.exe").is_file() && directory.join("ext").is_dir(),
        "Gói ZIP không chứa runtime PHP Windows"
    );
    Ok(())
}
