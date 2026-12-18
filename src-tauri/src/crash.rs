mod driver;
mod fabric;
mod reporting;
mod support;

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex_lite::Regex;
use serde::{Serialize, Serializer};
use sysinfo::System;

use crate::install::GameLayout;
use crate::install::player_mods::player_mods;

pub use driver::GpuDriver;
pub use reporting::{CrashReporter, LaunchContext};
pub use support::{
    CrashReport, Filed, ReportError, ReportProblem, SupportEndpoints, crashed_player_session, file,
};

const CRASH_REPORTS: &str = "crash-reports";
const JVM_REPORT_PREFIX: &str = "hs_err_pid";
const INTERNAL_ERROR: &str = "Internal Error";
const OUT_OF_MEMORY: &str = "Out of Memory Error";
const NO_MEMORY: &str =
    "There is insufficient memory for the Java Runtime Environment to continue.";
// Windows 는 물리 메모리 줄 뒤에 페이지 파일과 이 프로세스의 사용량을 잇고, macOS·Linux 는 물리·swap 을 Memory 한 줄에 적는다
const WINDOWS_MEMORY: [&str; 3] = [
    "TotalPageFile size ",
    "current process WorkingSet ",
    "current process commit charge ",
];
const SHUTDOWN_WATCHDOG: &str = "Client shutdown from";
const THREAD_DUMP: &str = "-- Thread Dump --";
const DESTROY_JAVA_VM: &str = "DestroyJavaVM";
const NON_DAEMON_THREADS: &str = "Non-daemon threads: ";
const CAUSED_BY: &str = "Caused by: ";
const PLAYER_MODS: &str = "Player mods: ";
// 첫 프레임은 예외를 던진 게임이나 모드의 코드를 가리켜야 한다. JDK·loader·Mixin 안의 프레임은 어느 크래시에나 같아 건너뛴다
const LIBRARY_FRAMES: [&str; 8] = [
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "net.fabricmc.loader.",
    "org.spongepowered.",
    "com.llamalad7.mixinextras.",
];
// event 가 요약 줄을 FIELD_LIMIT 에서 자른다. 끝에 붙는 남은 스레드 수와 scrub 이 이름을 <player> 로 늘리는 몫이 들어갈 자리를 남긴다
const THREADS_LIMIT: usize = reporting::FIELD_LIMIT / 2;
// 게임 로그는 몇 시간을 돌면 수십 MB 가 된다. 찾는 오류는 프로세스가 끝나기 직전에 쓴 것이라 끝만 읽는다
const GAME_LOG_TAIL: u64 = 1024 * 1024;

static HIDDEN_CLASS_ADDRESS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/0x[0-9a-fA-F]+").expect("the hidden class pattern is valid"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportKind {
    Minecraft,
    Jvm,
    GameLog,
}

#[derive(Debug, Clone)]
struct Report {
    path: PathBuf,
    kind: ReportKind,
    driver: Option<GpuDriver>,
}

impl Report {
    fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn read(&self) -> Option<String> {
        let read = match self.kind {
            ReportKind::GameLog => tail(&self.path, GAME_LOG_TAIL),
            ReportKind::Minecraft | ReportKind::Jvm => std::fs::read(&self.path),
        };
        match read {
            Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Err(error) => {
                log::warn!(
                    "Could not read the crash report {}: {error}",
                    self.path.display()
                );
                None
            }
        }
    }

    fn with_driver(self) -> Self {
        let driver = self
            .read()
            .and_then(|text| GpuDriver::find(self.kind, &text, cfg!(windows)));
        Self { driver, ..self }
    }

    fn summary(&self) -> Vec<String> {
        self.read()
            .map(|text| summarize(self.kind, &text))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub struct Crash {
    code: Option<i32>,
    report: Option<Report>,
    mods: PathBuf,
    player_mods: Vec<String>,
    // 보내지 못해도 이 크래시를 가리키는 id 다. 나중에 플레이어가 보고하면 같은 id 로 Bugsink 의 이벤트에 닿는다
    event_id: String,
}

impl Crash {
    pub fn detect(
        code: Option<i32>,
        game_directory: &Path,
        game_log: &Path,
        started: SystemTime,
    ) -> Self {
        let report = find_report(game_directory, started)
            .map(Report::with_driver)
            .or_else(|| find_loader_error(game_log, started));
        let mods = GameLayout::new(game_directory.to_path_buf()).mods();
        let player_mods = player_mods(&mods);
        log::warn!(
            "The game crashed with code {}; report: {}; player mods: {}",
            describe_code(code, cfg!(windows)),
            report
                .as_ref()
                .map_or_else(|| "none".into(), |report| report.path.display().to_string()),
            player_mods.len()
        );
        Self {
            code,
            report,
            mods,
            player_mods,
            event_id: hex::encode(rand::random::<[u8; 16]>()),
        }
    }

    pub fn report_path(&self) -> Option<&Path> {
        self.report.as_ref().map(|report| report.path.as_path())
    }

    pub fn driver(&self) -> Option<GpuDriver> {
        self.report.as_ref().and_then(|report| report.driver)
    }

    pub fn mods_directory(&self) -> &Path {
        &self.mods
    }

    pub fn player_mods(&self) -> &[String] {
        &self.player_mods
    }

    // 지금 판과 맞지 않는 모드를 플레이어가 직접 넣어 꺼진 크래시가 가장 많다. 보고에서 그것을 가를 수 있게 이름을 싣는다
    fn player_mods_line(&self) -> Option<String> {
        (!self.player_mods.is_empty())
            .then(|| format!("{PLAYER_MODS}{}", self.player_mods.join(", ")))
    }

    pub fn details(&self, launcher_version: &str) -> String {
        let mut lines = vec![
            format!("런처: {launcher_version}"),
            format!("OS: {}", operating_system()),
            format!("종료 코드: {}", describe_code(self.code, cfg!(windows))),
        ];
        if !self.player_mods.is_empty() {
            lines.push(format!("직접 넣은 모드: {}", self.player_mods.join(", ")));
        }
        if let Some(report) = &self.report {
            lines.push(format!("보고서: {}", report.file_name()));
            let summary = report.summary();
            if !summary.is_empty() {
                lines.push(String::new());
                lines.extend(summary);
            }
        }
        redact_home(&lines.join("\n"), dirs::home_dir().as_deref())
    }
}

impl Serialize for Crash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct View<'a> {
            code: Option<i32>,
            hex: Option<String>,
            report: Option<String>,
            driver: Option<GpuDriver>,
            player_mods: &'a [String],
        }
        View {
            code: self.code,
            hex: self.code.filter(|_| cfg!(windows)).map(hex),
            report: self.report.as_ref().map(Report::file_name),
            driver: self.driver(),
            player_mods: &self.player_mods,
        }
        .serialize(serializer)
    }
}

