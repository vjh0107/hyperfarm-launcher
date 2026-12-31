# 기여하기

## 작업 흐름

main 에는 직접 올리지 않고 PR 로 들어옵니다. CI(`lint`, Linux·macOS·Windows `test`, `pack`)가 통과해야 머지되고,
머지는 squash 하나뿐이라 PR 제목과 설명이 main 의 커밋이 됩니다. 제목은 무엇이 달라지는지를 한 줄로 쓰고,
설명은 템플릿의 절을 채웁니다.

PR 에는 릴리스 노트의 분류가 되는 라벨을 하나 붙입니다 — `enhancement`, `bug`, `pack`(모드 구성),
`dependencies`. 노트에 남길 것이 없으면 `skip-changelog` 입니다.

## 리뷰

PR 의 새 head 마다 `pr-review.yml` 이 [CLAUDE.md](CLAUDE.md) 의 `## PR 리뷰` 를 기준으로 리뷰해 지적을 줄에 달고, 상태
댓글 하나를 고쳐 씁니다. 두 번째부터는 지난 리뷰 뒤로 바뀐 파일만 보고, 그때 나온 low 는 상태 댓글의 참고에만
적습니다. draft 에서는 돌지 않고 Ready 로 바꾸면 돕니다. draft 를 미리 보려면 Actions 의 **PR review** 를 PR
번호로 손으로 돌립니다. `dry-run` 으로 돌리면 PR 에 아무것도 쓰지 않고 올리려던 것과 사용량을 아티팩트에
남깁니다.

리뷰는 필수 검사가 아니어서 실패해도 머지를 막지 않습니다. 대신 main ruleset 이 스레드 resolve 를 요구하므로, 달린
지적에는 반영했으면 `반영 <SHA>`, 고치지 않으면 `고치지 않는다: <이유>` 를 답으로 달고 resolve 합니다. 다음 리뷰가
그 답을 읽고 되묻지 않습니다. 리뷰가 끝나기 전에 머지하면 지적을 받지 못하므로, 상태 댓글이 지금 head 를
가리키는지 보고 머지합니다.

저장소 secret `CLAUDE_CODE_OAUTH_TOKEN` 으로 돌고, 모델·effort·턴 상한은 저장소 변수 `REVIEW_MODEL`·
`REVIEW_EFFORT`·`REVIEW_MAX_TURNS` 로 바꿉니다. 바꾸기 전에는 같은 PR 을 `dry-run` 으로 돌려 사용량을 견줍니다.
fork 와 Dependabot 의 PR 에는 secrets 가 오지 않아 돌지 않습니다.

## 확인

```bash
pnpm build
cd src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

설치·실행 경로를 바꿨으면 실제로 게임을 받아 창이 뜨는지 봅니다. 처음에는 약 850MB 를 받습니다.

```bash
cd src-tauri && HYPERFARM_TEST_LIVE_HOME=/tmp/hyperfarm-live cargo test installs_and_opens -- --ignored
```

## 릴리스

```bash
scripts/set-version.sh 0.2.0
```

이 변경을 PR 로 머지한 뒤 main 에서 `v0.2.0` 태그를 올리면 `release.yml` 이 판을 대조하고, macOS·Windows 를
빌드해 GitHub Release 에 붙인 뒤 `pack.hyperf.kr/launcher/releases/0.2.0/` 에 남기고 그 판을 지금 판으로 올립니다.
웹의 받기 단추(`HyperFarm.dmg`, `HyperFarm-setup.exe`)와 updater(`latest.json`)가 보는 것은 그 고정 이름이고,
설치된 런처는 다음에 켜질 때 그 판으로 바뀝니다. 게시 job 은 `release` 환경에서만 돌고, 그 환경의 secrets 는
태그와 main 에서만 읽힙니다.

## 모드 구성

`pack/manifest.json` 이 main 에 들어오면 `pack.yml` 이 `pack/verify.py` 로 모든 모드와 쉐이더팩을 실제로 받아 크기와
sha512 를 대조하고, 맞으면 `packs/<커밋 SHA>.json` 으로 남깁니다. 머지만으로는 플레이어에게 나가지 않습니다. Kargo 의
`client` Warehouse 가 그 커밋을 Freight 로 만들고, 승격이 `promote-pack.yml` 을 불러 환경의 manifest 를 바꿉니다.

| Kargo stage | 승격 | 바뀌는 manifest |
|---|---|---|
| `client-dev` | 자동 | `https://pack.hyperf.kr/launcher/dev/manifest.json` |
| `client-staging` | 사람 | `https://pack.hyperf.kr/launcher/staging/manifest.json` |
| `client-prod` | 사람 | `https://pack.hyperf.kr/launcher/manifest.json` (플레이어의 다음 실행) |

