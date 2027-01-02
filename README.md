# db-on-rust

**한국어** | [English](README.en.md)

Rust 기반 고성능 멀티 DBMS 클라이언트.

Rust와 비동기 런타임(Tokio)으로 구동되는 크로스플랫폼 멀티 데이터베이스 관리 도구입니다.

> [!WARNING]
> **AI로 작성된 코드입니다.** 이 프로젝트의 코드와 문서는 대부분 AI 코딩 도구로 작성되었습니다. 검증되지 않은 동작이나 결함이 있을 수 있으므로 사용에 주의하세요.
> - 운영(Production) DB에 연결하기 전에 개발·테스트 환경에서 충분히 확인하세요.
> - 데이터를 바꾸는 작업(그리드 편집 Apply, UPDATE/DELETE/DDL 실행) 전에는 백업을 권장합니다.
> - 이 소프트웨어는 있는 그대로(AS IS) 제공되며, 사용으로 인한 데이터 손실이나 장애에 대해 책임지지 않습니다.

- 📖 **사용 설명서**: [https://onionstar0325.github.io/db-on-rust/manual/](https://onionstar0325.github.io/db-on-rust/manual/) (인터넷 없이 보려면 Releases의 `db-on-rust-<버전>-manual.zip`)
- ⬇️ **내려받기**: [Releases](https://github.com/OnionStar0325/db-on-rust/releases/latest) (Windows, macOS, Linux)

---

## 🌟 주요 기능

### 1. 빠른 SQL 작성

테이블, 별칭 뒤의 컬럼, 키워드를 입력하는 대로 추천합니다. 이름 몇 글자만 치고 <kbd>Enter</kbd>로 골라 조인 쿼리를 완성하고 바로 실행합니다.

![자동 완성으로 테이블과 컬럼을 골라 조인 쿼리를 쓰고 실행하는 화면](docs/manual/video/readme-autocomplete.gif)

### 2. 쉬운 데이터 탐색

컬럼이 많은 결과에서는 <kbd>Ctrl</kbd>+<kbd>O</kbd>를 누르고 이름 일부를 입력해 원하는 컬럼으로 바로 이동합니다.

![결과 그리드에서 컬럼 이름 일부를 입력해 멀리 있는 컬럼으로 이동하는 화면](docs/manual/video/readme-goto-column.gif)

JSON View는 선택한 행을 JSON으로 펼쳐 보여 주고, 키워드나 정규식으로 거릅니다. 찾은 줄을 누르면 그리드도 그 컬럼으로 이동합니다.

![JSON View에서 키워드와 정규식으로 값을 찾고, 찾은 줄을 눌러 그리드의 컬럼으로 이동하는 화면](docs/manual/video/readme-json-search.gif)

### 3. 쉬운 업데이트

그리드에서 셀을 고치면 실행할 `UPDATE` 문이 바로 만들어집니다. 문장을 확인하고 **Apply**를 눌러 DB에 적용합니다.

![결과 그리드에서 셀 두 개를 고치고 UPDATE 문을 확인한 뒤 DB에 적용하는 화면](docs/manual/video/grid-edit.gif)

### 4. 레코드 비교

행을 여러 개 고르고 <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd>를 누르면 나란히 놓고 다른 값을 강조합니다. 다른 컬럼만 모아 보거나 JSON으로 비교할 수도 있습니다.

![행 세 개를 골라 나란히 비교하고 다른 컬럼만 모아 보는 화면](docs/manual/video/readme-row-compare.gif)

### 5. 멀티 DB 실행 및 비교

쿼리 하나를 여러 DB에서 함께 실행하고 결과를 한 그리드에 모아 봅니다. **차이**를 누르면 기준 DB와 값이 다르거나 한쪽에만 있는 행만 보여 줍니다.

![운영, 스테이징, 개발 DB에서 같은 쿼리를 실행해 한 그리드로 보고 차이만 골라 보는 화면](docs/manual/video/readme-multi-db.gif)

### 전체 기능

1. **Multi-Database 지원 & 유연한 확장성**
   - Oracle, Microsoft SQL Server, MySQL / MariaDB, PostgreSQL, SQLite 기본 지원.
   - 암호화 SQLite DB 열기 (SQLite3 Multiple Ciphers: SQLCipher, ChaCha20, AES, RC4, Ascon, AEGIS).
   - `DbConnection`, `SchemaProvider`, `DbDriver` 트레이트(Trait) 기반의 확장 가능한(플러그인형) 아키텍처.
2. **동적 변수 바인딩 (Variable Binding)**
   - 콜론(`:var`), 달러(`$var`, `$1`) 기본 지원.
   - 사용자 정의 패턴(MyBatis `#{var}`, 템플릿 `${var}`, 커스텀 정규식) 등록 지원.
   - DBMS별 플레이스홀더(`$1`, `@p1`, `?` 등) 자동 변환, 바인딩 파라미터로 전달해 SQL 인젝션(Injection) 방지.
3. **초고속 자동 완성 (Fast Auto-completion)**
   - 인메모리 **Trie(Prefix Tree)** 인덱스로 입력 즉시 추천.
   - ANSI SQL 키워드, 함수, 연결된 DB의 스키마/테이블/뷰/컬럼 메타데이터 실시간 캐싱.
4. **멀티 커넥션 & 동시 쿼리 병렬 수행**
   - 여러 DB 인스턴스의 연결 세션을 독립적으로 관리.
   - `ParallelQueryExecutor`로 여러 DB에 쿼리를 동시에 실행하고 결과를 취합.
   - `CancellationToken` 기반 즉시 쿼리 취소(Cancel) 인터럽트 지원.
5. **그리드 직접 편집 및 SQL 생성·반영 (Apply)**
   - 그리드 상에서 수정/추가/삭제된 셀 추적 (`Dirty Tracking`).
   - 기본 키(PK)와 낙관적 락(Optimistic Concurrency Control)을 기반으로 안전한 `UPDATE` / `INSERT` / `DELETE` 문 생성.
   - 실행 전 Dry-Run(Diff 미리보기) 제공.
6. **데이터 그리드 JSON View**
   - JSON/JSONB 컬럼 및 JSON 형식 문자열 자동 감지.
   - 트리 형태(Collapsible Tree View), JSONPath 검색, 포맷팅 및 복사 기능.
7. **운영 / 개발 환경별 편집기 색상 지정 & 안전 장치**
   - `Production` (빨강), `Staging` (주황), `Development` (초록), `Local` (회색) 환경 프로필.
   - 상단 탭, 에디터 상단 안쪽 강조 빛(글로우), 상태 표시줄에 환경 색상을 항상 표시.
   - 운영 환경에서 데이터를 바꾸거나 지우는 DML/DDL(`UPDATE`, `DELETE`, `DROP` 등)은 실행 전에 확인 창을 표시.
8. **내장 SQL 포맷터 (SQL Formatter)**
   - 키워드 대문자 통일(MySQL·SQL Server의 테이블·컬럼 이름은 쓴 그대로 유지), 주요 절(SELECT, FROM, WHERE, JOIN 등) 줄바꿈 및 들여쓰기 자동 정렬.
9. **멀티 OS 지원 (Cross-Platform)**
   - Windows, macOS (Intel & Apple Silicon), Linux 네이티브 빌드.

---

## 📂 프로젝트 구조

```text
db-on-rust/
├── Cargo.toml                    # Cargo 워크스페이스 정의
├── README.md                     # 프로젝트 개요 및 가이드 (한국어)
├── README.en.md                  # 프로젝트 개요 및 가이드 (영문)
├── docs/                         # 상세 기술 문서
│   ├── manual/                   # 사용 설명서 (GitHub Pages로 배포)
│   ├── ARCHITECTURE.md           # 전체 시스템 아키텍처 및 계층 설계
│   ├── DATABASE_DRIVERS.md       # 드라이버 구현 및 확장 가이드
│   ├── ADDING_A_DRIVER.md        # 새 드라이버 추가 절차
│   ├── FEATURES_GUIDE.md         # 핵심 기능별 상세 구현 명세
│   └── MANUAL_GUIDE.md           # 사용 설명서 작성 가이드 (버전 표시·버전 기록 포함)
├── frontend/                     # 웹 UI (React + Monaco 에디터, Vite)
├── scripts/                      # 웹/데스크톱 빌드, 오프라인 설명서 스크립트
├── crates/
│   ├── db-core/                  # 공통 데이터 모델, 트레이트, 엔진
│   │   ├── src/traits.rs         # DbConnection, SchemaProvider
│   │   ├── src/model.rs          # QueryResult, ColumnMeta, DataValue
│   │   ├── src/binder.rs         # 정규식 기반 변수 바인딩 파서
│   │   ├── src/diff.rs           # 그리드 변경분 → SQL 생성기
│   │   ├── src/autocomplete.rs   # 인메모리 Trie 자동 완성 인덱스
│   │   └── src/env.rs            # 운영/개발 환경 프로필 및 색상
│   ├── db-drivers/               # 드라이버 구현체 및 병렬 실행기
│   │   ├── src/factory.rs        # 드라이버 팩토리 & ParallelQueryExecutor
│   │   ├── src/sqlite.rs         # SQLite 드라이버
│   │   ├── src/postgres.rs       # PostgreSQL 드라이버
│   │   ├── src/mysql.rs          # MySQL 드라이버
│   │   ├── src/mssql.rs          # MSSQL 드라이버
│   │   └── src/oracle.rs         # Oracle 드라이버
│   ├── db-formatter/             # SQL 포맷터 엔진
│   ├── db-server/                # HTTP API 서버 (UI 내장, 웹 빌드)
│   ├── db-desktop/               # 데스크톱 앱 (네이티브 창 + 같은 서버)
│   ├── os-verify/                # OS 계정 확인 창 (Windows Hello, Touch ID, polkit)
│   └── db-cli/                   # 데모 및 코어 엔진 검증용 CLI
```

---

## 🚀 빠른 시작

### 1) UI 웹 클라이언트 실행 (Rust 백엔드 + 프런트엔드 연동)
```bash
# 프런트엔드 빌드 (최초 1회 또는 UI 수정 시)
cd frontend
npm install
npm run build
cd ..

# Rust 통합 서버 실행 (포트 8080)
cargo run -p db-server
```
실행 후 웹 브라우저에서 `http://127.0.0.1:8080`에 접속하면 바로 웹 UI(에디터, 그리드, JSON View, 멀티 DB 실행 등)를 사용할 수 있습니다.

---

### 2) 개발 모드 (Vite HMR + Rust API)
```bash
# 터미널 1: Rust 백엔드 API 서버 실행
cargo run -p db-server

# 터미널 2: 프런트엔드 Vite 핫 리로드 실행
cd frontend
npm run dev
# 브라우저 http://localhost:3000 접속
```

---

### 3) 단위 테스트 및 CLI 데모
```bash
# 전체 Rust 단위 테스트 실행
cargo test

# 코어 기능 시연 데모 CLI 실행
cargo run -p db-cli
```

---

## 🏗️ 빌드 모드

같은 서버(`crates/db-server`)와 UI(`frontend`)를 두 가지 형태로 빌드합니다. 두 빌드 모두 **UI를 실행 파일에 내장**하므로 파일 하나만 배포하면 됩니다.

| | 웹 빌드 | 데스크톱 앱 빌드 |
|---|---|---|
| 크레이트 | `db-server` | `db-desktop` |
| 형태 | HTTP 서버 (브라우저로 접속) | 네이티브 창 안에 같은 서버 + UI |
| 빌드 | `scripts/build-web.ps1` (`.sh`) | `scripts/build-desktop.ps1` (`.sh`) |
| 결과 | `release/web/db-server(.exe)` | `release/desktop/db-on-rust(.exe)` |
| 포트 | 기본 `127.0.0.1:8080` (`--port`) | 시작할 때마다 임의의 빈 포트 (외부 접근 불가) |
| 데이터 폴더 | `./data` (`--data-dir`, `DBTOOL_DATA_DIR`) | 사용자 데이터 폴더 (`%APPDATA%\DbTool` 등, `DBTOOL_DATA_DIR`로 변경) |
| 요구 사항 | 없음 | Windows: WebView2 런타임(Windows 11 기본 포함) / Linux: webkit2gtk |

```
# 웹 빌드 실행
release/web/db-server.exe --port 8080        # 옵션: --host, --port, --data-dir, --static-dir, --allow-remote

# 데스크톱 앱 실행
release/desktop/db-on-rust.exe
```

- **보안**: 서버는 자체 로그인이 없고 등록된 접속 정보로 SQL을 실행합니다. 그래서 기본값은 로컬 PC(루프백 주소 `127.0.0.1`)에서 들어오는 접속만 허용하고, 다른 주소에 바인딩하려면 `--allow-remote`(또는 `DBTOOL_ALLOW_REMOTE=1`)를 명시해야 합니다(인증 프록시/VPN 뒤에서만 사용). 모든 요청은 `Host`/`Origin`을 검사해 다른 웹사이트에서 로컬 API를 호출하거나 DNS 리바인딩으로 접근하는 것을 막습니다.
- **Oracle**: Oracle Instant Client 폴더(`instantclient*`)를 실행 파일 옆에 두면 자동으로 PATH에 추가됩니다.
- **개발 모드**: `cargo run -p db-server` + `cd frontend && npm run dev` (Vite가 `/api`를 8080으로 프록시). 디버그 빌드는 UI를 파일 시스템에서 읽으므로 프런트엔드를 다시 빌드하면 바로 반영됩니다.
- 데스크톱 앱(`db-desktop`)은 WebView 의존성 때문에 `cargo build` / `cargo test`의 기본 빌드 대상에서 제외되어 있습니다. 데스크톱 앱은 `cargo build -p db-desktop`으로 빌드합니다.

### 접속 정보와 스키마 캐시 저장

데스크톱 앱은 기본으로, 웹 빌드는 `--persist`(또는 `DBTOOL_PERSIST=1`)를 줄 때 데이터 폴더에 파일로 저장합니다.

```
<데이터 폴더>/
  connections.json          접속 목록 (비밀번호를 뺀 URL)
  cache/<접속 id>.json       접속별 스키마 오브젝트 캐시
  cache/<접속 id>.usage      자동 완성 선택 빈도 가중치
  history/<접속 id>.jsonl    실행 기록 (접속마다 최근 1000건)
  client-state.json         탭 목록·설정 등 화면 상태
  tabs/<탭 id>.sql           탭마다 따로 저장한 SQL
```

- **비밀번호**는 파일이 아니라 OS 자격 증명 저장소(Windows 자격 증명 관리자 / macOS 키체인 / Linux Secret Service)에 접속 id를 키로 보관합니다. 저장소에서 찾지 못하면 비밀번호 없이 불러오고 ⚠로 표시하니, 접속 편집에서 다시 입력하세요.
- 접속의 **비밀번호 저장**을 체크하지 않으면(새 접속의 기본값) 비밀번호를 어디에도 저장하지 않고, 접속할 때 입력받아 앱을 닫을 때까지만 메모리에 둡니다.
- **저장된 비밀번호 보기**(데스크톱 앱): 접속 편집 창의 비밀번호 칸에서 눈 모양 버튼을 누르면 OS가 계정을 확인한 뒤 비밀번호를 보여 줍니다. Windows는 Windows Hello(설정하지 않았으면 계정 암호), macOS는 Touch ID 또는 로그인 암호, Linux는 polkit으로 현재 사용자의 암호를 확인합니다. 한 번 확인하면 접속 편집 창을 닫을 때까지 다시 묻지 않습니다. 웹 빌드에서는 볼 수 없습니다.
- **Linux에서 비밀번호 보기 준비**: polkit은 관리자가 설치한 정책 파일이 있어야 계정을 확인합니다. 내려받은 압축 파일(직접 빌드했으면 `release/desktop`)의 정책 파일을 한 번 설치하세요. 설치하지 않으면 비밀번호 보기와 비밀번호 포함 내보내기만 거절되고, 다른 기능은 그대로 쓸 수 있습니다.
  ```bash
  sudo install -m 644 io.github.onionstar0325.db-on-rust.policy /usr/share/polkit-1/actions/
  ```
- **캐시**는 시작할 때 파일에서 바로 복원합니다(트리/자동완성이 즉시 동작). 자동 갱신은 없고, 스키마 캐시 관리 창에서 갱신하거나 DDL을 실행하면 갱신됩니다. 비밀번호만 바꾸면 같은 DB이므로 캐시를 유지합니다.
- **설정 > 저장소**: 저장 위치 표시와 폴더 열기(데스크톱), 접속 내보내기/가져오기(비밀번호 포함은 선택, 평문. 데스크톱 앱에서만 되고 내보낼 때마다 계정을 확인), 저장된 캐시 파일 목록·삭제.
- 접속 파일이 손상되면 `connections.json.bad`로 백업하고 빈 접속 목록으로 시작합니다. 파일을 저장할 때는 임시 파일에 먼저 기록한 뒤 교체하므로, 중간에 종료되어도 기존 파일이 깨지지 않습니다.

---

## 📄 라이선스

[MIT](LICENSE-MIT) 또는 [Apache-2.0](LICENSE-APACHE) 중 원하는 쪽을 골라 쓸 수 있습니다. `vendor/`의 외부 라이브러리는 각 폴더의 라이선스를 따릅니다.
