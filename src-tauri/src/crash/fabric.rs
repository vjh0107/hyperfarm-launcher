use regex_lite::Regex;

// 게임 출력은 Minecraft 의 log4j 설정이 정한 XML 이다. loader 가 시작 단계의 치명적 오류를 남기는 것은 이 logger 의 ERROR
// 이벤트뿐이고, 모드의 mixin 경고는 FabricLoader/Mixin 으로 따로 나온다
const LOADER_ERROR: &str = r#"logger="FabricLoader" "#;
const THROWABLE_START: &str = "<log4j:Throwable><![CDATA[";
const THROWABLE_END: &str = "]]></log4j:Throwable>";
const EVENT_START: &str = "<log4j:Event ";
const CAUSED_BY: &str = "Caused by: ";
const STACK_FRAME: &str = "\tat ";
// 요약 줄은 칸마다 잘라 Bugsink 의 event 한도 안에 둔다. 줄 수도 묶어 두지 않으면 모드 수만큼 늘어 그 한도를 넘는다
const MESSAGE_LINES: usize = 10;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct LoaderError {
    first: String,
    message: Vec<String>,
    innermost: Option<String>,
    mod_id: Option<String>,
    mods: Vec<String>,
}

impl LoaderError {
    // 게임 로그에는 채팅이 섞여 있다. 그 이벤트의 예외 줄 말고는 아무것도 꺼내지 않는다
    pub(super) fn find(log: &str) -> Option<Self> {
        let start = log.rfind(THROWABLE_START)?;
        let event = &log[log[..start].rfind(EVENT_START)?..start];
        if !event.contains(LOADER_ERROR) || !event.contains(r#"level="ERROR""#) {
            return None;
        }
        let body = &log[start + THROWABLE_START.len()..];
        let throwable = body.find(THROWABLE_END).map_or(body, |end| &body[..end]);
        let mut lines = throwable.lines();
        let first = lines.next()?.trim().to_string();
        // loader 는 맞지 않는 모드를 FormattedException 메시지의 둘째 줄부터 스택 앞까지 적는다. 첫 줄만 보면 어느 모드인지 사라진다
        let message: Vec<&str> = lines
            .take_while(|line| !line.starts_with(STACK_FRAME) && !line.starts_with(CAUSED_BY))
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let innermost = throwable
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix(CAUSED_BY))
            .map(|line| line.trim().to_string());
        let mod_id = culprit(innermost.as_deref().unwrap_or(&first), throwable);
        Some(Self {
            first,
            mods: named_mods(&message),
            message: message
                .into_iter()
                .take(MESSAGE_LINES)
                .map(str::to_string)
                .collect(),
            innermost,
            mod_id,
        })
    }

    pub(super) fn summary(&self) -> Vec<String> {
        std::iter::once(self.first.clone())
            .chain(self.message.iter().cloned())
            .chain(self.innermost.clone())
            .chain(self.mod_id.as_ref().map(|id| format!("mod: {id}")))
            .collect()
    }

    pub(super) fn fingerprint(&self) -> Vec<String> {
        let innermost = self.innermost.as_deref().unwrap_or(&self.first);
        let class = innermost.split(':').next().unwrap_or(innermost).trim();
        std::iter::once(class.to_string())
            .chain(self.mod_id.clone())
            .chain(self.mods.iter().cloned())
            .collect()
    }
}

// 메시지는 플레이어의 언어로 나오지만 모드는 어느 언어에서나 'Sodium' (sodium) 처럼 이름 뒤 괄호에 id 를 단다.
// 크래시마다 같은 모드를 같은 순서로 세도록 정렬한다
fn named_mods(message: &[&str]) -> Vec<String> {
    let named = Regex::new(r"' \(([a-z][a-z0-9_-]*)\)").expect("the mod pattern is valid");
    let mut mods: Vec<String> = message
        .iter()
        .flat_map(|line| named.captures_iter(line))
        .map(|captures| captures[1].to_string())
        .collect();
    mods.sort();
    mods.dedup();
    mods
}

// Mixin 은 실패한 mixin 의 모드를 from mod 로 적고, loader 는 그 mixin 이 걸린 entrypoint 의 모드를 provided by 로 적는다.
// 예에서는 sodium 의 preLaunch 가 qa 모드의 mixin 때문에 실패하므로, 탓할 모드는 from mod 쪽이다
pub(super) fn culprit(innermost: &str, throwable: &str) -> Option<String> {
    let from_mod = Regex::new(r"from mod ([a-z][a-z0-9_-]*)").expect("the mod pattern is valid");
    let provided_by =
        Regex::new(r"provided by '([a-z][a-z0-9_-]*)'").expect("the mod pattern is valid");
    let causes = || {
        throwable
            .lines()
            .filter(|line| !line.starts_with(char::is_whitespace))
            .rev()
    };
    std::iter::once(innermost)
        .chain(causes())
        .find_map(|line| from_mod.captures(line))
        .or_else(|| causes().find_map(|line| provided_by.captures(line)))
        .map(|captures| captures[1].to_string())
}

#[cfg(test)]
mod tests;
