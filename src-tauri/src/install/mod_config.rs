use std::path::Path;

use serde_json::{Map, Value};

use super::download::{move_into_place, remove_when_free};

// ImmediatelyFast 는 글꼴 텍스처를 글꼴마다 256 에서 font_atlas_size(기본 1024)로 키운다. 서버 팩의 글꼴이 1,700개를 넘어
// 그만큼이 GPU 메모리를 잡고, 26.4 의 기본 백엔드(Vulkan)에서는 내장 그래픽이 VK_ERROR_OUT_OF_DEVICE_MEMORY 로 글꼴 단계에서
// 멈춘다. 끄면 바닐라 크기로 돌아갈 뿐 화면은 같으므로 플레이어가 켠 값도 끈다
const FONT_ATLAS_RESIZING: &str = "font_atlas_resizing";

pub async fn prepare_immediatelyfast(file: &Path) {
    let existing = match tokio::fs::read_to_string(file).await {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            log::warn!("Could not read {}: {error}", file.display());
            return;
        }
    };
    let Some(text) = edit_immediatelyfast(existing.as_deref()) else {
        return;
    };
    match write(file, &text).await {
        Ok(()) => log::info!("Turned off {FONT_ATLAS_RESIZING} in {}", file.display()),
        Err(error) => log::warn!("Could not write {}: {error}", file.display()),
    }
}

// ImmediatelyFast 는 이 파일을 Gson 으로 읽어 없는 칸을 기본값으로 채우고 다시 쓴다. 그래서 파일이 없으면 이 칸 하나만 적는다.
// 읽지 못하는 파일은 ImmediatelyFast 가 기본값으로 다시 쓰므로 건드리지 않고, 다음 실행에서 고친다
pub fn edit_immediatelyfast(existing: Option<&str>) -> Option<String> {
    let mut config = match existing {
        None => Map::new(),
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(config)) => config,
            _ => {
                log::warn!("Leaving the ImmediatelyFast config alone; it is not a JSON object");
                return None;
            }
        },
    };
    if config.get(FONT_ATLAS_RESIZING) == Some(&Value::Bool(false)) {
        return None;
    }
    config.insert(FONT_ATLAS_RESIZING.to_string(), Value::Bool(false));
    serde_json::to_string_pretty(&Value::Object(config))
        .ok()
        .map(|text| text + "\n")
}

// Iris 는 Vulkan 이 크래시한 횟수를 이 파일에 적고, 게임이 켜지는 첫 단계에서 숫자로 읽는다. PC 가 갑자기 꺼져 내용이 깨지면
// 그 읽기가 예외로 끝나 게임이 종료 코드 -7 로 꺼지고, 파일을 지울 때까지 켤 때마다 되풀이된다. 숫자면 두어야 Iris 가
// OpenGL 로 바꿀지 묻는다
pub async fn discard_broken_iris_crash_count(file: &Path) {
    let count = match tokio::fs::read(file).await {
        Ok(count) => count,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!("Could not read {}: {error}", file.display());
            return;
        }
    };
    if is_iris_crash_count(&count) {
        return;
    }
    match remove_when_free(file).await {
        Ok(()) => log::info!("Removed {}; it did not hold a number", file.display()),
        Err(error) => log::warn!("Could not remove {}: {error}", file.display()),
    }
}

// Iris 는 Integer.parseInt 로 읽어 앞뒤 공백과 줄바꿈도 받지 않는다. 다듬고 재면 그런 파일을 남겨 게임이 다시 꺼진다
fn is_iris_crash_count(contents: &[u8]) -> bool {
    std::str::from_utf8(contents).is_ok_and(|text| text.parse::<i32>().is_ok())
}

async fn write(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let partial = file.with_extension("json.part");
    tokio::fs::write(&partial, text).await?;
    move_into_place(&partial, file).await
}

#[cfg(test)]
mod tests;
