use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use crate::config::human_size;
use crate::encode::{CREATE_NO_WINDOW, Event, JobError, Stage};
use crate::paths;

enum Archive {
    Zip,
    SevenZip,
}

/// The statuses while getting the engine.
pub const DOWNLOADING: &str = "downloading the video engine · one-time setup";
pub const RETRYING: &str = "the download stopped · trying again";
/// The status after the download, while the engine is unpacked and tried out.
pub const SETTING_UP: &str = "setting up the video engine";

/// Where ffmpeg comes from, tried in order. Only `ffmpeg.exe` is extracted.
const SOURCES: [(&str, Archive); 3] = [
    // Our own minimal build (a few MB), see ffmpeg-slim/build.sh.
    ("https://github.com/brnbtt/comprimo/releases/download/ffmpeg/comprimo-ffmpeg-win64.zip", Archive::Zip),
    // Full builds as fallbacks: ~34 MB and ~200 MB downloads.
    ("https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.7z", Archive::SevenZip),
    ("https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip", Archive::Zip),
];

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
}

pub fn find_local() -> Option<Tools> {
    let exe = paths::ffmpeg_dir().join("ffmpeg.exe");
    exe.is_file().then_some(Tools { ffmpeg: exe })
}

/// Our own copy first, then a suitable ffmpeg already on PATH.
pub fn find() -> Option<Tools> {
    find_local().or_else(|| {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join("ffmpeg.exe"))
            .find(|exe| exe.is_file() && has_x264(exe))
            .map(|ffmpeg| Tools { ffmpeg })
    })
}

fn has_x264(exe: &Path) -> bool {
    Command::new(exe)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"))
        .unwrap_or(false)
}

