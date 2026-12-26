# 하이퍼팜 launcher

[하이퍼팜](https://hyperf.kr) 웹사이트의 "게임 시작" 버튼(`hyperfarm://launch?ticket=...`)으로 켜져서 Microsoft
로그인, 마인크래프트·Fabric·모드 설치를 마치고 `hyperf.kr` 에 접속시키는 프로그램이다. Tauri 2 로 만들었다.

- 설치까지 마치면 "게임 시작" 버튼에서 기다린다. 그 사이 톱니바퀴로 메모리를 바꾸면 시작할 때 그대로 쓴다. 준비한 지
  한 시간이 지나 누르면 로그인과 설치 확인부터 다시 한다. 계정이 웹과 달라 "이 계정으로 시작"을 고르거나, 꺼진 게임을
  "다시 시작"하면 버튼에서 기다리지 않는다.

- 토큰은 플레이어 PC 의 OS 자격 증명 저장소(macOS Keychain, Windows Credential Manager)에만 둔다.
- 웹이 넘기는 것은 일회용 launch ticket 뿐이다. launcher 는 그것을 웹 백엔드에서 `{playerId, loginHint}` 로
  바꿔, 브라우저의 Microsoft 세션에서 `prompt=none` 으로 조용히 로그인한다. ticket 을 바꾸지 못해도 실행은
  이어 간다.
- 게임 폴더는 `.minecraft` 와 따로 둔다. macOS 는 `~/Library/Application Support/HyperFarm`, Windows 는
  `%APPDATA%\HyperFarm` 이다.
- 설치할 판과 모드는 pack manifest(`pack/manifest.json`)가 정한다. 공개 모드와 쉐이더팩은 Modrinth 의 주소와
  sha512 로 플레이어 PC 가 직접 받고, 우리는 다시 올리지 않는다. launcher 는 자기가 깐 jar 를
  `mods/.hyperfarm-installed.json` 에 적어 두고, 그 가운데 manifest 에서 빠진 것만 지운다. 플레이어가 둔 jar 와, 그 기록이
  없는 폴더의 jar 는 지우지 않는다.
- 게임을 켜기 직전에 `options.txt` 의 `guiScale` 이 없거나 자동(0)이면, 주 모니터의 작업 영역에서 창을 최대화했을 때
  서버의 Vellum 화면(GUI 좌표 629×452)이 잘리지 않는 가장 큰 배율을 넣는다. FHD 는 2, 1366×768 은 1, 4K 는 4 다.
  `forceUnicodeFont` 가 켜져 있으면 게임이 홀수를 짝수로 올리므로 한 칸 내린다. 플레이어가 고른 1 이상의 값은
  건드리지 않고, 모니터를 알지 못하면 아무것도 쓰지 않는다. 파일이 없으면 manifest 의 `defaultOptions` 와 함께 만든다.
- 같은 때에 키가 정해지지 않은(`key.keyboard.unknown`) 조작은 모두 F24 에 묶는다. 26.3 은 그런 조작을 Fn·IME 전환
  같은 알 수 없는 키에도 일으켜, 기본으로 키가 없는 시네마틱 카메라가 저절로 켜진다([MC-311949](https://bugs.mojang.com/browse/MC-311949)).
  플레이어가 실제 키를 정한 조작은 건드리지 않는다.
- 게임을 `-Dfabric.noGui=true` 로 켠다. 모드가 시작 단계에서 실패하면 Fabric loader 는 자기 Swing 창("A mod crashed on
  startup!")을 띄우고 그 창을 닫을 때까지 프로세스를 남겨 두는데, 이 값이 있으면 오류를 로그에만 남기고 곧바로 1 로
  끝난다(`FabricGuiEntry.displayError`). 런처는 그것을 "시작하자마자 꺼짐" 으로 받아 크래시 화면을 띄우고, crash report 가
  없으므로 `logs/launcher-game.log` 의 loader 오류에서 첫 줄과 가장 안쪽 `Caused by`, 그 오류를 낸 모드 id 를 요약으로 쓴다.
- 같은 때에 Windows 에 AMD 디스플레이 어댑터가 있고 `preferredGraphicsBackend` 가 없거나 `default` 면 `vulkan` 으로
  바꾼다. 26.3 의 `default` 는 OpenGL 을 먼저 고르는데, AMD 의 OpenGL 드라이버(`atio6axx.dll`)는 서버 팩으로 텍스처
  아틀라스를 만든 직후 0xC0000005(종료 코드 -1073741819)로 게임을 죽인다(RX 6600·6800, 2026-11-20 문의). Iris 쉐이더는
  Vulkan 에서 꺼진다. 플레이어가 고른 `opengl`·`vulkan` 은 건드리지 않는다.
- 같은 때에 `config/immediatelyfast.json` 의 `font_atlas_resizing` 을 `false` 로 적는다(파일이 없으면 그 칸 하나만 둔다).
  ImmediatelyFast 는 이것이 켜져 있으면 글꼴 텍스처를 글꼴마다 256 에서 `font_atlas_size`(기본 1024)로 키우는데, 서버 팩의
  글꼴이 1,700개를 넘어 그만큼이 GPU 메모리를 잡는다. 26.4 의 `default` 는 Vulkan 을 먼저 고르므로 내장 그래픽에서
  `VK_ERROR_OUT_OF_DEVICE_MEMORY` 로 "글꼴을 불러오고 있어요 100%" 에 멈췄다(2026-12-17 문의). 끄면 바닐라 크기로 돌아갈 뿐
  화면은 같으므로 플레이어가 켠 값도 끈다.

## 받기

[GitHub Releases](https://github.com/vjh0107/hyperfarm-launcher/releases/latest) 에서 macOS(`.dmg`, Apple 실리콘·Intel)와
Windows(`-setup.exe`)용을 받는다. 같은 파일을 [하이퍼팜 접속 안내](https://hyperf.kr/guide) 에서도 받을 수 있다. 설치한
런처는 켜질 때 스스로 최신 판으로 바뀐다.

## 구성

| 자리 | 무엇 |
|---|---|
| `src-tauri/src/auth` | Microsoft(PKCE, loopback) → Xbox Live → XSTS → Minecraft 로그인과 refresh token 보관 |
| `src-tauri/src/install` | Mojang·Fabric 메타데이터를 합쳐 클라이언트·라이브러리·에셋·Java 런타임·모드를 받는다 |
| `src-tauri/src/launch.rs` | 실행 인자를 만들고 게임 창이 뜰 때까지 기다린다 |
| `src-tauri/src/flow.rs` | ticket → 로그인 → 설치 → 실행을 잇고 화면에 상태를 보낸다 |
| `src` | 창 화면(vanilla TypeScript) |
| `pack` | 모드 구성의 원본(`sources.json`)과 그것을 푼 `manifest.json` |

## 돌리기

[mise](https://mise.jdx.dev) 가 `.mise.toml` 의 Rust·Node·pnpm 판을 맞춘다.

```bash
pnpm install
pnpm tauri dev
```

바꿀 수 있는 환경 변수:

| 변수 | 기본값 |
|---|---|
| `HYPERFARM_PACK` | `https://pack.hyperf.kr/launcher/manifest.json` (`file://` 도 받는다) |
| `HYPERFARM_WEB` | `https://hyperf.kr` |
| `HYPERFARM_HOME` | 위의 게임 폴더 |

## 모드 구성

`pack/sources.json` 에 Modrinth 프로젝트를 적고 다음을 돌려 `pack/manifest.json` 을 다시 쓴다. 판을 적지 않은
모드는 그 마인크래프트 판의 최신판으로 풀리되, 목록 안의 다른 모드가 판까지 지정해 요구하면 그 판을 따른다.
Iris 가 Sodium 최신 beta 를 거부해 게임이 뜨지 않았던 것이 그 이유다. 바꾼 뒤에는 아래의 실제 설치 테스트로
게임이 뜨는지 본다. main 에 올라가면 `pack.yml` 이 R2 에 게시한다.

```bash
python3 pack/resolve.py
```

하이퍼팜이 직접 만든 모드는 hyperfarm-mod 의 태그가 `pack.hyperf.kr/mods/` 에 판이 든 이름으로 올리고
(`hyperfarm-0.1.0.jar`), `sources.json` 의 목록에 `{"id": "hyperfarm", "url": "https://pack.hyperf.kr/mods/hyperfarm-0.1.0.jar"}`
처럼 적는다. `resolve.py` 가 내려받아 해시와 크기를 박는다. launcher 는 파일 이름으로 바뀐 것을 가리므로 같은
이름을 덮어쓰지 않는다. 게시 job 도 이미 있는 판을 다시 올리지 않는다. launcher 는 `pack.hyperf.kr` 의 파일을
`?v=<sha512 앞 16자>` 를 붙여 받아, Cloudflare 엣지에 남은 옛 판과 섞지 않는다.

Iris 와 Sodium 은 Modrinth 의 정식판이다. 26.3 에서는 쉐이더를 켰을 때 TTF 글자가 깨지는 것을 고친 판
([IrisShaders/Iris#3442](https://github.com/IrisShaders/Iris/pull/3442) 를 얹은 빌드)을 우리가 올려 실었지만 26.4 에서 정식판으로
돌아갔다. Sodium 은 판을 적지 않아도 Iris 가 판까지 지정해 요구하는 것으로 풀린다. Fabric API 는 판을 적지 않으면
하이퍼팜 모드를 빌드한 뒤에 나온 판이 풀리므로 모드를 빌드한 판으로 고정한다.

`serverResourcePackUrl` 은 운영 게임서버가 접속 때 보내는 리소스팩의 공개 주소다. launcher 는 실행할 때마다 그 주소의
ETag(없으면 Last-Modified)와 크기를 보고 바뀌었으면 받아, 클라이언트가 서버 팩을 찾는 `downloads/<팩 UUID>/<SHA-1>` 에
둔다. 받은 것이 그 크기나 ETag 와 다르면 HEAD 부터 다시 해 새 쿼리로 두 번까지 더 받는다. 게임서버 파드마다 같은 팩을
다시 올려 Last-Modified 만 바뀌는 것은 바뀐 것으로 보지 않는다. 옛 키
`serverResourcePack` 은 0.1.5 까지의 launcher 가 읽고, 엣지에 옛 팩이 남아 있으면 그 launcher 는 실행을 멈추므로 다시
쓰지 않는다. 팩 UUID 는
CraftEngine 이 정하는 대로 SHA-1 16진 문자열의 `UUID.nameUUIDFromBytes` 다. 그러면 접속할 때 클라이언트가
`Returning cached file since actual hash matches requested` 를 남기고 받지 않는다. 주소가 404 이거나 받지 못하면 서버가
보내는 것을 그대로 받는다. 게임서버 차트의 `storage.resourcepackCdn`·`resourcepackUploadPath` 를 바꾸면 이 값도 함께
바꾼다.

`crashReportDsn` 은 크래시 요약을 받을 Bugsink 프로젝트의 DSN(`https://<공개 키>@<호스트>/<프로젝트 id>`)이다. launcher 는
게임이 0 이 아닌 코드로 꺼지면 그 요약을 envelope 하나로 보낸다. 키가 없으면 보내지 않으므로, launcher 를 다시 내지
않고 이 값을 넣고 빼서 켜고 끈다. 옛 launcher 는 이 키를 읽지 않는다. 무엇을 보내는지는 `## Privacy` 에 있다.

`pack-update.yml` 이 매주 월요일 새벽에 `sources.json` 을 다시 풀어, 바뀐 모드가 있으면 이전·새 판을 표로 적은
`pack/update` PR 을 연다. CI 는 manifest 의 모양만 보므로, 게임이 뜨고 쉐이더를 켠 화면이 깨지지 않는지는 사람이
확인한 뒤 머지한다.

## 테스트

```bash
cd src-tauri && cargo test
```

실제로 게임을 받아 Fabric 클라이언트 창이 뜨는지는 따로 켠다. 처음에는 약 850MB 를 받는다.

```bash
cd src-tauri && HYPERFARM_TEST_LIVE_HOME=/tmp/hyperfarm-live cargo test installs_and_opens -- --ignored
```

## 배포

`v*` 태그를 올리면 `release.yml` 이 태그와 판을 대조하고, macOS(universal dmg)와 Windows(NSIS, 사용자 단위
설치)를 만들어 PR 라벨로 나눈 릴리스 노트와 함께 GitHub Release 에 붙인 뒤, `pack.hyperf.kr/launcher/` 에
`HyperFarm.dmg`, `HyperFarm-setup.exe`, `latest.json` 을 올린다. launcher 는 켜질 때 `latest.json` 을 보고 새 판을
받아 스스로 바꾼다. 판은 `package.json` 과 `src-tauri/Cargo.toml` 에 있고 `scripts/set-version.sh` 가 둘을 함께
바꾼다. 작업 흐름과 릴리스 순서는 [CONTRIBUTING](CONTRIBUTING.md) 에 있다.

`release` 환경 secrets: `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`(업데이트 서명),
`APPLE_CERTIFICATE`(Developer ID Application 인증서 p12 base64), `APPLE_CERTIFICATE_PASSWORD`,
`APPLE_SIGNING_IDENTITY`(macOS 앱 서명), `APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_PRIVATE_KEY`(notarization 에
쓰는 App Store Connect API 키의 Key ID, Issuer ID, `.p8` 내용), `R2_ENDPOINT`, `R2_BUCKET`, `R2_ACCESS_KEY`,
`R2_SECRET_KEY`. 이 환경은 main 과 `v*` 태그에서만 열린다.

macOS 앱은 Developer ID Application 인증서(Team ID `45DT7RKWNJ`)로 서명하고, notarization 을 받아 ticket 을 앱과
dmg 에 붙인다(staple). 인증서를 keychain 에 넣고 앱을 서명·notarize·staple 하는 것은 tauri 가 `APPLE_*` 환경 변수로
한다. tauri 는 dmg 를 서명만 하므로, dmg 는 `release.yml` 이 따로 notarize·staple 해 draft 의 같은 자산을 바꾼다.
브라우저로 받은 dmg 는 Gatekeeper 가 안의 앱보다 먼저 보므로 dmg 에 ticket 이 없으면 앱이 notarize 돼 있어도 막힌다.
`release.yml` 은 그 뒤에 앱의 requirement 가 Team ID 에 묶였는지와 Gatekeeper 가 앱과 dmg 를 Notarized Developer ID 로
받아들이는지 본다. 브라우저로 받은 dmg 의 앱도 인터넷에서 받은 앱이라는 확인 한 번으로 열린다.

**Team ID 가 다른 인증서로 바꾸면 모든 플레이어가 마이크 권한을 다시 받는다.** TCC 는 마이크 허용을 앱 서명의 designated
requirement 에 묶어 기억한다. 자체 서명 인증서에서 Developer ID 로 넘어간 0.1.22 에서 모든 macOS 플레이어가 한 번
다시 받는다. Developer ID 서명의 requirement 는 인증서 하나가 아니라 Apple 이 발급했다는 것과 Team ID 에 묶이므로,
인증서가 만료(2028-01-04)되기 전에 같은 Team ID 로 다시 발급해 바꾸면 허용은 남는다. Team ID 가 바뀌면
`release.yml` 과 `smoke.yml` 의 `DEVELOPER_TEAM_ID` 를 함께 바꾼다.

**0.1.22 이후에 0.1.21 이하로 Rollback 하면 서명이 다시 바뀐다.** 그 판들은 자체 서명 인증서로 서명돼 있어, 내려갈 때와
고친 판으로 다시 올라올 때 모든 macOS 플레이어가 마이크 권한을 한 번씩 다시 받고, 저장된 계정을 읽을 때 keychain 암호를
물을 수 있다. 그동안 웹에서 받는 dmg 도 notarize 되지 않은 판이라 Gatekeeper 경고가 다시 뜬다. 그 경계를 넘는 Rollback 은
고친 판을 곧바로 낼 수 없을 때만 쓴다.

**0.1.22~0.1.24 로 Rollback 해도 웹에서 새로 받는 dmg 는 막힌다.** 이 판들은 앱만 notarize 되고 dmg 는 서명만 된 판이라,
그 dmg 에는 ticket 이 없어 Gatekeeper 가 받아들이지 않는다. 이미 설치한 사람의 자동 업데이트는 dmg 가 아니라
`HyperFarm.app.tar.gz` 를 받으므로 영향이 없다. 서명은 그대로라 마이크 권한도 다시 묻지 않는다.

Windows 코드 서명은 아직 없다. SmartScreen 은 "추가 정보" → "실행" 으로 넘어가지만, 스마트 앱 컨트롤이 켜진 PC 는
서명되지 않은 실행 파일을 넘길 길 없이 막는다. 그 PC 에서 쓰려면 Windows 보안의 앱 및 브라우저 컨트롤에서 스마트
앱 컨트롤을 꺼야 하고, Windows 판에 따라 한 번 끄면 Windows 를 초기화하기 전에는 다시 켜지 않는다. 신뢰받는 CA 의 코드
서명 인증서로 서명해야 풀린다.

## Privacy

This program does not send any information to other networked systems except what is needed to sign the player in and
start the game they asked to play, a summary of each game crash unless the player turns that off, and a crash report the
player chooses to send:

- **Microsoft, Xbox Live and Minecraft services** receive the player's sign-in to obtain a Minecraft session, as every
  Minecraft launcher does. The Microsoft refresh token is stored only in the operating system's credential store on the
  player's computer.
- **hyperf.kr** receives the one-time launch ticket from the website's "Start game" button, to learn which account the
  player signed in with on the website, and serves the player's skin head shown in the launcher window.
- **hyperf.kr and Mojang's session server** receive a crash report only when the player presses 보고하기 on the crash
  screen. To prove which account it comes from, the launcher asks hyperf.kr for a one-time code with the player's
  Minecraft name and hands that code with the player's Minecraft session to `sessionserver.mojang.com`, the same way
  the game joins a server. hyperf.kr then receives the name, the code and the report: the crash's random id, the
  launcher and Minecraft versions, the operating system, the exit code, the crash report's file name and summary lines
  with home folders removed, the file names of the jar files in the mods folder that the launcher did not install, and
  the note the player typed. It becomes a support ticket that HyperFarm staff answer.
  The Minecraft session is sent only to Mojang.
- **Mojang, Fabric, Modrinth and pack.hyperf.kr** serve the game, mod and update files. The launcher downloads them
  without sending account data.
- **Discord**, if it is running on the player's computer, is told over its local connection that the player is playing,
  with the start time, and, as the HyperFarm server tells the HyperFarm mod, where the player is in the game (a town
  channel or an island) and the name and level of the player's own island, so that it can show this on the player's
  profile. Nothing is sent when Discord is not running. Players turn this off with the 디스코드 활동 표시 switch in the
  launcher's settings; it takes effect the next time the game starts.
- **HyperFarm's crash server**, named by `crashReportDsn` in the pack manifest, receives a summary when the game exits
  with an error: the exit code; the file names of the jar files in the mods folder that the launcher did not install,
  and how many there are; the description, the exception, the id of the mod the error names and the first stack frame
  outside Java, Fabric Loader and Mixin from the game's crash report, and
  when the game did not finish shutting down, the name, state and top stack frame of each thread that kept it running;
  the error line, its detail line (the `Native memory allocation` line when memory ran out, the line after the error
  for an internal error), the problematic frame and the method name of the first Java frame from the JVM's fatal error
  log, and when memory ran out, its lines on the computer's memory, page file and the game's own memory use; or, when a
  mod stops the game during start-up, the first and innermost error lines, the mod id and up to 10 lines of the
  loader's error message from the game log, which carry the names and ids of the mods the message names and the path of
  the mods folder with the home folder removed, and that file's name; the operating system and its version, the CPU
  architecture, the computer's total memory, the memory the game was allowed to use, the graphics card vendor (on
  Windows), the graphics backend in `options.txt`, the HyperFarm mod version and the launcher version. They are sent
  under a random id the launcher makes for that crash.
  It does not receive the player's name, UUID or Xbox user id, the computer's name, chat, environment variables, the
  game's launch command or the rest of the report or log, and home folders, UUIDs and IP addresses found in the sent
  lines are removed first. Like any web server, it sees the connection the summary arrives over. Players turn this off
  with the 크래시 보고 switch in the launcher's settings, and nothing is sent while the pack manifest names no crash
  server.

Apart from these crash summaries, the launcher has no analytics or telemetry. The game itself connects to the
HyperFarm server, whose [privacy policy](https://hyperf.kr/privacy) applies there.

## 라이선스

코드는 [GPL-3.0](LICENSE), 로고·배경 그림·아이콘은 [CC BY 4.0](LICENSES/CC-BY-4.0.txt), 글꼴(Pretendard,
Paperlogy)은 [SIL Open Font License 1.1](LICENSES/OFL-1.1.txt) 이다. "하이퍼팜" 이름은 어느 라이선스로도 주지
않으므로 고친 빌드를 그 이름으로 배포하지 않는다. 자세한 것은 [NOTICE](NOTICE) 에 있다.