// Windows 의 종료 코드는 NTSTATUS 라 음수로 읽힌다. 0xC0000005 처럼 써야 검색으로 원인에 닿는다
fn hex(code: i32) -> String {
    format!("0x{code:08X}")
}

fn describe_code(code: Option<i32>, windows: bool) -> String {
    match code {
        None => "알 수 없음".into(),
        Some(code) if windows => format!("{code} ({})", hex(code)),
        Some(code) => code.to_string(),
    }
}

// crash-reports 는 게임이 --gameDir 에, hs_err 는 JVM 이 작업 디렉터리에 쓴다. launcher 는 둘을 같은 게임 폴더로 준다
fn find_report(game_directory: &Path, since: SystemTime) -> Option<Report> {
    let minecraft = files(&game_directory.join(CRASH_REPORTS))
        .filter(|path| path.extension().is_some_and(|extension| extension == "txt"))
        .map(|path| (path, ReportKind::Minecraft));
    let jvm = files(game_directory)
        .filter(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy())
                .is_some_and(|name| name.starts_with(JVM_REPORT_PREFIX) && name.ends_with(".log"))
        })
        .map(|path| (path, ReportKind::Jvm));
    minecraft
        .chain(jvm)
        .filter_map(|(path, kind)| {
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            (modified >= since).then_some((
                modified,
                Report {
                    path,
                    kind,
                    driver: None,
                },
            ))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, report)| report)
}

// 모드가 시작 단계에서 실패하면 loader 는 crash report 를 쓰지 않고 게임 로그에만 남긴다
fn find_loader_error(game_log: &Path, since: SystemTime) -> Option<Report> {
    let modified = std::fs::metadata(game_log).ok()?.modified().ok()?;
    if modified < since {
        return None;
    }
    let report = Report {
        path: game_log.to_path_buf(),
        kind: ReportKind::GameLog,
        driver: None,
    };
    fabric::LoaderError::find(&report.read()?)?;
    Some(report)
}

fn tail(path: &Path, bytes: u64) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(bytes)))?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    Ok(contents)
}

fn files(directory: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
}

fn summarize(kind: ReportKind, text: &str) -> Vec<String> {
    match kind {
        ReportKind::Minecraft => minecraft_summary(text),
        ReportKind::Jvm => jvm_summary(text),
        ReportKind::GameLog => fabric::LoaderError::find(text)
            .map(|error| error.summary())
            .unwrap_or_default(),
    }
}

fn minecraft_summary(text: &str) -> Vec<String> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .skip_while(|line| !line.starts_with("Description:"));
    let Some(description) = lines.next() else {
        return Vec::new();
    };
    let exception = lines.find(|line| !line.is_empty());
    let stack = minecraft_stack(text);
    let culprit = stack.as_deref().and_then(|stack| {
        let innermost = stack
            .iter()
            .rev()
            .find_map(|line| line.strip_prefix(CAUSED_BY))
            .or_else(|| stack.first().copied())?;
        fabric::culprit(innermost, &stack.join("\n"))
    });
    let frame = stack.as_deref().and_then(first_game_frame);
    let threads = description
        .strip_prefix("Description: ")
        .is_some_and(|description| description.starts_with(SHUTDOWN_WATCHDOG))
        .then(|| non_daemon_threads(text))
        .flatten();
    std::iter::once(description)
        .chain(exception)
        .map(str::to_string)
        .chain(culprit.map(|id| format!("mod: {id}")))
        .chain(frame.map(|frame| format!("First frame: {frame}")))
        .chain(threads)
        .collect()
}

// 설명 다음의 예외 줄부터 빈 줄 앞까지가 Minecraft 가 쓴 스택이다. 들여쓰기는 남긴다. culprit 이 그것으로 원인 줄과 프레임을 가른다
fn minecraft_stack(text: &str) -> Option<Vec<&str>> {
    let mut lines = text
        .lines()
        .map(str::trim_end)
        .skip_while(|line| !line.trim_start().starts_with("Description:"))
        .skip(1)
        .skip_while(|line| line.is_empty());
    let first = lines.next()?;
    Some(
        std::iter::once(first)
            .chain(lines.take_while(|line| !line.is_empty()))
            .collect(),
    )
}

fn first_game_frame(stack: &[&str]) -> Option<String> {
    stack
        .iter()
        .map(|line| line.trim())
        .filter_map(|line| line.strip_prefix("at "))
        .map(|frame| {
            let frame = without_loader(frame);
            match frame.find(')') {
                Some(end) => frame[..=end].to_string(),
                None => frame,
            }
        })
        .find(|frame| {
            !LIBRARY_FRAMES
                .iter()
                .any(|prefix| frame.starts_with(prefix))
        })
}

struct DumpedThread<'a> {
    name: &'a str,
    daemon: bool,
    state: &'a str,
    top_frame: Option<String>,
}

// 종료 watchdog 은 JVM 이 내려가지 않아 쓴 보고서다. JVM 을 붙잡는 것은 daemon 이 아닌 살아 있는 스레드이고, main 이 끝나면
// 생기는 DestroyJavaVM 은 그것들을 기다리는 쪽이라 뺀다
fn non_daemon_threads(text: &str) -> Option<String> {
    let threads = dumped_threads(text);
    if threads.is_empty() {
        return None;
    }
    let holding: Vec<String> = threads
        .iter()
        .filter(|thread| !thread.daemon && thread.name != DESTROY_JAVA_VM)
        .map(|thread| match &thread.top_frame {
            Some(frame) => format!("\"{}\" {} at {frame}", thread.name, thread.state),
            None => format!("\"{}\" {}", thread.name, thread.state),
        })
        .collect();
    if holding.is_empty() {
        return Some(format!("{NON_DAEMON_THREADS}none"));
    }
    let mut line = NON_DAEMON_THREADS.to_string();
    let mut shown = 0;
    for thread in &holding {
        let separator = if shown == 0 { "" } else { "; " };
        if line.len() + separator.len() + thread.len() > THREADS_LIMIT {
            break;
        }
        line.push_str(separator);
        line.push_str(thread);
        shown += 1;
    }
    if shown < holding.len() {
        line.push_str(&format!(" (+{} more)", holding.len() - shown));
    }
    Some(line)
}

