use regex_lite::Regex;
use serde::Serialize;

use super::{ReportKind, problematic_frame_module};

const INTEL_PAGE: &str = "https://www.intel.co.kr/content/www/kr/ko/support/detect.html";
const NVIDIA_PAGE: &str = "https://www.nvidia.com/ko-kr/drivers/";
const AMD_PAGE: &str = "https://www.amd.com/ko/support/download/drivers.html";

// ICD 와 셰이더 컴파일러만 고른다. 오버레이·화면 캡처 DLL 과, 드라이버가 아니라 백엔드를 Vulkan 으로 바꿔야 낫는 AMD OpenGL
// 드라이버(atio6axx·atioglxx)는 뺀다. macOS 의 GL 드라이버는 OS 업데이트로만 바뀌고 이름도 .dll 이 아니라 여기 걸리지 않는다
const INTEL_MODULES: &str = r"^(ig[a-z0-9]*icd|igvk|igc)(32|64)\.dll$";
const NVIDIA_MODULES: &str = r"^(nvoglv|nvgpucomp)(32|64)\.dll$";
const AMD_MODULES: &str = r"^amd(vlk|xc)(32|64)\.dll$";

const WALKTHROUGH: &str = "A detailed walkthrough";
const CAUSED_BY: &str = "Caused by: ";
const DEVICE_LOSS: &str = "com.mojang.renderpearl.api.device.GpuDeviceLossException";
const FENCE_FAILURE: &str = "java.lang.IllegalStateException: Failed to complete GPU fence";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GpuDriver {
    Intel,
    Nvidia,
    Amd,
    Unknown,
}

impl GpuDriver {
    pub(super) fn find(kind: ReportKind, text: &str, windows: bool) -> Option<Self> {
        match kind {
            ReportKind::Jvm => problematic_frame_module(text)
                .and_then(|module| module.split_once('+'))
                .and_then(|(name, _)| Self::of_module(name)),
            ReportKind::Minecraft if windows => lost_device(text).then_some(Self::Unknown),
            ReportKind::Minecraft | ReportKind::GameLog => None,
        }
    }

    fn of_module(name: &str) -> Option<Self> {
        [
            (INTEL_MODULES, Self::Intel),
            (NVIDIA_MODULES, Self::Nvidia),
            (AMD_MODULES, Self::Amd),
        ]
        .into_iter()
        .find(|(pattern, _)| {
            Regex::new(pattern)
                .expect("the driver module patterns are valid")
                .is_match(name)
        })
        .map(|(_, driver)| driver)
    }

    pub fn download_page(self) -> Option<&'static str> {
        match self {
            Self::Intel => Some(INTEL_PAGE),
            Self::Nvidia => Some(NVIDIA_PAGE),
            Self::Amd => Some(AMD_PAGE),
            Self::Unknown => None,
        }
    }
}

// 장치를 잃었거나 fence 를 끝내지 못한 것은 드라이버가 GPU 를 다시 세운 자국이다. GpuOutOfMemoryException 은 VRAM 이 모자란
// 것이라 드라이버를 바꿔도 낫지 않아 넣지 않는다
fn lost_device(report: &str) -> bool {
    let mut lines = report
        .lines()
        .map(str::trim)
        .skip_while(|line| !line.starts_with("Description:"))
        .skip(1)
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.starts_with(WALKTHROUGH));
    let Some(exception) = lines.next() else {
        return false;
    };
    std::iter::once(exception)
        .chain(lines.filter_map(|line| line.strip_prefix(CAUSED_BY)))
        .any(|exception| {
            exception.split(':').next().map(str::trim) == Some(DEVICE_LOSS)
                || exception.starts_with(FENCE_FAILURE)
        })
}

#[cfg(test)]
mod tests;
