# 시스템 아키텍처 상세 문서 (System Architecture)

본 문서는 Rust 기반 고성능 멀티 DBMS 접속 도구의 전체 계층 구조와 구성 요소 간의 상호작용을 설명합니다.

---

## 1. 아키텍처 개요

본 프로젝트는 **고성능 데이터 처리와 메모리 안전성(Rust Core)** 및 **풍부하고 빠른 사용자 경험(Tauri Frontend)**을 결합한 3계층 아키텍처를 채택하고 있습니다.

```
+-------------------------------------------------------------------+
|               Frontend Layer (Tauri v2 + Web)                     |
|  - Monaco Editor (Syntax Highlight, Autocomplete UI, Formatter)   |
|  - Virtual Data Grid (수십만 행 가상 스크롤, Cell Inline Edit)     |
|  - JSON Tree Viewer & Visual Filter                               |
|  - Multi-DB Connection & Parallel Query Workspace Tabs             |
|  - Environment Badges (Prod: Red, Dev: Green 테마 Glow)           |
+-------------------------------------------------------------------+
                                 │
                                 │ Tauri IPC (JSON / Binary Stream)
                                 ▼
+-------------------------------------------------------------------+
|               Rust Core Engine (crates/db-core)                   |
|  - VariableBinder: :var, $var 및 Regex 기반 커스텀 룰 파서        |
|  - AutocompleteIndex: Prefix Trie & Fuzzy 색인기                  |
|  - SqlReverseGenerator: Grid Diff -> 낙관적 락 UPDATE/INSERT/DEL  |
|  - EnvironmentTheme & Safety Lock (운영환경 DML 강제 확인)        |
|  - SqlFormatter: AST/정규식 기반 쿼리 포맷터                      |
+-------------------------------------------------------------------+
                                 │
                                 ▼
+-------------------------------------------------------------------+
|               Driver Abstraction (crates/db-drivers)              |
|  - Traits: DbConnection, SchemaProvider, DbDriver                 |
|  - DriverFactory: DBMS별 인스턴스 주입                            |
|  - ParallelQueryExecutor: Tokio 비동기 병렬 태스크 실행           |
|  - CancellationToken: 즉각적인 쿼리 취소 인터럽트                 |
+-------------------------------------------------------------------+
                                 │
         ┌───────────────┬───────┴───────┬───────────────┐
         ▼               ▼               ▼               ▼
    PostgreSQL         MySQL           MSSQL          Oracle / SQLite
```

---

## 2. 레이어별 책임

### 2.1 Presentation Layer (Frontend)
- **Monaco Editor 통합**:
  - 구문 강조(Syntax Highlighting) 및 내장 SQL 언어 서비스 활용.
  - Rust 백엔드의 `AutocompleteIndex`로부터 전달받은 자동완성 목록(`CompletionItem`)을 Monaco CompletionProvider로 주입.
  - 변수 바인딩 패턴(`:var`, `$var`, `#{var}`) 토큰 하이라이트.
- **Virtual Data Grid**:
  - 수십만 행 데이터의 DOM 과부하를 막기 위해 가상 스크롤(Virtual Scrolling) 적용.
  - 셀 더블클릭 시 인라인 편집 가능. 편집된 셀은 배경색으로 시각적 구분(Dirty Indicator).
- **JSON Tree Viewer**:
  - 셀의 데이터 타입이 JSON/JSONB이거나 JSON 형식의 문자열일 경우, 클릭 시 우측 패널 또는 팝업 모달로 접기/펼치기 트리 뷰 제공.

### 2.2 Rust Core Engine (`db-core`)
- **타입 안전한 데이터 모델 (`DataValue`)**:
  - `Null`, `Bool`, `Int`, `Float`, `Text`, `Json`, `DateTime`, `Bytes(BLOB)`를 엄격하게 다루며 직렬화 지원.
- **파라미터 바인더 (`VariableBinder`)**:
  - SQL 문자열을 분석하여 미입력 변수를 사용자에게 질의할 수 있도록 목록화.
  - DB 드라이버 전송 시 각 엔진에 맞는 네이티브 플레이스홀더로 치환.
- **SQL 역생성기 (`SqlReverseGenerator`)**:
  - 프론트엔드에서 전달된 수정 내역(`RowDiff`)을 바탕으로 안전한 트랜잭션 SQL 스크립트 역생성.

### 2.3 Driver & Query Engine (`db-drivers`)
- **비동기 I/O (Tokio)**:
  - 장기 실행 쿼리가 애플리케이션의 UI나 다른 연결을 블로킹하지 않음.
- **동시 병렬 실행 (`ParallelQueryExecutor`)**:
  - 사용자가 선택한 여러 DB(예: 개발 DB와 운영 DB, 또는 서로 다른 DBMS)에 동시에 동일하거나 개별적인 쿼리를 던지고, 결과를 비동기로 스트리밍.
- **쿼리 인터럽트 (`CancellationToken`)**:
  - 쿼리 실행 취소 버튼 클릭 시 즉각 소켓 신호를 보내어 DB 엔진 레벨에서 쿼리를 즉시 중단.