pub fn ensure(report: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Tools, JobError> {
    match find() {
        Some(t) => Ok(t),
        None => download(report, cancel),
    }
}

pub fn download(report: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Tools, JobError> {
    let dir = paths::ffmpeg_dir();
    fs::create_dir_all(&dir)?;
    let archive_path = dir.join("download.part");
    let target = dir.join("ffmpeg.exe");

    let mut errors = Vec::new();
    let mut offline = true;
    for (url, kind) in &SOURCES {
        report(Event::Status(DOWNLOADING.into()));
        report(Event::Stage { stage: Stage::Preparing, attempt: 0 });
        report(Event::Progress(0.0));
        report(Event::Detail(String::new()));
        let result = download_file(url, &archive_path, PATIENCE, report, cancel).and_then(|_| {
            report(Event::Status(SETTING_UP.into()));
            report(Event::Detail(String::new()));
            let tmp = dir.join("ffmpeg.exe.tmp");
            match kind {
                Archive::Zip => extract_zip(&archive_path, &tmp),
                Archive::SevenZip => extract_7z(&archive_path, &tmp, cancel),
            }?;
            if !has_x264(&tmp) {
                let _ = fs::remove_file(&tmp);
                return Err("the downloaded video engine (ffmpeg) doesn't work on this PC".into());
            }
            fs::rename(&tmp, &target)?;
            Ok(())
        });
        let _ = fs::remove_file(&archive_path);
        match result {
            Ok(()) => return Ok(Tools { ffmpeg: target }),
            Err(JobError::Cancelled) => return Err(JobError::Cancelled),
            // The connection is what's failing, so a bigger download from elsewhere wouldn't help.
            Err(JobError::Stalled(_)) => {
                return Err(JobError::Stalled(
                    "The download of the video engine stopped. Check your internet connection and try again.".into(),
                ));
            }
            Err(JobError::Offline(e)) => errors.push(format!("{url}\n  {e}")),
            Err(JobError::Failed(e)) => {
                offline = false;
                errors.push(format!("{url}\n  {e}"));
            }
        }
    }
    let message = format!(
        "Couldn't download the video engine (ffmpeg). Check your internet connection and try again.\n\n{}",
        errors.join("\n")
    );
    Err(if offline { JobError::Offline(message) } else { JobError::Failed(message) })
}

/// How long nothing at all may arrive before a connection counts as dead, and what happens then.
#[derive(Clone, Copy)]
struct Patience {
    silence: Duration,
    retries: usize,
    pause: Duration,
}

const PATIENCE: Patience = Patience { silence: Duration::from_secs(10), retries: 2, pause: Duration::from_secs(2) };
/// Getting this much further earns a download its retries back.
const HEADWAY: u64 = 64 * 1024;
/// How soon cancelling is noticed.
const TICK: Duration = Duration::from_millis(50);

/// What's on disk so far.
#[derive(Default)]
struct Part {
    done: u64,
    total: Option<u64>,
    /// The server's name for this exact file, so a resumed download can't mix two versions.
    tag: Option<String>,
}

/// Downloads `url`, starting again where it stopped when the connection dies on the way. There is
/// no limit on the total time: however slow, a download that moves is left alone.
fn download_file(
    url: &str,
    dest: &Path,
    patience: Patience,
    report: &mut dyn FnMut(Event),
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let mut file = File::create(dest)?;
    let mut part = Part::default();
    let (mut furthest, mut failures) = (0, 0);
    loop {
        let error = match fetch(url, &mut file, &mut part, patience, report, cancel) {
            Err(JobError::Stalled(e)) => e,
            // It was reachable a moment ago.
            Err(JobError::Offline(e)) if furthest > 0 || failures > 0 => e,
            result => return result,
        };
        if part.done >= furthest + HEADWAY {
            (furthest, failures) = (part.done, 0);
        }
        if failures == patience.retries {
            return Err(JobError::Stalled(error));
        }
        failures += 1;
        report(Event::Status(RETRYING.into()));
        let start = Instant::now();
        while start.elapsed() < patience.pause {
            if cancel.load(Ordering::Relaxed) {
                return Err(JobError::Cancelled);
            }
            std::thread::sleep(TICK);
        }
    }
}

enum Piece {
    /// The server's answer: the file from `from` on.
    Start {
        from: u64,
        total: Option<u64>,
        tag: Option<String>,
    },
    Data(Vec<u8>),
}

/// One connection's worth of the file, added to `part`. The network is read on a thread of its own,
/// so cancelling never has to wait for it.
fn fetch(
    url: &str,
    file: &mut File,
    part: &mut Part,
    patience: Patience,
    report: &mut dyn FnMut(Event),
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let (tx, rx) = mpsc::sync_channel(4);
    let (request, from, tag) = (url.to_string(), part.done, part.tag.clone());
    std::thread::spawn(move || {
        if let Err(e) = receive(&request, from, tag.as_deref(), patience.silence, &tx) {
            let _ = tx.send(Err(e));
        }
    });
    let mut last_report = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(JobError::Cancelled);
        }
        match rx.recv_timeout(TICK) {
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
            Ok(Err(e)) => return Err(e),
            Ok(Ok(Piece::Start { from, total, tag })) => {
                // Resuming, or from the beginning if the server can't or the file changed.
                let from = if from > 0 && total != part.total { None } else { Some(from) };
                *part = Part { done: from.unwrap_or(0), total, tag };
                file.set_len(part.done)?;
                file.seek(SeekFrom::Start(part.done))?;
                if from.is_none() {
                    return Err(JobError::Stalled("the file changed on the server".into()));
                }
            }
            Ok(Ok(Piece::Data(bytes))) => {
                file.write_all(&bytes)?;
                part.done += bytes.len() as u64;
                if last_report.is_none() {
                    report(Event::Status(DOWNLOADING.into()));
                }
                if last_report.is_none_or(|at| part.done >= at + 100_000) {
                    last_report = Some(part.done);
                    match part.total {
                        Some(t) if t > 0 => {
                            report(Event::Progress(part.done as f32 / t as f32));
                            report(Event::Detail(format!("{} / {}", human_size(part.done), human_size(t))));
                        }
                        _ => report(Event::Detail(human_size(part.done))),
                    }
                }
            }
        }
    }
    file.flush()?;
    match part.total {
        Some(t) if part.done < t => Err(JobError::Stalled("the connection closed early".into())),
        _ => Ok(()),
    }
}

