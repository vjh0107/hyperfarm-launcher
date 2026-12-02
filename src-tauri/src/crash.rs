mod driver;
mod fabric;
mod reporting;
mod support;

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use regex_lite::Regex;
use serde::{Serialize, Serializer};
use sysinfo::System;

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
// 게임 로그는 몇 시간을 돌면 수십 MB 가 된다. 찾는 오류는 프로세스가 끝나기 직전에 쓴 것이라 끝만 읽는다
const GAME_LOG_TAIL: u64 = 1024 * 1024;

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
        log::warn!(
            "The game crashed with code {}; report: {}",
            describe_code(code, cfg!(windows)),
            report
                .as_ref()
                .map_or_else(|| "none".into(), |report| report.path.display().to_string())
        );
        Self {
            code,
            report,
            event_id: hex::encode(rand::random::<[u8; 16]>()),
        }
    }

    pub fn report_path(&self) -> Option<&Path> {
        self.report.as_ref().map(|report| report.path.as_path())
    }

    pub fn driver(&self) -> Option<GpuDriver> {
        self.report.as_ref().and_then(|report| report.driver)
    }

    pub fn details(&self, launcher_version: &str) -> String {
        let mut lines = vec![
            format!("런처: {launcher_version}"),
            format!("OS: {}", operating_system()),
            format!("종료 코드: {}", describe_code(self.code, cfg!(windows))),
        ];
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
        struct View {
            code: Option<i32>,
            hex: Option<String>,
            report: Option<String>,
            driver: Option<GpuDriver>,
        }
        View {
            code: self.code,
            hex: self.code.filter(|_| cfg!(windows)).map(hex),
            report: self.report.as_ref().map(Report::file_name),
            driver: self.driver(),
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
    std::iter::once(description)
        .chain(exception)
        .map(str::to_string)
        .collect()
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

// 첫 Java 프레임의 메서드 이름만 싣는다. 람다·hidden class 이름에 붙은 주소는 크래시마다 바뀌어 뗀다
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
    let hidden = Regex::new(r"/0x[0-9a-fA-F]+").expect("the hidden class pattern is valid");
    Some(hidden.replace_all(method, "").into_owned())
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
            ]
        );
        assert!(summarize(ReportKind::Minecraft, "no description here").is_empty());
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
            ]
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
