#!/usr/bin/env bash
# 데스크톱 앱 빌드: 프런트엔드를 빌드해서 내장한 네이티브 창 앱(db-on-rust)을 만든다.
# 결과: release/desktop/db-on-rust
# Linux 는 webkit2gtk 개발 패키지가 필요하다 (예: apt install libwebkit2gtk-4.1-dev libgtk-3-dev).
set -euo pipefail
cd "$(dirname "$0")/.."

(cd frontend && { [ -d node_modules ] || npm ci; } && npm run build)
cargo build --release -p db-desktop

mkdir -p release/desktop
cp target/release/db-on-rust release/desktop/
# Linux: 저장된 비밀번호를 볼 때 쓰는 polkit 정책 파일 (설치 방법은 README)
if [ "$(uname)" = "Linux" ]; then cp crates/os-verify/linux/*.policy release/desktop/; fi
echo "OK -> release/desktop/db-on-rust"