// 26.3 의 ServerWatchdog 은 ThreadInfo.toString() 을 이어 붙인다. 첫 스레드만 Threads: 뒤에서 시작하고, 프레임은 머리줄 바로 아래다
fn dumped_threads(text: &str) -> Vec<DumpedThread<'_>> {
    let header = Regex::new(r#"^(?:Threads: )?"(.*)"( daemon)? prio=\d+ Id=\d+ ([A-Z_]+)"#)
        .expect("the thread header pattern is valid");
    let mut lines = text
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != THREAD_DUMP)
        .skip(1)
        .take_while(|line| !(line.starts_with("-- ") && line.ends_with(" --")))
        .peekable();
    let mut threads = Vec::new();
    while let Some(line) = lines.next() {
        let Some(captures) = header.captures(line) else {
            continue;
        };
        let (Some(name), Some(state)) = (captures.get(1), captures.get(3)) else {
            continue;
        };
        threads.push(DumpedThread {
            name: name.as_str(),
            daemon: captures.get(2).is_some(),
            state: state.as_str(),
            top_frame: lines
                .peek()
                .and_then(|next| next.strip_prefix("at "))
                .map(without_loader),
        });
    }
    threads
}

// 프레임 앞의 loader·module 이름은 java.base@25.0.5.1/ 처럼 판을 달고 와서, scrub 이 그 판을 IP 로 읽어 <ip> 로 바꾼다.
// hidden class 이름의 /0x... 를 먼저 떼야 마지막 / 가 loader 경계다
fn without_loader(frame: &str) -> String {
    let frame = without_hidden_address(frame);
    let method = frame.find('(').map_or(&*frame, |end| &frame[..end]);
    let start = method.rfind('/').map_or(0, |slash| slash + 1);
    frame[start..].to_string()
}

// 람다·hidden class 이름에 붙은 주소는 크래시마다 바뀐다
fn without_hidden_address(text: &str) -> Cow<'_, str> {
    HIDDEN_CLASS_ADDRESS.replace_all(text, "")
}

fn jvm_summary(text: &str) -> Vec<String> {
    let comments = jvm_comments(text);
    let error = comments.iter().copied().find(|line| {
        line.starts_with("EXCEPTION_")
            || line.starts_with("SIG")
            || line.starts_with(INTERNAL_ERROR)
            || line.starts_with(OUT_OF_MEMORY)
    });
    let detail = error.and_then(|error| jvm_error_detail(&comments, error));
    let memory = error
        .filter(|error| error.starts_with(OUT_OF_MEMORY))
        .map(|_| system_memory(text))
        .unwrap_or_default();
    let frame = comments
        .iter()
        .position(|line| *line == "Problematic frame:")
        .and_then(|index| comments.get(index + 1))
        .copied()
        .filter(|line| !line.is_empty());
    error
        .into_iter()
        .chain(detail)
        .chain(frame)
        .map(str::to_string)
        .chain(first_java_method(text).map(|method| format!("Java frame: {method}")))
        .chain(memory.into_iter().map(str::to_string))
        .collect()
}

fn system_memory(text: &str) -> Vec<&str> {
    let mut lines = text
        .lines()
        .map(str::trim_end)
        .skip_while(|line| !(line.starts_with("Memory: ") && line.contains(" page, ")));
    let Some(memory) = lines.next() else {
        return Vec::new();
    };
    std::iter::once(memory)
        .chain(
            lines.take_while(|line| WINDOWS_MEMORY.iter().any(|prefix| line.starts_with(prefix))),
        )
        .collect()
}

fn jvm_comments(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix('#'))
        .map(str::trim)
        .collect()
}

// 메모리를 얻지 못한 JVM 은 무엇을 얻지 못했는지를 머리말 둘째 줄에, 내부 오류는 무엇이 깨졌는지를 오류 줄 다음 줄에 적는다
fn jvm_error_detail<'a>(comments: &[&'a str], error: &str) -> Option<&'a str> {
    let before = if error.starts_with(OUT_OF_MEMORY) {
        NO_MEMORY
    } else if error.starts_with(INTERNAL_ERROR) {
        error
    } else {
        return None;
    };
    comments
        .iter()
        .skip_while(|line| **line != before)
        .nth(1)
        .copied()
        .filter(|line| !line.is_empty() && !line.starts_with("Possible reasons:"))
}

// 첫 Java 프레임의 메서드 이름만 싣는다
fn first_java_method(text: &str) -> Option<String> {
    let method = text
        .lines()
        .skip_while(|line| !line.starts_with("Java frames:"))
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .filter(|line| line.starts_with("J ") || line.starts_with("j "))
        .find_map(|line| line.split_whitespace().find(|word| word.contains('(')))
        .and_then(|word| word.split_once('('))
        .map(|(method, _)| method)?;
    Some(without_hidden_address(method).into_owned())
}

// 같은 원인의 크래시를 한 묶음으로 센다. 주소·pid·메시지처럼 크래시마다 바뀌는 것은 넣지 않는다
fn fingerprint(kind: ReportKind, text: &str) -> Option<Vec<String>> {
    match kind {
        ReportKind::Minecraft => minecraft_fingerprint(text),
        ReportKind::Jvm => jvm_fingerprint(text),
        ReportKind::GameLog => fabric::LoaderError::find(text).map(|error| error.fingerprint()),
    }
}

fn minecraft_fingerprint(text: &str) -> Option<Vec<String>> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .skip_while(|line| !line.starts_with("Description:"))
        .skip(1)
        .skip_while(|line| line.is_empty());
    let exception = lines.next()?;
    let class = exception.split(':').next().unwrap_or(exception).trim();
    if class.is_empty() || class.contains(char::is_whitespace) {
        return None;
    }
    // 뒤에 붙는 ~[client-intermediary.jar:?] 같은 jar 이름은 판마다 바뀌어, 두면 같은 크래시가 판마다 따로 묶인다
    let frame = lines
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix("at "))
        .map(|frame| frame.find(')').map_or(frame, |end| &frame[..=end]));
    Some(
        std::iter::once(class)
            .chain(frame)
            .map(str::to_string)
            .collect(),
    )
}

fn jvm_fingerprint(text: &str) -> Option<Vec<String>> {
    problematic_module(text).or_else(|| jvm_error_fingerprint(text))
}

fn problematic_module(text: &str) -> Option<Vec<String>> {
    problematic_frame_module(text).map(|module| vec![module.to_string()])
}

fn problematic_frame_module(text: &str) -> Option<&str> {
    let frame = text
        .lines()
        .filter_map(|line| line.strip_prefix('#'))
        .map(str::trim)
        .skip_while(|line| *line != "Problematic frame:")
        .nth(1)?;
    let module = frame.split_once('[')?.1.split_once(']')?.0;
    let (name, offset) = module.split_once('+')?;
    (!name.is_empty() && !name.starts_with("0x") && offset.starts_with("0x")).then_some(module)
}

