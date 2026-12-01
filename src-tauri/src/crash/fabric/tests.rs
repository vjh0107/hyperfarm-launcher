use super::*;

const STARTUP_CRASH: &str = include_str!("startup-crash.xml");
const INCOMPATIBLE_MODS: &str = include_str!("incompatible-mods.xml");

#[test]
fn summarizes_a_mod_that_crashed_on_startup_by_its_first_and_innermost_cause() {
    let error = LoaderError::find(STARTUP_CRASH).unwrap();
    assert_eq!(
        error.summary(),
        [
            "net.fabricmc.loader.impl.FormattedException: java.lang.RuntimeException: Could not execute entrypoint stage 'preLaunch' due to errors, provided by 'sodium' at 'net.caffeinemc.mods.sodium.fabric.SodiumPreLaunch'!",
            "org.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: @Mixin target net.minecraft.client.QaMissingTarget was not found qa_failmod.mixins.json:ReadyProbeMixin from mod qa_failmod",
            "mod: qa_failmod",
        ]
    );
    assert_eq!(
        error.fingerprint(),
        [
            "org.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException",
            "qa_failmod",
        ]
    );
    let summary = error.summary().join("\n");
    assert!(!summary.contains("secret chat"));
    assert!(!summary.contains("minsu"));
}

#[test]
fn blames_the_entrypoint_mod_when_no_mixin_names_one() {
    let log = STARTUP_CRASH.replace(" from mod qa_failmod", "");
    assert_eq!(LoaderError::find(&log).unwrap().fingerprint()[1], "sodium");
}

#[test]
fn ignores_a_log_whose_last_error_is_not_the_loader_giving_up() {
    let later = format!(
        "{STARTUP_CRASH}  <log4j:Event logger=\"net.minecraft.client.Minecraft\" timestamp=\"1\" level=\"ERROR\" thread=\"Render thread\">\n    <log4j:Message><![CDATA[Failed]]></log4j:Message>\n    <log4j:Throwable><![CDATA[java.lang.IllegalStateException: later\n\tat a.B.c(B.java:1)\n]]></log4j:Throwable>\n  </log4j:Event>\n"
    );
    assert_eq!(LoaderError::find(&later), None);
    let warning = STARTUP_CRASH.replace(
        r#"logger="FabricLoader" timestamp="1795228094010" level="ERROR""#,
        r#"logger="FabricLoader" timestamp="1795228094010" level="WARN""#,
    );
    assert_eq!(LoaderError::find(&warning), None);
}

#[test]
fn summarizes_incompatible_mods_by_the_loader_message_and_groups_them_by_the_mods_it_names() {
    let error = LoaderError::find(INCOMPATIBLE_MODS).unwrap();
    assert_eq!(
        error.summary(),
        [
            "net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!",
            "문제 해결을 위해 다음 방법을 시도해보세요:",
            r"- 모드 'Sodium Extra' (sodium-extra)(0.6.0+mc1.21.4 버전)을 삭제하세요. 파일 위치: C:\Users\minsu\AppData\Roaming\HyperFarm\mods\sodium-extra-fabric-0.6.0+mc1.21.4.jar",
            "상세 정보:",
            "- 모드 'Sodium Extra' (sodium-extra)(0.6.0+mc1.21.4 버전)은 'Minecraft' (minecraft)(1.21.4 버전)이 필요하지만, 잘못된 버전(26.3)이 있습니다!",
            "- 모드 'Sodium Extra' (sodium-extra)(0.6.0+mc1.21.4 버전)은 모드 'Sodium' (sodium)(0.6.13 버전)이 필요하지만, 잘못된 버전(0.9.2+mc26.3)이 있습니다!",
        ]
    );
    assert_eq!(
        error.fingerprint(),
        [
            "net.fabricmc.loader.impl.FormattedException",
            "minecraft",
            "sodium",
            "sodium-extra",
        ]
    );
    assert!(!error.summary().join("\n").contains("secret chat"));
}

#[test]
fn keeps_every_named_mod_in_the_fingerprint_when_the_summary_is_cut() {
    let many: String = (0..MESSAGE_LINES + 2)
        .map(|index| format!("\t - Mod 'Extra {index}' (extra-{index:02}) 1.0 requires any version of fabric-api, which is missing!\n"))
        .collect();
    let log = INCOMPATIBLE_MODS.replace(
        "\tat net.fabricmc.loader.impl.FormattedException.ofLocalized",
        &format!("{many}\tat net.fabricmc.loader.impl.FormattedException.ofLocalized"),
    );
    let error = LoaderError::find(&log).unwrap();
    assert_eq!(error.summary().len(), 1 + MESSAGE_LINES);
    assert!(
        error
            .fingerprint()
            .contains(&format!("extra-{:02}", MESSAGE_LINES + 1))
    );
}
