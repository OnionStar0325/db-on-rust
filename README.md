# Rust 기반 고성능 멀티 DBMS 클라이언트

Rust와 비동기 런타임(Tokio)으로 구동되는 크로스플랫폼 멀티 데이터베이스 관리 도구입니다.

---

## 🌟 주요 기능

1. **Multi-Database 지원 & 유연한 확장성**
   - Oracle, Microsoft SQL Server, MySQL / MariaDB, PostgreSQL, SQLite 기본 지원.
   - `DbConnection`, `SchemaProvider`, `DbDriver` Trait 기반의 플러그인 가능한 아키텍처.
2. **동적 변수 바인딩 (Variable Binding)**
   - 콜론(`:var`), 달러(`$var`, `$1`) 기본 지원.
   - 사용자 정의 패턴(MyBatis `#{var}`, 템플릿 `${var}`, 커스텀 정규식) 등록 지원.
   - DBMS별 플레이스홀더(`$1`, `@p1`, `?` 등) 자동 변환 및 SQL Injection 차단.
3. **초고속 자동 완성 (Fast Auto-completion)**
   - 인메모리 **Trie(Prefix Tree)** 인덱스를 통한 5ms 이내 즉각 추천.
   - ANSI SQL 키워드, 함수, 연결된 DB의 스키마/테이블/뷰/컬럼 메타데이터 실시간 캐싱.
4. **멀티 커넥션 & 동시 쿼리 병렬 수행**
   - 여러 DB 인스턴스에 대한 연결 세션을 독립 관리.
   - `ParallelQueryExecutor`를 통한 다중 DB 동시 쿼리 발송 및 결과 집계.
   - `CancellationToken` 기반 즉시 쿼리 취소(Cancel) 인터럽트 지원.
5. **데이터 그리드 인라인 편집 & 역생성 (Apply)**
   - 그리드 상에서 수정/추가/삭제된 셀 추적 (`Dirty Tracking`).
   - 기본 키(Primary Key) 및 낙관적 락(Optimistic Concurrency Control) 기반 안전한 `UPDATE / INSERT / DELETE` SQL 역생성.
   - 실행 전 Dry-Run(Diff 미리보기) 제공.
6. **데이터 그리드 JSON View**
   - JSON / JSONB 및 복합 텍스트 자동 감지.
   - 트리 형태(Collapsible Tree View), JSONPath 검색, 포맷팅 및 복사 기능.
7. **운영 / 개발 환경별 편집기 색상 지정 & 안전 장치**
   - `Production` (Red), `Staging` (Orange), `Development` (Green), `Local` (Blue) 환경 프로필.
   - 상단 탭, 테두리 글로우, 상태 표시줄에 환경 색상 인디케이터 상시 노출.
   - 운영 환경 대상 파괴적 DML/DDL(`UPDATE`, `DELETE`, `DROP` 등) 실행 시 강제 2단계 확인 팝업.
8. **내장 SQL 포맷터 (SQL Formatter)**
   - 대/소문자 통일, 주요 절(SELECT, FROM, WHERE, JOIN 등) 줄바꿈 및 들여쓰기 자동 정렬.
9. **멀티 OS 지원 (Cross-Platform)**
   - Windows, macOS (Intel & Apple Silicon), Linux 네이티브 빌드.

---

## 📂 프로젝트 구조

```text
db-on-rust/
├── Cargo.toml                    # Cargo 워크스페이스 정의
├── README.md                     # 프로젝트 개요 및 가이드
├── docs/                         # 상세 기술 문서
│   ├── ARCHITECTURE.md           # 전체 시스템 아키텍처 및 계층 설계
│   ├── DATABASE_DRIVERS.md       # 드라이버 구현 및 확장 가이드
│   └── FEATURES_GUIDE.md         # 핵심 기능별 상세 구현 명세
├── crates/
│   ├── db-core/                  # 공통 데이터 모델, 트레이트, 엔진
│   │   ├── src/traits.rs         # DbConnection, SchemaProvider
│   │   ├── src/model.rs          # QueryResult, ColumnMeta, DataValue
│   │   ├── src/binder.rs         # 정규식 기반 변수 바인딩 파서
│   │   ├── src/diff.rs           # 그리드 편집 ➔ SQL Reverse 생성기
│   │   ├── src/autocomplete.rs   # 인메모리 Trie 자동완성 색인기
│   │   └── src/env.rs            # 운영/개발 환경 프로필 및 색상
│   ├── db-drivers/               # 드라이버 구현체 및 병렬 실행기
│   │   ├── src/factory.rs        # 드라이버 팩토리 & ParallelQueryExecutor
│   │   ├── src/sqlite.rs         # SQLite 드라이버
│   │   ├── src/postgres.rs       # PostgreSQL 드라이버
│   │   ├── src/mysql.rs          # MySQL 드라이버
│   │   ├── src/mssql.rs          # MSSQL 드라이버
│   │   └── src/oracle.rs         # Oracle 드라이버
│   ├── db-formatter/             # SQL 포맷터 엔진
│   └── db-cli/                   # 데모 및 코어 엔진 검증용 CLI
```

---

## 🚀 빠른 시작

### 1) UI 웹 클라이언트 실행 (Rust 백엔드 + 프론트엔드 연동)
```bash
# 프론트엔드 빌드 (기본 1회)
cd frontend
npm install
npm run build
cd ..

# Rust 통합 서버 실행 (포트 8080)
cargo run -p db-server
```
실행 후 웹 브라우저에서 `http://127.0.0.1:8080`에 접속하면 즉시 DBMS 관리자 UI(에디터, 그리드, JSON View, 멀티 DB 실행 등)를 사용할 수 있습니다.

---

### 2) 개발 모드 (Vite HMR + Rust API)
```bash
# 터미널 1: Rust 백엔드 API 서버 실행
cargo run -p db-server

# 터미널 2: 프론트엔드 Vite 핫 리로드 실행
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