/// Asks for the file from `from` on and passes on whatever arrives.
fn receive(
    url: &str,
    from: u64,
    tag: Option<&str>,
    silence: Duration,
    tx: &SyncSender<Result<Piece, JobError>>,
) -> Result<(), JobError> {
    // Every read gets its own time limit, so only silence ends a download.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_resolve(Some(silence))
        .timeout_connect(Some(silence))
        .timeout_per_read(Some(silence))
        .timeout_per_write(Some(silence))
        .build()
        .into();
    let mut request = agent.get(url).header("Accept-Encoding", "identity");
    if from > 0 {
        request = request.header("Range", format!("bytes={from}-"));
        if let Some(tag) = tag {
            request = request.header("If-Range", tag);
        }
    }
    let response = request.call().map_err(|e| match e {
        // Nothing left to resume, or a hiccup while resuming.
        ureq::Error::StatusCode(_) if from > 0 => JobError::Stalled(e.to_string()),
        // Someone answered, so the internet is there.
        ureq::Error::StatusCode(_) => JobError::Failed(e.to_string()),
        ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => JobError::Offline(e.to_string()),
        ureq::Error::Timeout(_) => JobError::Stalled(e.to_string()),
        _ => JobError::Offline(e.to_string()),
    })?;

    let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let tag = header("etag").filter(|t| !t.starts_with("W/"));
    let range = header("content-range").as_deref().and_then(parse_range);
    let start = match range.filter(|_| response.status() == 206) {
        Some((from, total)) => Piece::Start { from, total: Some(total), tag },
        None => Piece::Start { from: 0, total: response.body().content_length(), tag },
    };
    if tx.send(Ok(start)).is_err() {
        return Ok(());
    }
    let mut reader = response.into_body().into_with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| JobError::Stalled(e.to_string()))?;
        // Nobody listening means it was cancelled.
        if n == 0 || tx.send(Ok(Piece::Data(buf[..n].to_vec()))).is_err() {
            return Ok(());
        }
    }
}

/// "bytes 500-999/1000" → where it starts and the size of the whole file.
fn parse_range(header: &str) -> Option<(u64, u64)> {
    let (range, total) = header.strip_prefix("bytes ")?.split_once('/')?;
    Some((range.split_once('-')?.0.parse().ok()?, total.parse().ok()?))
}

fn is_ffmpeg_exe(name: &str) -> bool {
    let name = name.replace('\\', "/").to_ascii_lowercase();
    name == "ffmpeg.exe" || name.ends_with("/ffmpeg.exe")
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), JobError> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(|e| e.to_string())?;
    let index = (0..zip.len())
        .find(|&i| zip.by_index_raw(i).is_ok_and(|e| e.name().is_ok_and(|n| is_ffmpeg_exe(&n))))
        .ok_or("ffmpeg.exe not found in the download")?;
    let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
    std::io::copy(&mut entry, &mut File::create(dest)?)?;
    Ok(())
}