모드와 쉐이더팩은 세 환경이 같고, dev·staging 에서는 `pack/targets.json` 이 접속 서버와 서버 리소스팩 주소만 바꿉니다.
dev 의 팩은 평소 쓰는 게임 폴더의 모드를 갈아 끼우지 않도록 폴더를 따로 두고 켭니다. dev 게임서버의 주소는 사내
주소라 이 저장소와 manifest 에 적지 않습니다.

```bash
HYPERFARM_PACK=https://pack.hyperf.kr/launcher/dev/manifest.json HYPERFARM_SERVER=<dev 프록시 주소> \
    HYPERFARM_HOME=/tmp/hyperfarm-dev pnpm tauri dev
```

구성을 바꾸는 법은 [README](README.md) 의 `## 모드 구성` 에 있습니다.

`pack.hyperf.kr` 에 올리는 jar 는 판이 든 새 이름으로만 올리고, 같은 이름을 덮어쓰지 않으며, 한 번 올린 내용이
바뀌지 않는다는 뜻으로 `Cache-Control: public, max-age=31536000, immutable` 을 붙입니다.

```bash
aws s3 cp hyperfarm-0.1.1.jar s3://<버킷>/mods/hyperfarm-0.1.1.jar --endpoint-url <R2 엔드포인트> \
    --cache-control "public, max-age=31536000, immutable"
```

원본에 `Cache-Control` 이 없으면 Cloudflare 엣지는 쿼리 없는 주소를 4시간(`max-age=14400`) 담아 둡니다. 2026-11-20 에
게임서버가 서버 리소스팩을 한 경로에 덮어쓰자 엣지는 GET 에 옛 판을, HEAD 에는 원본의 새 크기를 내주어 런처가 크기
불일치로 실행을 멈췄습니다. 새 이름은 엣지에 없는 주소라 처음부터 원본을 받습니다. `pack/verify.py` 는 우리 호스트의
파일을 `?v=<sha512 앞 16자>` 를 붙여 받아 엣지의 옛 판을 피하지만, 덮어쓰면 쿼리 없이 받는 옛 런처에는 엣지의 옛 판이
그대로 갑니다.

## 되돌리기

| 되돌릴 것 | 하는 일 | 일어나는 일 |
|---|---|---|
| 런처 | Actions 의 **Rollback** 을 되돌아갈 판(`0.1.1`)으로 돌립니다 | 고정 이름이 그 판을 가리키고, 설치된 런처는 다음에 켜질 때 그 판으로 내려갑니다 |
| 모드 구성 | Kargo 에서 옛 Freight 를 `client-prod` 에 다시 승격합니다 | `manifest.json` 이 그 판을 가리키고, 다음 실행에서 모드가 그 구성으로 맞춰집니다 |

Kargo 를 쓸 수 없으면 Actions 의 **Promote pack** 을 `prod` 와 그 manifest 의 main 커밋 SHA 로 손으로 돌립니다. Kargo 는
이것을 모르므로, 돌아온 뒤 같은 Freight 를 `client-prod` 에 승격해 맞춥니다.

0.1.21 이하는 Developer ID 이전의 자체 서명 판이라, 0.1.22 이후에 그 판으로 되돌리면 macOS 플레이어가 마이크 권한을
다시 허용하고 Gatekeeper 경고도 돌아옵니다. 0.1.22~0.1.24 는 dmg 가 notarize 되지 않은 판이라 그 판으로 되돌리면 웹에서
새로 받는 dmg 를 Gatekeeper 가 막습니다. 이미 설치한 런처의 자동 업데이트는 dmg 가 아니라 `HyperFarm.app.tar.gz` 를 받으므로
영향이 없습니다([README](README.md) 의 `## 배포`).

되돌린 뒤에는 원인을 고친 판을 새로 내야 합니다. main 에 남은 것을 고치지 않고 다음 판을 내면 같은 문제가 다시
나갑니다.
