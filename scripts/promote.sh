#!/usr/bin/env bash
# 판별 경로에 남긴 것을 웹 단추·updater·런처가 보는 고정 이름으로 올린다. 되돌리기도 옛 판을 다시 올리는 것이다.
#   scripts/promote.sh launcher <판>               releases/<판>/ → HyperFarm.dmg, HyperFarm-setup.exe, latest.json
#   scripts/promote.sh pack prod <커밋 SHA>        packs/<SHA>.json → manifest.json
#   scripts/promote.sh pack dev|staging <커밋 SHA> packs/<SHA>.json + pack/targets.json → <환경>/manifest.json
set -euo pipefail

usage="usage: scripts/promote.sh launcher <version> | pack dev|staging|prod <commit>"
kind="${1:?$usage}"
: "${R2:?}" "${ENDPOINT:?}"

copy() {
    aws s3 cp "$R2/$1" "$R2/$2" --endpoint-url "$ENDPOINT" --only-show-errors \
        --metadata-directive REPLACE --cache-control "no-cache" --content-type "$3"
}
exists() {
    aws s3 ls "$R2/$1" --endpoint-url "$ENDPOINT" >/dev/null || {
        echo "$1 is not published" >&2
        exit 1
    }
}

case "$kind" in
    launcher)
        version="${2:?$usage}"
        exists "releases/$version/latest.json"
        copy "releases/$version/HyperFarm.dmg" HyperFarm.dmg application/x-apple-diskimage
        copy "releases/$version/HyperFarm-setup.exe" HyperFarm-setup.exe application/vnd.microsoft.portable-executable
        # 설치 파일을 먼저 올려야 updater 가 아직 없는 판을 받으려다 실패하지 않는다
        copy "releases/$version/latest.json" latest.json application/json
        echo "promoted launcher $version"
        ;;
    pack)
        target="${2:?$usage}"
        commit="${3:?$usage}"
        [[ "$commit" =~ ^[0-9a-f]{40}$ ]] || {
            echo "not a full commit SHA: $commit" >&2
            exit 1
        }
        exists "packs/$commit.json"
        case "$target" in
            prod) copy "packs/$commit.json" manifest.json application/json ;;
            dev | staging)
                # 그대로 올리면 dev 의 팩으로 켠 게임이 운영 서버(hyperf.kr)에 접속한다
                targets="$(dirname "$0")/../pack/targets.json"
                work=$(mktemp -d)
                trap 'rm -rf "$work"' EXIT
                aws s3 cp "$R2/packs/$commit.json" "$work/archived.json" --endpoint-url "$ENDPOINT" --only-show-errors
                jq --exit-status --arg target "$target" --slurpfile targets "$targets" \
                    '. + ($targets[0][$target] // error("no such target"))' "$work/archived.json" > "$work/manifest.json"
                aws s3 cp "$work/manifest.json" "$R2/$target/manifest.json" --endpoint-url "$ENDPOINT" --only-show-errors \
                    --cache-control "no-cache" --content-type application/json
                ;;
            *)
                echo "unknown target: $target" >&2
                exit 1
                ;;
        esac
        echo "promoted pack $commit to $target"
        ;;
    *)
        echo "unknown kind: $kind" >&2
        exit 1
        ;;
esac
