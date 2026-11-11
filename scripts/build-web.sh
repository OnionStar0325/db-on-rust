#!/usr/bin/env bash
# 웹 빌드: 프런트엔드를 빌드해서 내장한 단일 서버 실행 파일(db-server)을 만든다.
# 결과: release/web/db-server
set -euo pipefail
cd "$(dirname "$0")/.."

(cd frontend && { [ -d node_modules ] || npm ci; } && npm run build)
cargo build --release -p db-server

mkdir -p release/web
cp target/release/db-server release/web/
echo "OK -> release/web/db-server"
