# 핵심 기능 명세 및 사용자 가이드 (Features Guide)

본 문서는 DBMS 접속 도구의 주요 기능 명세와 동작 원리를 상세히 설명합니다.

---

## 1. 변수 바인딩 엔진 (Variable Binding)

### 1.1 기본 바인딩 문법
* **콜론 스타일**: `:user_id`, `:order_status` (Oracle, SQLite 등)
* **달러 스타일**: `$dept_id`, `$1` (PostgreSQL 등)

### 1.2 사용자 지정 패턴 (정규식 지원)
애플리케이션 설정 파일 또는 UI에서 정규식을 지정하여 원하는 바인딩 문법을 추가할 수 있습니다:
* **MyBatis 스타일**: `add_mybatis_pattern()` ➔ `#{orderNo}`
* **Template Literal 스타일**: `add_template_pattern()` ➔ `${deptCode}`
* **커스텀 정규식 등록**:
  ```rust
  binder.add_custom_pattern("custom_prefix", r"@@(?P<name>[a-zA-Z_][a-zA-Z0-9_]*)")?;
  ```

### 1.3 파라미터 프롬프트 및 SQL 치환
1. 쿼리 실행 시 `extract_variables()`를 통해 정의된 모든 변수 목록 추출.
2. 미할당된 변수가 있는 경우 UI에서 **파라미터 입력 다이얼로그**를 팝업.
3. 입력된 파라미터는 연결된 DBMS의 네이티브 플레이스홀더(`$1`, `@p1`, `?` 등)로 자동 변환되어 안전하게 실행(SQL Injection 완전 방지).

---

## 2. 데이터 그리드 인라인 편집 & 역생성 (Apply)

사용자가 데이터 그리드에서 셀 값을 직접 편집하면, [Apply] 실행 시 안전한 DML SQL을 역생성합니다.

### 2.1 낙관적 락(Optimistic Lock) 기반 UPDATE
PK가 존재하는 경우 변경 전 값과의 충돌을 방지하기 위해 다음과 같이 쿼리가 생성됩니다:
```sql
UPDATE "public"."users"
SET "email" = 'updated@test.com', "extra_info" = '{"theme":"dark"}'
WHERE "user_id" = 1001;
```

### 2.2 PK가 없는 테이블의 안전장치
PK가 없는 경우, 원치 않는 행이 일괄 갱신되는 참사를 방지하기 위해 **모든 기존 셀의 원본 값을 `WHERE` 절에 포함**하여 단일 행 일치를 검증합니다:
```sql
UPDATE "logs"
SET "message" = 'New Log'
WHERE "timestamp" = '2026-11-10 12:00:00' AND "level" = 'INFO' AND "message" = 'Old Log';
```

### 2.3 Dry-Run (미리보기)
[Apply] 클릭 시 곧바로 DB에 반영하지 않고, 실행될 SQL 목록과 행 변경 요약(Diff Modal)을 제공하여 사용자의 확인을 거칩니다.

---

## 3. 데이터 그리드 JSON View

* **자동 감지**: 컬럼 타입이 `JSON`, `JSONB`이거나 문자열 셀이 유효한 JSON 포맷인 경우 셀 내부에 `[JSON View]` 뱃지 표시.
* **뷰어 인터페이스**:
  - 접기/펼치기가 가능한 계층형 트리 뷰.
  - JSON Path 검색 필터 (`$.user.profile.roles[0]`).
  - 정렬 및 인덴트 포맷팅(Beautify), 압축(Minify) 및 클립보드 원클릭 복사.

---

## 4. 초고속 자동 완성 (Fast Auto-completion)

* **인메모리 Trie (Prefix Tree) 기반**:
  - 10,000개 이상의 테이블과 컬럼이 존재해도 검색 지연 시간은 5ms 미만 유지.
  - 키워드(SELECT, FROM, JOIN...), 내장 함수(COUNT, NOW...), DB 오브젝트를 동시 색인.
* **컨텍스트 인식**:
  - `FROM`, `JOIN` 뒤: 테이블/뷰 목록 우선 정렬.
  - `SELECT`, `WHERE`, `ORDER BY` 뒤: 쿼리에 사용된 테이블의 컬럼 목록 우선 정렬.
* **DB별 내장 함수**:
  - 공식 문서에 맞춘 자료 한 벌(`crates/db-core/builtins/*.json`)을 자동 완성, 인자 도움말, 마우스 설명, 글자 색, 오류 검사가 함께 사용.
  - 인자 모양과 설명(한국어·영어), 필요한 버전, 폐기 여부, 공식 문서 링크 표시.

---

## 5. 운영 / 개발 환경 프로필 색상 지정

### 5.1 환경별 테마 프리셋
* **Production**: `#E53935` (강렬한 레드) - DML/DDL 안전 잠금(2단계 확인) 기본 활성화.
* **Staging**: `#FB8C00` (경고 앰버/오렌지).
* **Development**: `#43A047` (안전한 그린).
* **Local**: `#1E88E5` (블루/그레이).
* **Custom**: 사용자 지정 색상 및 명칭 지정 가능.

### 5.2 UI 시각적 피드백
* 에디터 상단 탭 헤더 색상 뱃지 표시.
* 에디터 테두리에 미세한 글로우(Glow) 효과 적용.
* 상태 표시줄(Status Bar)에 영구적인 환경 라벨 노출.
* **안전 잠금(Safety Guard)**: `Production` 세션에서 `UPDATE`, `DELETE`, `DROP`, `TRUNCATE` 구문 실행 시 반드시 모달 경고창을 확인해야 실행 허용.

---

## 6. 멀티 DB 동시 비동기 쿼리

* `ParallelQueryExecutor`를 통해 여러 커넥션 탭에 각각 쿼리를 분배하고 병렬 실행.
* 각 쿼리는 독립된 `Tokio Worker` 및 `CancellationToken`을 보유하여, 하나의 쿼리가 느리거나 멈춰도 다른 DB의 쿼리 수행에 영향을 주지 않으며 개별 중단 가능.
* **한 그리드**: 대상들의 컬럼을 이름으로 맞춤. 대소문자는 구분하지 않고, 한 결과에 대소문자만 다른 이름이 함께 있으면 그 이름만 구분 (`frontend/src/utils/multiMerge.ts`).
* **차이 보기**: 받은 결과를 기준 DB와 키로 맞춰 값 다름·누락·추가만 표시 (`frontend/src/utils/multiDiff.ts`). DB당 50,000행까지 비교. 컬럼 이름은 한 그리드와 같은 규칙으로 맞춤.