// 문제 프레임이 없는 메모리 부족·내부 오류는 종류와 HotSpot 소스 파일로 묶는다. 줄 번호는 JDK 판마다, 바이트 수와 pid 는
// 크래시마다 바뀌어 넣지 않는다
fn jvm_error_fingerprint(text: &str) -> Option<Vec<String>> {
    let comments = jvm_comments(text);
    let error = comments
        .iter()
        .copied()
        .find(|line| line.starts_with(INTERNAL_ERROR) || line.starts_with(OUT_OF_MEMORY))?;
    let kind = if error.starts_with(OUT_OF_MEMORY) {
        OUT_OF_MEMORY
    } else {
        INTERNAL_ERROR
    };
    let location = error[kind.len()..]
        .trim_start()
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .map(|(location, _)| {
            location
                .rsplit_once(':')
                .filter(|(_, line)| line.bytes().all(|byte| byte.is_ascii_digit()))
                .map_or(location, |(file, _)| file)
        });
    let allocation = (kind == OUT_OF_MEMORY)
        .then(|| jvm_error_detail(&comments, error))
        .flatten()
        .map(native_allocation)
        .unwrap_or_default();
    Some(
        std::iter::once(kind)
            .chain(location)
            .chain(allocation)
            .map(str::to_string)
            .collect(),
    )
}

// JDK 25 는 "... 268435456 bytes. Error detail: G1 virtual space", 그 앞의 판은 "... bytes for G1 virtual space" 로 적는다
fn native_allocation(detail: &str) -> Vec<&str> {
    let Some(rest) = detail.strip_prefix("Native memory allocation ") else {
        return vec![detail];
    };
    let call = rest
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .map(|(call, _)| call);
    // 이유에 주소나 크기를 싣는 자리가 있어 숫자로 시작하는 첫 낱말 앞까지만 쓴다. G1 처럼 숫자가 든 이름은 남긴다
    let reason = rest
        .split_once("Error detail: ")
        .or_else(|| rest.split_once(" bytes for "))
        .map(|(_, reason)| {
            let end = reason
                .char_indices()
                .find(|&(at, c)| c.is_ascii_digit() && (at == 0 || reason[..at].ends_with(' ')))
                .map_or(reason.len(), |(at, _)| at);
            reason[..end].trim_end()
        })
        .filter(|reason| !reason.is_empty());
    call.into_iter().chain(reason).collect()
}

fn operating_system() -> String {
    let name = System::long_os_version().unwrap_or_else(|_| std::env::consts::OS.to_string());
    match System::kernel_version() {
        Ok(kernel) => format!("{name} ({kernel}, {})", std::env::consts::ARCH),
        Err(_) => format!("{name} ({})", std::env::consts::ARCH),
    }
}