fn extract_7z(archive: &Path, dest: &Path, cancel: &AtomicBool) -> Result<(), JobError> {
    use sevenz_rust2::{ArchiveReader, EntryDecision, Password};
    let mut reader = ArchiveReader::open(archive, Password::empty()).map_err(|e| e.to_string())?;
    let mut found = false;
    let mut io_error = None;
    reader
        .for_each_entries_with_decision(|entry, data| {
            if cancel.load(Ordering::Relaxed) {
                return Ok(EntryDecision::Stop);
            }
            if entry.is_directory() || !is_ffmpeg_exe(entry.name()) {
                return Ok(EntryDecision::Continue);
            }
            match File::create(dest).and_then(|mut f| std::io::copy(data, &mut f)) {
                Ok(_) => found = true,
                Err(e) => io_error = Some(e),
            }
            Ok(EntryDecision::Stop)
        })
        .map_err(|e| e.to_string())?;
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    if let Some(e) = io_error {
        return Err(e.into());
    }
    if !found {
        return Err("ffmpeg.exe not found in the download".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_ffmpeg_exe_only() {
        assert!(is_ffmpeg_exe("ffmpeg.exe"));
        assert!(is_ffmpeg_exe("ffmpeg-8.0-essentials_build/bin/ffmpeg.exe"));
        assert!(!is_ffmpeg_exe("ffmpeg-8.0-essentials_build/bin/ffprobe.exe"));
        assert!(!is_ffmpeg_exe("bin/notffmpeg.exe"));
    }

    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    const QUICK: Patience =
        Patience { silence: Duration::from_millis(1500), retries: 2, pause: Duration::from_millis(20) };

    fn payload() -> Vec<u8> {
        (0..600_000u32).map(|i| (i * 31 / 7) as u8).collect()
    }

    /// A web server for one file. `serve` gets each connection's number, the byte it asked for and the
    /// socket; the returned list is what each connection asked for.
    fn server(serve: impl Fn(usize, u64, &mut TcpStream) + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<u64>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/engine.zip", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (log, serve) = (asked.clone(), Arc::new(serve));
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let (mut stream, log, serve) = (stream.unwrap(), log.clone(), serve.clone());
                std::thread::spawn(move || {
                    let lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                    let from = lines
                        .take_while(|l| !l.is_empty())
                        .filter_map(|l| {
                            l.to_lowercase().strip_prefix("range: bytes=")?.trim_end_matches('-').parse().ok()
                        })
                        .last()
                        .unwrap_or(0);
                    log.lock().unwrap().push(from);
                    serve(i, from, &mut stream);
                });
            }
        });
        (url, asked)
    }

    fn head(from: u64) -> String {
        let total = payload().len() as u64;
        let (status, range) = match from {
            0 => ("200 OK", String::new()),
            _ => ("206 Partial Content", format!("Content-Range: bytes {from}-{}/{total}\r\n", total - 1)),
        };
        format!("HTTP/1.1 {status}\r\nETag: \"v1\"\r\n{range}Content-Length: {}\r\n\r\n", total - from)
    }

    fn hang() {
        std::thread::sleep(Duration::from_secs(20));
    }

    /// Runs a download and returns its result, what arrived and the statuses it reported.
    fn run(name: &str, url: &str, cancel: &AtomicBool) -> (Result<(), JobError>, Vec<u8>, Vec<String>) {
        let dest = std::env::temp_dir().join(format!("comprimo-test-{name}-{}", std::process::id()));
        let mut statuses = Vec::new();
        let mut report = |e: Event| {
            if let Event::Status(s) = e {
                statuses.push(s);
            }
        };
        let result = download_file(url, &dest, QUICK, &mut report, cancel);
        let got = fs::read(&dest).unwrap();
        fs::remove_file(&dest).unwrap();
        (result, got, statuses)
    }

    #[test]
    fn resumes_where_the_connection_died() {
        // First it goes silent, then it's cut off, then it works.
        let (url, asked) = server(|i, from, s| {
            let data = &payload()[from as usize..];
            s.write_all(head(from).as_bytes()).unwrap();
            match i {
                0 => {
                    s.write_all(&data[..200_000]).unwrap();
                    hang();
                }
                1 => s.write_all(&data[..150_000]).unwrap(),
                _ => s.write_all(data).unwrap(),
            }
        });
        let (result, got, statuses) = run("resume", &url, &AtomicBool::new(false));
        assert!(result.is_ok(), "{result:?}");
        assert!(got == payload(), "the pieces don't add up to the file");
        assert_eq!(*asked.lock().unwrap(), [0, 200_000, 350_000]);
        assert_eq!(statuses, [DOWNLOADING, RETRYING, DOWNLOADING, RETRYING, DOWNLOADING]);
    }

    #[test]
    fn starts_over_if_the_server_cannot_resume() {
        let (url, _) = server(|i, _, s| {
            s.write_all(head(0).as_bytes()).unwrap();
            s.write_all(&payload()[..if i == 0 { 200_000 } else { 600_000 }]).unwrap();
        });
        let (result, got, _) = run("restart", &url, &AtomicBool::new(false));
        assert!(result.is_ok(), "{result:?}");
        assert!(got == payload());
    }

    #[test]
    fn slow_but_moving_is_never_cut_off() {
        // Takes over twice the silence limit, with a gap of a quarter of the limit between pieces.
        let (url, asked) = server(|_, from, s| {
            s.write_all(head(from).as_bytes()).unwrap();
            for piece in payload()[from as usize..].chunks(60_000) {
                std::thread::sleep(QUICK.silence / 4);
                s.write_all(piece).unwrap();
            }
        });
        let start = Instant::now();
        let (result, got, statuses) = run("slow", &url, &AtomicBool::new(false));
        assert!(result.is_ok(), "{result:?}");
        assert!(got == payload());
        assert!(start.elapsed() > QUICK.silence * 2);
        assert_eq!((asked.lock().unwrap().len(), statuses), (1, vec![DOWNLOADING.to_string()]));
    }

    #[test]
    fn gives_up_after_two_retries_without_headway() {
        let (url, asked) = server(|i, from, s| {
            s.write_all(head(from).as_bytes()).unwrap();
            if i == 0 {
                s.write_all(&payload()[..200_000]).unwrap();
            }
            hang();
        });
        let start = Instant::now();
        let (result, ..) = run("dead", &url, &AtomicBool::new(false));
        assert!(matches!(result, Err(JobError::Stalled(_))), "{result:?}");
        assert_eq!(*asked.lock().unwrap(), [0, 200_000, 200_000]);
        assert!(start.elapsed() < Duration::from_secs(15), "{:?}", start.elapsed());
    }

    #[test]
    fn cancelling_does_not_wait_for_a_silent_server() {
        let (url, _) = server(|_, from, s| {
            s.write_all(head(from).as_bytes()).unwrap();
            hang();
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let later = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            later.store(true, Ordering::Relaxed);
        });
        let start = Instant::now();
        let (result, ..) = run("cancel", &url, &cancel);
        assert!(matches!(result, Err(JobError::Cancelled)), "{result:?}");
        assert!(start.elapsed() < QUICK.silence, "{:?}", start.elapsed());
    }

    /// Times the download of our slim build: `cargo test --release slim_download -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn slim_download() {
        let dir = std::env::temp_dir().join("comprimo-dl-test");
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("ffmpeg.zip");
        let start = std::time::Instant::now();
        let mut events = 0;
        download_file(SOURCES[0].0, &archive, PATIENCE, &mut |_| events += 1, &AtomicBool::new(false)).unwrap();
        let size = fs::metadata(&archive).unwrap().len();
        println!("downloaded {} in {:.2?} ({events} progress events)", human_size(size), start.elapsed());
        let exe = dir.join("ffmpeg.exe");
        let start = std::time::Instant::now();
        extract_zip(&archive, &exe).unwrap();
        println!("extracted in {:.2?}", start.elapsed());
        let start = std::time::Instant::now();
        assert!(has_x264(&exe));
        println!("checked in {:.2?}", start.elapsed());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Downloads and unpacks the gyan.dev 7z: `cargo test --release seven_zip -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn seven_zip_fallback() {
        let dir = std::env::temp_dir().join("comprimo-7z-test");
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("ffmpeg.7z");
        let cancel = AtomicBool::new(false);
        download_file(SOURCES[1].0, &archive, PATIENCE, &mut |_| {}, &cancel).unwrap();
        let exe = dir.join("ffmpeg.exe");
        let start = std::time::Instant::now();
        extract_7z(&archive, &exe, &cancel).unwrap();
        println!("extracted {} in {:.1?}", human_size(fs::metadata(&exe).unwrap().len()), start.elapsed());
        assert!(has_x264(&exe));
        fs::remove_dir_all(&dir).unwrap();
    }
}
