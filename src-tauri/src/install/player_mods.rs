use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::INSTALLED_MODS;

const DISABLED_MODS: &str = "mods-disabled";

// 플레이어가 mods 에 직접 넣은 jar 다. 런처가 깔았다고 적어 둔 기록이 없거나 읽지 못하면 무엇이 런처 것인지 모르므로
// 아무것도 직접 넣은 것으로 보지 않는다. 그래야 크래시 화면이 런처의 모드를 빼라고 권하지 않는다
pub fn player_mods(mods: &Path) -> Vec<String> {
    let Some(installed) = installed(mods) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(mods) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| !installed.contains(name) && is_player_jar(mods, name))
        .collect();
    names.sort();
    names
}

// 화면이 본 목록을 그대로 믿지 않는다. 지금도 기록 밖에 있는 mods 바로 아래의 jar 파일만 옮겨, 런처의 모드나 다른 파일은
// 어떤 이름이 와도 건드리지 않는다. 이미 옮겨 없는 것은 건너뛴다
pub async fn disable_player_mods(mods: &Path, names: &[String]) -> std::io::Result<Vec<String>> {
    let Some(installed) = installed(mods) else {
        return Ok(Vec::new());
    };
    let disabled = mods.with_file_name(DISABLED_MODS);
    let mut moved = Vec::new();
    let mut failed = None;
    for name in names {
        if installed.contains(name) || !is_player_jar(mods, name) {
            continue;
        }
        let target = free_name(&disabled, name);
        let result = match tokio::fs::create_dir_all(&disabled).await {
            Ok(()) => tokio::fs::rename(mods.join(name), &target).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                log::info!("Moved the player's mod {name} to {}", target.display());
                moved.push(name.clone());
            }
            Err(error) => {
                log::warn!(
                    "Could not move the player's mod {name} out of the mods folder: {error}"
                );
                failed.get_or_insert(error);
            }
        }
    }
    match failed {
        Some(error) => Err(error),
        None => Ok(moved),
    }
}

fn installed(mods: &Path) -> Option<HashSet<String>> {
    let record = mods.join(INSTALLED_MODS);
    let bytes = match std::fs::read(&record) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            log::warn!("Could not read {}: {error}", record.display());
            return None;
        }
    };
    match serde_json::from_slice::<Vec<String>>(&bytes) {
        Ok(names) => Some(names.into_iter().collect()),
        Err(error) => {
            log::warn!("Ignoring unreadable {}: {error}", record.display());
            None
        }
    }
}

// Fabric 은 mods 바로 아래의 .jar 중 점으로 시작하지 않는 것을 싣는다
fn is_player_jar(mods: &Path, name: &str) -> bool {
    name.ends_with(".jar")
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && std::fs::symlink_metadata(mods.join(name)).is_ok_and(|metadata| metadata.is_file())
}

// 전에 옮겨 둔 같은 이름의 jar 를 덮지 않는다
fn free_name(directory: &Path, name: &str) -> PathBuf {
    let stem = name.strip_suffix(".jar").unwrap_or(name);
    std::iter::once(directory.join(name))
        .chain((2..).map(|number| directory.join(format!("{stem} ({number}).jar"))))
        .find(|path| std::fs::symlink_metadata(path).is_err())
        .expect("some numbered name is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(installed: Option<&str>, jars: &[&str]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let mods = root.path().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        if let Some(installed) = installed {
            std::fs::write(mods.join(INSTALLED_MODS), installed).unwrap();
        }
        for jar in jars {
            std::fs::write(mods.join(jar), "jar").unwrap();
        }
        root
    }

    fn names_in(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != INSTALLED_MODS)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn lists_the_jars_the_launcher_did_not_install() {
        let root = folder(
            Some(r#"["sodium.jar","hyperfarm.jar"]"#),
            &["sodium.jar", "hyperfarm.jar", "zoomify.jar", "Xaero.jar"],
        );
        let mods = root.path().join("mods");
        std::fs::write(mods.join("zoomify.json"), "config").unwrap();
        std::fs::write(mods.join(".hidden.jar"), "jar").unwrap();
        std::fs::create_dir(mods.join("folder.jar")).unwrap();

        assert_eq!(player_mods(&mods), ["Xaero.jar", "zoomify.jar"]);
    }

    #[test]
    fn lists_nothing_while_it_does_not_know_which_jars_are_its_own() {
        let root = folder(None, &["sodium.jar", "zoomify.jar"]);
        assert!(player_mods(&root.path().join("mods")).is_empty());

        let root = folder(Some("not json"), &["sodium.jar", "zoomify.jar"]);
        assert!(player_mods(&root.path().join("mods")).is_empty());
    }

    #[tokio::test]
    async fn moves_only_the_players_jars_beside_the_mods_folder() {
        let root = folder(
            Some(r#"["sodium.jar"]"#),
            &["sodium.jar", "zoomify.jar", "xaero.jar"],
        );
        let mods = root.path().join("mods");
        std::fs::write(mods.join("options.txt"), "config").unwrap();
        let disabled = root.path().join(DISABLED_MODS);
        std::fs::create_dir_all(&disabled).unwrap();
        std::fs::write(disabled.join("zoomify.jar"), "moved earlier").unwrap();

        let asked = [
            "zoomify.jar",
            "xaero.jar",
            "sodium.jar",
            "options.txt",
            "../launcher.json",
            "gone.jar",
        ]
        .map(String::from);
        let moved = disable_player_mods(&mods, &asked).await.unwrap();

        assert_eq!(moved, ["zoomify.jar", "xaero.jar"]);
        assert_eq!(names_in(&mods), ["options.txt", "sodium.jar"]);
        assert_eq!(
            names_in(&disabled),
            ["xaero.jar", "zoomify (2).jar", "zoomify.jar"]
        );
        assert_eq!(
            std::fs::read_to_string(disabled.join("zoomify.jar")).unwrap(),
            "moved earlier"
        );
    }

    #[tokio::test]
    async fn moves_nothing_without_a_record_of_its_own_jars() {
        let root = folder(None, &["sodium.jar", "zoomify.jar"]);
        let mods = root.path().join("mods");
        let moved = disable_player_mods(&mods, &["zoomify.jar".into()])
            .await
            .unwrap();
        assert!(moved.is_empty());
        assert_eq!(names_in(&mods), ["sodium.jar", "zoomify.jar"]);
    }
}