// 예외 메시지에 든 경로가 홈 디렉터리째 나오면 Windows 계정 이름이 함께 붙여 넣어진다
fn redact_home(text: &str, home: Option<&Path>) -> String {
    let Some(home) = home.map(|home| home.to_string_lossy().into_owned()) else {
        return text.to_string();
    };
    text.replace(&home, "~")
        .replace(&home.replace('\\', "/"), "~")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn write_at(path: &Path, modified: SystemTime) {
        write_with(path, "", modified);
    }

    fn write_with(path: &Path, contents: &str, modified: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    #[test]
    fn picks_the_newest_report_written_after_the_game_started() {
        let game = tempfile::tempdir().unwrap();
        let started = SystemTime::now() - Duration::from_secs(600);
        let reports = game.path().join(CRASH_REPORTS);
        write_at(
            &reports.join("crash-old-client.txt"),
            started - Duration::from_secs(60),
        );
        write_at(
            &game.path().join("hs_err_pid1.log"),
            started - Duration::from_secs(30),
        );
        assert!(find_report(game.path(), started).is_none());

        write_at(
            &reports.join("crash-new-client.txt"),
            started + Duration::from_secs(10),
        );
        write_at(
            &game.path().join("hs_err_pid2.log"),
            started + Duration::from_secs(20),
        );
        write_at(
            &reports.join("crash-new-client.log"),
            started + Duration::from_secs(30),
        );
        let report = find_report(game.path(), started).unwrap();
        assert_eq!(report.file_name(), "hs_err_pid2.log");
        assert_eq!(report.kind, ReportKind::Jvm);
    }

    #[test]
    fn falls_back_to_the_game_log_when_a_mod_crashed_on_startup() {
        let game = tempfile::tempdir().unwrap();
        let started = SystemTime::now() - Duration::from_secs(600);
        let log = game.path().join("logs").join("launcher-game.log");
        let startup_crash = include_str!("crash/fabric/startup-crash.xml");
        write_with(&log, startup_crash, started - Duration::from_secs(60));
        assert!(
            Crash::detect(Some(1), game.path(), &log, started)
                .report
                .is_none()
        );

        write_with(&log, startup_crash, started + Duration::from_secs(5));
        let crash = Crash::detect(Some(1), game.path(), &log, started);
        assert_eq!(
            serde_json::to_value(&crash).unwrap()["report"],
            "launcher-game.log"
        );
        let details = crash.details("0.1.14");
        assert!(
            details.contains("from mod qa_failmod\nmod: qa_failmod"),
            "{details}"
        );
        assert!(!details.contains("secret chat"), "{details}");

        write_at(
            &game.path().join(CRASH_REPORTS).join("crash-client.txt"),
            started + Duration::from_secs(1),
        );
        assert_eq!(
            Crash::detect(Some(1), game.path(), &log, started)
                .report
                .unwrap()
                .kind,
            ReportKind::Minecraft
        );
    }

    #[test]
    fn tells_the_screen_which_graphics_driver_the_game_crashed_in() {
        let game = tempfile::tempdir().unwrap();
        let started = SystemTime::now() - Duration::from_secs(600);
        let log = game.path().join("logs").join("launcher-game.log");
        let hs_err = game.path().join("hs_err_pid1.log");
        write_with(
            &hs_err,
            "# Problematic frame:\n# C  [igxelpicd64.dll+0x1b6d01]\n#\n",
            started + Duration::from_secs(5),
        );
        let crash = Crash::detect(Some(-1_073_741_819), game.path(), &log, started);
        assert_eq!(crash.driver(), Some(GpuDriver::Intel));
        assert_eq!(serde_json::to_value(&crash).unwrap()["driver"], "INTEL");

        write_with(
            &hs_err,
            "# Problematic frame:\n# C  [freetype.dll+0x1dd4]\n#\n",
            started + Duration::from_secs(5),
        );
        let crash = Crash::detect(Some(-1_073_741_819), game.path(), &log, started);
        assert!(serde_json::to_value(&crash).unwrap()["driver"].is_null());
    }

    #[test]
    fn summarizes_a_minecraft_crash_report_by_its_description_and_first_exception() {
        let report = "---- Minecraft Crash Report ----\n// Who set us up the TNT?\n\nTime: 2026-11-20 21:13:05\nDescription: Rendering overlay\n\njava.lang.IllegalStateException: Atlas is too big\n\tat knot//net.minecraft.client.Foo.bar(Foo.java:1)\n\nCaused by: java.lang.RuntimeException: inner\n";
        assert_eq!(
            summarize(ReportKind::Minecraft, report),
            [
                "Description: Rendering overlay",
                "java.lang.IllegalStateException: Atlas is too big",
                "First frame: net.minecraft.client.Foo.bar(Foo.java:1)",
            ]
        );
        assert!(summarize(ReportKind::Minecraft, "no description here").is_empty());
    }

    const MIXIN_REPORT: &str = "---- Minecraft Crash Report ----
// Uh... Did I do that?

Time: 2026-12-17 20:41:13
Description: Initializing game

java.lang.RuntimeException: Mixin transformation of net.minecraft.class_437 failed
\tat knot//net.fabricmc.loader.impl.launch.knot.KnotClassDelegate.getPostMixinClassByteArray(KnotClassDelegate.java:427) ~[fabric-loader-0.18.4.jar:?]
\tat java.base/java.lang.ClassLoader.loadClass(ClassLoader.java:526) ~[?:?]
\tat knot//net.minecraft.class_310.<init>(class_310.java:512) ~[client-intermediary.jar:?]
\tat knot//net.minecraft.client.main.Main.main(Main.java:230) ~[client-intermediary.jar:?]
Caused by: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered
\tat knot//org.spongepowered.asm.mixin.transformer.MixinProcessor.applyMixins(MixinProcessor.java:392) ~[sponge-mixin-0.17.0.jar:?]
\t... 4 more
Caused by: org.spongepowered.asm.mixin.injection.throwables.InvalidInjectionException: Critical injection failure: @Inject annotation on onInit could not find any targets matching 'method_25426' in net/minecraft/class_437. [PREINJECT Applicator Phase -> mousetweaks.mixins.json:MixinScreen from mod mousetweaks -> Prepare Injections -> handler$zza000$mousetweaks$onInit -> Parse]
\tat knot//org.spongepowered.asm.mixin.injection.struct.InjectionInfo.validateTargets(InjectionInfo.java:656) ~[sponge-mixin-0.17.0.jar:?]
\t... 6 more


A detailed walkthrough of the error, its code path and all known details is as follows:
---------------------------------------------------------------------------------------

-- Head --
Thread: Render thread
Stacktrace:
\tat knot//net.fabricmc.loader.impl.launch.knot.KnotClassDelegate.getPostMixinClassByteArray(KnotClassDelegate.java:427)

-- System Details --
Details:
\tFabric Mods:
\t\tmousetweaks: Mouse Tweaks 2.26
\tMinecraft Version: 26.4
";

    #[test]
    fn names_the_mod_and_the_first_game_frame_of_a_minecraft_crash() {
        assert_eq!(
            summarize(ReportKind::Minecraft, MIXIN_REPORT),
            [
                "Description: Initializing game",
                "java.lang.RuntimeException: Mixin transformation of net.minecraft.class_437 failed",
                "mod: mousetweaks",
                "First frame: net.minecraft.class_310.<init>(class_310.java:512)",
            ]
        );

        let thrown_by_a_mod = "Description: Rendering screen\n\njava.lang.NoSuchMethodError: 'net.minecraft.class_2561 net.minecraft.class_2561.method_43470(java.lang.String)'\n\tat java.base/java.util.Objects.requireNonNull(Objects.java:259) ~[?:?]\n\tat knot//com.github.quiltservertools.ledger.client.LedgerScreen.render$lambda$0(LedgerScreen.kt:42) ~[ledger-1.3.9.jar:?]\n\tat knot//net.minecraft.class_437.method_25394(class_437.java:120) ~[client-intermediary.jar:?]\n\nA detailed walkthrough of the error\n";
        assert_eq!(
            summarize(ReportKind::Minecraft, thrown_by_a_mod)[2..],
            [
                "First frame: com.github.quiltservertools.ledger.client.LedgerScreen.render$lambda$0(LedgerScreen.kt:42)"
            ]
        );

        let thrown_in_a_cause = "Description: Ticking screen\n\njava.lang.RuntimeException: wrapped\n\tat java.base/java.util.concurrent.CompletableFuture.join(CompletableFuture.java:2117) ~[?:?]\nCaused by: java.lang.NullPointerException: zoom is null\n\tat knot//dev.isxander.zoomify.Zoomify.tick(Zoomify.kt:88) ~[zoomify-2.14.jar:?]\n";
        assert_eq!(
            summarize(ReportKind::Minecraft, thrown_in_a_cause)[2..],
            ["First frame: dev.isxander.zoomify.Zoomify.tick(Zoomify.kt:88)"]
        );

        let provided_by = MIXIN_REPORT.replace(" from mod mousetweaks", "").replace(
            "Mixin transformation of net.minecraft.class_437 failed",
            "Could not execute entrypoint stage 'client' due to errors, provided by 'zoomify' at 'dev.isxander.zoomify.Zoomify'!",
        );
        assert_eq!(
            summarize(ReportKind::Minecraft, &provided_by)[2],
            "mod: zoomify"
        );
    }

    #[test]
    fn tells_the_screen_and_the_reports_which_jars_the_player_put_in_the_mods_folder() {
        let game = tempfile::tempdir().unwrap();
        let started = SystemTime::now() - Duration::from_secs(600);
        let log = game.path().join("logs").join("launcher-game.log");
        let mods = game.path().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join(".hyperfarm-installed.json"), r#"["sodium.jar"]"#).unwrap();
        for jar in ["sodium.jar", "zoomify.jar", "mousetweaks.jar"] {
            std::fs::write(mods.join(jar), "jar").unwrap();
        }

        let crash = Crash::detect(Some(1), game.path(), &log, started);
        assert_eq!(crash.player_mods(), ["mousetweaks.jar", "zoomify.jar"]);
        assert_eq!(crash.mods_directory(), mods);
        assert_eq!(
            serde_json::to_value(&crash).unwrap()["playerMods"],
            serde_json::json!(["mousetweaks.jar", "zoomify.jar"])
        );
        let details = crash.details("0.1.24");
        assert!(
            details.contains("직접 넣은 모드: mousetweaks.jar, zoomify.jar"),
            "{details}"
        );

        std::fs::remove_file(mods.join(".hyperfarm-installed.json")).unwrap();
        let crash = Crash::detect(Some(1), game.path(), &log, started);
        assert!(crash.player_mods().is_empty());
        assert_eq!(
            serde_json::to_value(&crash).unwrap()["playerMods"],
            serde_json::json!([])
        );
        assert!(!crash.details("0.1.24").contains("직접 넣은 모드"));
    }

    #[test]
    fn summarizes_a_jvm_fatal_error_log_by_its_exception_and_problematic_frame() {
        let report = "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb1a2b3c4d, pid=18244, tid=9876\n#\n# JRE version: OpenJDK Runtime Environment (25.0.1+8)\n# Problematic frame:\n# C  [atio6axx.dll+0x1a2b3c]\n#\n";
        assert_eq!(
            summarize(ReportKind::Jvm, report),
            [
                "EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb1a2b3c4d, pid=18244, tid=9876",
                "C  [atio6axx.dll+0x1a2b3c]",
            ]
        );
    }

    #[test]
    fn groups_a_minecraft_crash_by_its_exception_class_and_first_frame() {
        let report = "Description: Rendering overlay\n\njava.lang.IllegalStateException: Atlas 4096x8192 is too big\n\tat knot//net.minecraft.client.Foo.bar(Foo.java:12) ~[client-intermediary-26.3.jar:?]\n\tat knot//net.minecraft.client.Main.main(Main.java:3)\n";
        assert_eq!(
            fingerprint(ReportKind::Minecraft, report).unwrap(),
            [
                "java.lang.IllegalStateException",
                "knot//net.minecraft.client.Foo.bar(Foo.java:12)",
            ]
        );
        let bare = "Description: Ticking entity\n\njava.lang.NullPointerException\n\n-- Head --\n\tat a.B.c(B.java:1)\n";
        assert_eq!(
            fingerprint(ReportKind::Minecraft, bare).unwrap(),
            ["java.lang.NullPointerException"]
        );
        assert!(fingerprint(ReportKind::Minecraft, "no description here").is_none());
    }

    #[test]
    fn groups_a_jvm_fatal_error_by_the_module_and_offset_of_its_problematic_frame() {
        let report = "#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb1a2b3c4d, pid=18244, tid=9876\n# Problematic frame:\n# C  [atio6axx.dll+0x1512fe5]\n#\n";
        assert_eq!(
            fingerprint(ReportKind::Jvm, report).unwrap(),
            ["atio6axx.dll+0x1512fe5"]
        );
        let compiled = "# Problematic frame:\n# J 4567 c2 net.minecraft.Foo.bar(I)V (120 bytes) @ 0x000001f2a3b4c5d6 [0x000001f2a3b4c400+0x00000000000001d6]\n";
        assert!(fingerprint(ReportKind::Jvm, compiled).is_none());
    }

    const OUT_OF_MEMORY_REPORT: &str = "#
# There is insufficient memory for the Java Runtime Environment to continue.
# Native memory allocation (mmap) failed to map 268435456 bytes. Error detail: G1 virtual space
# Possible reasons:
#   The system is out of physical RAM or swap space
#   This process is running with CompressedOops enabled, and the Java Heap may be blocking the growth of the native heap
# Possible solutions:
#   Reduce memory load on the system
#   Increase physical memory or swap space
#   Check if swap backing store is full
#   Decrease Java heap size (-Xmx/-Xms)
#   Decrease number of Java threads
#   Decrease Java thread stack sizes (-Xss)
#   Set larger code cache with -XX:ReservedCodeCacheSize=
# This output file may be truncated or incomplete.
#
#  Out of Memory Error (os_windows.cpp:3551), pid=18244, tid=9876
#
# JRE version:  (25.0.5.1+2) (build )
# Java VM: OpenJDK 64-Bit Server VM Microsoft-16059589 (25.0.5.1+2-LTS, mixed mode, tiered, compressed oops, compressed class ptrs, g1 gc, windows-amd64)
# No core dump will be written. Minidumps are not enabled by default on client versions of Windows
#

---------------  S U M M A R Y ------------

Command Line: -Xms2048M -Xmx4096M -XX:+UseZGC net.fabricmc.loader.impl.launch.knot.KnotClient

---------------  S Y S T E M  ---------------

OS:
 Windows 11 , 64 bit Build 26100 (10.0.26100.7171)
OS uptime: 0 days 3:12 hours

CPU: total 12 (initial active 12) (6 cores per cpu, 2 threads per core) family 25 model 33 stepping 0
Processor Information for the first 12 processors :
  Max Mhz: 3701, Current Mhz: 3701, Mhz Limit: 3701

Memory: 4k page, system-wide physical 8072M (412M free)
TotalPageFile size 12000M (AvailPageFile size 50M)
current process WorkingSet (physical memory assigned to process): 3120M, peak: 3300M
current process commit charge (\"private bytes\"): 5400M, peak: 5600M

vm_info: OpenJDK 64-Bit Server VM (25.0.5.1+2-LTS) for windows-amd64 JRE (25.0.5.1+2-LTS)
";

    const INTERNAL_ERROR_REPORT: &str = "#
# A fatal error has been detected by the Java Runtime Environment:
#
#  Internal Error (codeCache.cpp:651), pid=18244, tid=9876
#  guarantee(cb != nullptr && cb->is_nmethod()) failed: not an nmethod
#
# JRE version: OpenJDK Runtime Environment Microsoft-16059589 (25.0.5.1+2) (build 25.0.5.1+2-LTS)
# Java VM: OpenJDK 64-Bit Server VM Microsoft-16059589 (25.0.5.1+2-LTS, mixed mode, tiered, compact obj headers, z gc, windows-amd64)
# No core dump will be written. Minidumps are not enabled by default on client versions of Windows
#

---------------  S Y S T E M  ---------------

Memory: 4k page, system-wide physical 32684M (18021M free)
TotalPageFile size 37548M (AvailPageFile size 20112M)
";

    const FREETYPE_REPORT: &str = "#
# A fatal error has been detected by the Java Runtime Environment:
#
#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb1a2b1dd4, pid=18244, tid=9876
#
# Problematic frame:
# C  [freetype.dll+0x1dd4]
#

---------------  T H R E A D  ---------------

Native frames: (J=compiled Java code, j=interpreted, Vv=VM code, C=native code)
C  [freetype.dll+0x1dd4]
J 262777 c2 net.minecraft.client.gui.font.FontManager.lambda$finalizeProviderLoading$0(Ljava/util/List;I)V (56 bytes) @ 0x000001f2a3b6a01c [0x000001f2a3b69dc0+0x000000000000025c]

Java frames: (J=compiled Java code, j=interpreted, Vv=VM code)
v  ~RuntimeStub::nep_invoker_blob 0x000001f2a351c00c
J 18747 c2 com.mojang.blaze3d.font.TrueTypeGlyphProvider.getGlyph(I)Lcom/mojang/blaze3d/font/UnbakedGlyph; (27 bytes) @ 0x000001f2a3901730 [0x000001f2a3901500+0x0000000000000230]
j  net.minecraft.client.gui.font.FontManager.finalizeProviderLoading(Ljava/util/List;Lcom/mojang/blaze3d/font/GlyphProvider$Conditional;)V+73
v  ~StubRoutines::call_stub 0x000001f2a3238144

siginfo: EXCEPTION_ACCESS_VIOLATION (0xc0000005), reading address 0x780a0803780a0935
";

    #[test]
    fn summarizes_a_jvm_that_ran_out_of_native_memory_by_its_error_and_what_it_could_not_get() {
        assert_eq!(
            summarize(ReportKind::Jvm, OUT_OF_MEMORY_REPORT),
            [
                "Out of Memory Error (os_windows.cpp:3551), pid=18244, tid=9876",
                "Native memory allocation (mmap) failed to map 268435456 bytes. Error detail: G1 virtual space",
                "Memory: 4k page, system-wide physical 8072M (412M free)",
                "TotalPageFile size 12000M (AvailPageFile size 50M)",
                "current process WorkingSet (physical memory assigned to process): 3120M, peak: 3300M",
                "current process commit charge (\"private bytes\"): 5400M, peak: 5600M",
            ]
        );
        let linux = OUT_OF_MEMORY_REPORT.replace(
            "Memory: 4k page, system-wide physical 8072M (412M free)\nTotalPageFile size 12000M (AvailPageFile size 50M)\ncurrent process WorkingSet (physical memory assigned to process): 3120M, peak: 3300M\ncurrent process commit charge (\"private bytes\"): 5400M, peak: 5600M\n",
            "Memory: 4k page, physical 16336232k(1234k free), swap 2097148k(0k free)\nPage Sizes: 4k\n",
        );
        assert_eq!(
            summarize(ReportKind::Jvm, &linux)[2..],
            ["Memory: 4k page, physical 16336232k(1234k free), swap 2097148k(0k free)"]
        );
        assert_eq!(
            fingerprint(ReportKind::Jvm, OUT_OF_MEMORY_REPORT).unwrap(),
            [
                "Out of Memory Error",
                "os_windows.cpp",
                "mmap",
                "G1 virtual space"
            ]
        );
        let another = OUT_OF_MEMORY_REPORT.replace("268435456", "65536").replace(
            "os_windows.cpp:3551), pid=18244",
            "os_windows.cpp:3618), pid=512",
        );
        assert_eq!(
            fingerprint(ReportKind::Jvm, &another),
            fingerprint(ReportKind::Jvm, OUT_OF_MEMORY_REPORT)
        );
        let older = OUT_OF_MEMORY_REPORT.replace(
            "(mmap) failed to map 268435456 bytes. Error detail: G1 virtual space",
            "(malloc) failed to allocate 1048576 bytes for Failed to commit area from 0x0000000700000000 to 0x0000000710000000",
        );
        assert_eq!(
            fingerprint(ReportKind::Jvm, &older).unwrap(),
            [
                "Out of Memory Error",
                "os_windows.cpp",
                "malloc",
                "Failed to commit area from"
            ]
        );
    }

    #[test]
    fn summarizes_and_groups_a_jvm_internal_error_by_what_broke_and_where() {
        assert_eq!(
            summarize(ReportKind::Jvm, INTERNAL_ERROR_REPORT),
            [
                "Internal Error (codeCache.cpp:651), pid=18244, tid=9876",
                "guarantee(cb != nullptr && cb->is_nmethod()) failed: not an nmethod",
            ]
        );
        assert_eq!(
            fingerprint(ReportKind::Jvm, INTERNAL_ERROR_REPORT).unwrap(),
            ["Internal Error", "codeCache.cpp"]
        );
        let with_frame = INTERNAL_ERROR_REPORT.replace(
            "# No core dump",
            "# Problematic frame:\n# V  [jvm.dll+0x2b1c3d]\n#\n# No core dump",
        );
        assert_eq!(
            fingerprint(ReportKind::Jvm, &with_frame).unwrap(),
            ["jvm.dll+0x2b1c3d"]
        );
        let bare = INTERNAL_ERROR_REPORT.replace(
            "#  guarantee(cb != nullptr && cb->is_nmethod()) failed: not an nmethod\n",
            "",
        );
        assert_eq!(
            summarize(ReportKind::Jvm, &bare),
            ["Internal Error (codeCache.cpp:651), pid=18244, tid=9876"]
        );
    }

    const WATCHDOG_REPORT: &str = "---- Minecraft Crash Report ----
// Who set us up the TNT?

Time: 2026-12-01 23:41:07
Description: Client shutdown from post-main

java.lang.Error: Watchdog
\tat java.base@25.0.5.1/java.lang.Object.wait0(Native Method)
\tat knot//net.minecraft.client.main.Main.main(Main.java:261)

A detailed walkthrough of the error, its code path and all known details is as follows:
---------------------------------------------------------------------------------------

-- Head --
Thread: Client shutdown watchdog
Stacktrace:
\tat java.base@25.0.5.1/java.lang.Object.wait0(Native Method)

-- Thread Dump --
Details:
\tThreads: \"Reference Handler\" daemon prio=10 Id=9 RUNNABLE
\tat java.base@25.0.5.1/java.lang.ref.Reference.waitForReferencePendingList(Native Method)
\tat java.base@25.0.5.1/java.lang.ref.Reference.processPendingReferences(Reference.java:246)

\"DestroyJavaVM\" prio=5 Id=41 RUNNABLE

\"Voice connection\" prio=5 Id=88 RUNNABLE (in native)
\tat platform/dev.onvoid.webrtc.PeerConnectionFactory.dispose(Native Method)
\tat knot//kr.hyperf.mod.voice.VoiceClient.close(VoiceClient.java:91)

\"Resource reload\" prio=5 Id=93 RUNNABLE
\tat app//net.minecraft.Foo$$Lambda/0x000001f2a3b4c5d8.run(Unknown Source)
\tat java.base@25.0.5.1/java.lang.Thread.run(Thread.java:1474)

\"Invoker\" prio=5 Id=94 RUNNABLE
\tat java.base@25.0.5.1/java.lang.invoke.LambdaForm$MH/0x0000000021c5a400.invoke(LambdaForm$MH)

\"IO-Worker-3\" daemon prio=5 Id=57 WAITING on java.util.concurrent.locks.AbstractQueuedSynchronizer$ConditionObject@5e1d2b
\tat java.base@25.0.5.1/jdk.internal.misc.Unsafe.park(Native Method)
\t-  waiting on java.util.concurrent.locks.AbstractQueuedSynchronizer$ConditionObject@5e1d2b
\tat java.base@25.0.5.1/java.util.concurrent.locks.LockSupport.park(LockSupport.java:371)

\"pool-4-thread-1\" prio=5 Id=102 TIMED_WAITING on java.util.concurrent.SynchronousQueue$Transferer@1a2b3c owned by \"Render thread\" Id=1
\tat java.base@25.0.5.1/jdk.internal.misc.Unsafe.park(Native Method)
\t...

\tNumber of locked synchronizers = 1
\t- java.util.concurrent.locks.ReentrantLock$NonfairSync@7f8e9d

\"Client shutdown watchdog\" daemon prio=5 Id=150 RUNNABLE
\tat java.management@25.0.5.1/sun.management.ThreadImpl.dumpThreads0(Native Method)


Stacktrace:
\tat knot//net.minecraft.server.dedicated.ServerWatchdog.createWatchdogCrashReport(ServerWatchdog.java:52)

-- System Details --
Details:
\tMinecraft Version: 26.3
";

    #[test]
    fn names_the_non_daemon_threads_that_kept_the_game_from_shutting_down() {
        assert_eq!(
            summarize(ReportKind::Minecraft, WATCHDOG_REPORT),
            [
                "Description: Client shutdown from post-main",
                "java.lang.Error: Watchdog",
                "First frame: net.minecraft.client.main.Main.main(Main.java:261)",
                "Non-daemon threads: \"Voice connection\" RUNNABLE at dev.onvoid.webrtc.PeerConnectionFactory.dispose(Native Method); \"Resource reload\" RUNNABLE at net.minecraft.Foo$$Lambda.run(Unknown Source); \"Invoker\" RUNNABLE at java.lang.invoke.LambdaForm$MH.invoke(LambdaForm$MH); \"pool-4-thread-1\" TIMED_WAITING at jdk.internal.misc.Unsafe.park(Native Method)",
            ]
        );
        assert_eq!(
            fingerprint(ReportKind::Minecraft, WATCHDOG_REPORT).unwrap(),
            [
                "java.lang.Error",
                "java.base@25.0.5.1/java.lang.Object.wait0(Native Method)"
            ]
        );

        let only_daemons = WATCHDOG_REPORT
            .replace(
                "\"Voice connection\" prio",
                "\"Voice connection\" daemon prio",
            )
            .replace(
                "\"Resource reload\" prio",
                "\"Resource reload\" daemon prio",
            )
            .replace("\"Invoker\" prio", "\"Invoker\" daemon prio")
            .replace(
                "\"pool-4-thread-1\" prio",
                "\"pool-4-thread-1\" daemon prio",
            );
        assert_eq!(
            summarize(ReportKind::Minecraft, &only_daemons)[3],
            "Non-daemon threads: none"
        );

        let server = WATCHDOG_REPORT.replace(
            "Description: Client shutdown from post-main",
            "Description: Watching Server",
        );
        assert_eq!(summarize(ReportKind::Minecraft, &server).len(), 3);
    }

    #[test]
    fn counts_the_non_daemon_threads_it_had_no_room_to_name() {
        let threads: String = (0..200)
            .map(|id| format!("\"Worker-{id}\" prio=5 Id={id} WAITING\n\tat java.base@25.0.5.1/jdk.internal.misc.Unsafe.park(Native Method)\n\n"))
            .collect();
        let report = format!(
            "Description: Client shutdown from post-main\n\njava.lang.Error: Watchdog\n\n-- Thread Dump --\nDetails:\n\tThreads: {threads}\n-- System Details --\n"
        );
        let line = summarize(ReportKind::Minecraft, &report).remove(2);
        assert!(line.len() < reporting::FIELD_LIMIT, "{}", line.len());
        let (named, more) = line.rsplit_once(" (+").unwrap();
        let more: usize = more.strip_suffix(" more)").unwrap().parse().unwrap();
        assert_eq!(named.matches("\"Worker-").count() + more, 200, "{line}");
        assert!(named.ends_with("Unsafe.park(Native Method)"), "{line}");
    }

    #[test]
    fn names_the_java_method_that_called_into_a_crashing_native_library() {
        assert_eq!(
            summarize(ReportKind::Jvm, FREETYPE_REPORT),
            [
                "EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb1a2b1dd4, pid=18244, tid=9876",
                "C  [freetype.dll+0x1dd4]",
                "Java frame: com.mojang.blaze3d.font.TrueTypeGlyphProvider.getGlyph",
            ]
        );
        assert_eq!(
            fingerprint(ReportKind::Jvm, FREETYPE_REPORT).unwrap(),
            ["freetype.dll+0x1dd4"]
        );
        let interpreted = FREETYPE_REPORT.replace(
            "J 18747 c2 com.mojang.blaze3d.font.TrueTypeGlyphProvider.getGlyph(I)Lcom/mojang/blaze3d/font/UnbakedGlyph; (27 bytes) @ 0x000001f2a3901730 [0x000001f2a3901500+0x0000000000000230]\n",
            "",
        );
        assert_eq!(
            summarize(ReportKind::Jvm, &interpreted)[2],
            "Java frame: net.minecraft.client.gui.font.FontManager.finalizeProviderLoading"
        );
    }

    #[test]
    fn drops_the_address_from_a_hidden_class_java_frame() {
        let lambda = FREETYPE_REPORT.replace(
            "J 18747 c2 com.mojang.blaze3d.font.TrueTypeGlyphProvider.getGlyph(I)Lcom/mojang/blaze3d/font/UnbakedGlyph;",
            "J 18747 c2 net.minecraft.client.gui.font.FontManager$$Lambda/0x000001f2a3b6a01c.accept(Ljava/lang/Object;)V",
        );
        assert_eq!(
            summarize(ReportKind::Jvm, &lambda)[2],
            "Java frame: net.minecraft.client.gui.font.FontManager$$Lambda.accept"
        );
    }

    #[test]
    fn writes_a_negative_ntstatus_as_hex_and_a_missing_code_as_unknown() {
        assert_eq!(hex(-1_073_741_819), "0xC0000005");
        assert_eq!(
            describe_code(Some(-1_073_741_819), true),
            "-1073741819 (0xC0000005)"
        );
        assert_eq!(describe_code(Some(1), false), "1");
        assert_eq!(describe_code(None, true), "알 수 없음");
    }

    #[test]
    fn replaces_the_home_directory_in_copied_paths() {
        let text = r"at C:\Users\민수\AppData\Roaming\HyperFarm and C:/Users/민수/x";
        assert_eq!(
            redact_home(text, Some(Path::new(r"C:\Users\민수"))),
            r"at ~\AppData\Roaming\HyperFarm and ~/x"
        );
    }
}
