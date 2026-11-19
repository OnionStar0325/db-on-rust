# 개선 과제 (TODO)

2026-11-18 코드 검토에서 나온 개선 과제 목록이다. 코드를 읽고 근거를 확인한 항목이며, 1.1 은 앱에서 직접 재현하지는 않았다.
위험도 순서(1 데이터 안전 → 5 코드 품질)로 정리했다. 끝낸 항목은 `[x]` 로 바꾸고 커밋을 적는다.

권장 진행 순서: 1.1, 2.1 → 1.3, 1.2 → 3.1, 3.4 → 5.1, 5.2 → 4.x, 5.4

---

## 1. 데이터 안전

### 1.1 쿼리 취소가 DB 에 전달되지 않고, 끊긴 요청의 연결이 풀로 돌아감 (최우선)

모든 드라이버가 `CancellationToken` 을 받기만 하고 쓰지 않는다
(`crates/db-drivers/src/mssql.rs:490`, `mysql.rs:358`, `oracle.rs:669`, `postgres.rs:441`, `sqlite.rs:325` 의 `_cancel_token`).
실행 취소(Ctrl+F2)는 브라우저 요청만 끊으므로 DB 의 문장은 끝까지 실행되고 락도 그동안 유지된다.

요청이 끊기면 서버 핸들러의 future 가 도중에 버려질 수 있다. 이때 `PooledConnection` 의 `Drop`(`crates/db-drivers/src/pool.rs:215-237`)은
`keep` 이 true 이면 연결을 유휴 목록에 다시 넣는다. 빌려줄 때 트랜잭션을 롤백하거나 상태를 초기화하지 않는다.
그리드 적용(`grid_apply`) 도중이었다면 트랜잭션이 열린 연결이 풀로 돌아가고, 다음 사용자의 쿼리가 그 트랜잭션 안에서 실행된다.

- [x] `PooledConnection` 은 작업을 끝냈다고 표시(`finish()`)한 경우에만 풀에 반납하고, 그 밖의 drop 은 연결을 닫는다
  - 완료: 작업 중 표시(`begin_op`/`end_op`)로 구현. 작업 중에 drop 되면 연결을 닫고 풀로 돌려보내지 않는다
- [x] 연결을 빌려줄 때 열린 트랜잭션을 롤백한다 (또는 반납 시 트랜잭션 상태를 확인한다)
  - 대체: 작업 중 끊긴 연결은 닫히므로 열린 트랜잭션이 풀로 돌아오지 않는다. 빌려줄 때 롤백은 넣지 않았다
- [x] DB 별 실제 취소를 구현한다: PostgreSQL `cancel_token()`, MySQL `KILL QUERY`, SQL Server attention, Oracle `break()`
  - 완료: PostgreSQL cancel token, MySQL `KILL QUERY`, Oracle `break_execution`, SQLite interrupt. SQL Server 는 드라이버(tiberius)에 취소가 없어 연결을 버리고 세션을 초기화한다
- [x] 클라이언트 연결이 끊겨도 트랜잭션 처리(커밋/롤백)가 끝나도록 `grid_apply` 를 `tokio::spawn` 으로 분리할지 검토한다
  - 검토 결과 불필요: 작업 중 표시로 끊긴 연결은 닫히고 DB 가 트랜잭션을 롤백한다
- [x] 회귀 테스트: 실행 중 요청을 끊은 뒤 같은 풀에서 빌린 연결에 열린 트랜잭션이 없는지 확인한다
  - 완료: `pool.rs` 단위 테스트, `crates/db-drivers/tests/cancel_live_test.rs`

### 1.2 쿼리 실행 시간 제한이 없음

`ExecOptions`(`frontend/src/settings/types.ts`)에 시간 제한 항목이 없다. 운영 DB 에서 오래 걸리는 쿼리를 막을 장치가 없다.

- [x] 접속(또는 환경)별 실행 시간 제한 설정을 추가한다
  - 결정에 따라 전역 설정(기본 300초, 설정 > 실행)으로 구현
- [x] DB 쪽 설정도 함께 건다: PostgreSQL `statement_timeout`, MySQL `MAX_EXECUTION_TIME`, SQL Server/Oracle 은 드라이버 타임아웃
  - 대체: DB 별 타임아웃 설정 대신 시간이 지나면 1.1 의 실제 취소를 호출한다
- [x] 시간 제한에 걸리면 1.1 의 실제 취소를 호출한다

### 1.3 위험 쿼리 확인 판정이 서버보다 약함

화면의 `isMutating`(`frontend/src/utils/sqlStatements.ts:147`)은 첫 단어만 본다.
`WITH … DELETE`, `EXEC`/`CALL`, `BEGIN … END` 블록, `SELECT … INTO` 를 놓쳐 운영 환경 확인 없이 실행된다.
서버의 읽기 전용 판정(`crates/db-server/src/readonly.rs`)은 토큰 단위로 판정해 더 정확하다.

- [x] 운영 환경 확인 판정을 서버 판정과 같게 만든다 (서버 API 로 묻거나 같은 규칙을 공유)
- [x] 위 4가지 문장을 테스트 케이스로 추가한다
  - 완료: `/api/sql/classify` 로 서버 판정을 그대로 쓴다

---

## 2. 보안

### 2.1 DB 비밀번호가 화면과 브라우저로 나감

서버가 키체인의 비밀번호를 접속 URL 에 다시 넣어 보관하고(`crates/db-server/src/store.rs:360`),
`GET /api/connections`(`crates/db-server/src/lib.rs:370`)가 그 URL 을 그대로 돌려준다.
사이드바가 그 URL 을 표시하므로(`frontend/src/components/Sidebar.tsx:276`) 화면 공유나 캡처에 비밀번호가 찍힌다.
화면은 이후 모든 요청 본문에 비밀번호가 든 URL 을 보낸다.

- [x] `/api/connections` 는 비밀번호를 가린 URL 만 돌려준다
- [x] 실행·자동 완성·내보내기 등 요청은 `connection_url` 대신 커넥션 ID 로 보내고, 서버가 비밀번호를 붙인다
  - 완료 (방식 변경): 화면은 비밀번호를 뺀 URL 을 보내고, 서버 미들웨어가 저장된 접속의 비밀번호를 붙인다
- [x] 사이드바·접속 목록 표시를 가린 URL 로 바꾼다

### 2.2 `--allow-remote` 모드에 인증이 없음

지금은 시작 시 경고만 출력한다.

- [x] 시작할 때 토큰을 만들어 요청 헤더로 확인하거나, 원격 모드는 HTTPS 에서만 허용한다
  - 완료: 시작 토큰(쿠키 `dbtool_token` 또는 `X-DBTool-Token` 헤더)

---

## 3. 기능과 사용성

- [x] 3.1 그리드 되돌리기: 셀 변경 기록을 쌓아 Ctrl+Z / Ctrl+Shift+Z 를 지원한다 (붙여넣기 한 번에 셀 수백 개가 바뀔 수 있다)
- [x] 3.2 붙여넣기 행 추가: 마지막 행 아래로 넘치는 내용을 새 행으로 추가할지 선택하게 한다 (지금은 버린다)
- [x] 3.3 일부만 불러온 결과의 정렬·필터: "불러온 N행만 정렬됨"을 표시하거나 서버에서 `ORDER BY` 로 다시 조회한다
  - 완료: "불러온 N행만 정렬됨" 안내를 표시한다
- [x] 3.4 쿼리 실행 기록: 접속별로 저장하고 검색·다시 실행할 수 있게 한다 (지금은 세션 동안의 콘솔 출력뿐)
- [x] 3.5 드래그 영역 선택: 그리드 가장자리 밖으로 끌면 자동 스크롤한다
- [x] 3.6 IN 값 복사(Oracle): 1000개를 넘으면 `IN (…) OR … IN (…)` 로 나눈다
- [x] 3.7 MERGE 문 생성: DB 가 지원하면 여러 행을 한 문장으로 만든다 (지금은 행마다 한 문장)
  - 완료: 100행씩 한 문장으로 묶는다
- [x] 3.8 멀티 DB 결과 복사: 결과마다 DB 종류를 넘겨 날짜 등을 DB 별 함수로 감싼다 (지금은 따옴표 문자열)
- [x] 3.9 Ctrl+Shift+I: 그리드에 포커스가 있으면 그리드의 컬럼 선택만 하고 에디터 컬럼 편집 모드는 바꾸지 않는다
- [x] 3.10 확인 대화상자: `window.confirm` 24곳을 앱 자체 대화상자로 바꾸고, 문구에 대상 환경과 실행할 작업을 표시한다
- [x] 3.11 Excel(.xlsx) 내보내기를 추가한다
  - 완료: 서버(rust_xlsxwriter)에서 만든다

---

## 4. 디자인 원칙(DESIGN.md) 위반

- [x] 4.1 DB 종류 색에서 빨강·주황을 뺀다 (`frontend/src/components/DataSourceModal.tsx:35-39`, SQL Server `#CC2927`, Oracle `#F80000`). 환경 색과 헷갈리는 장식용 색 금지
- [x] 4.2 토큰 밖 Tailwind 기본 색 49곳(`red-400` 20회 등, 삭제·추가 행 색 포함)을 상태 색 토큰(`jb.error`, `jb.success` 등)으로 바꾼다
- [x] 4.3 에디터 기본 색 `#3b82f6`(`frontend/src/components/Editor.tsx:77`)을 토큰으로 바꾼다. `.omd/preferences.md` 의 미처리 항목도 함께 정리한다
- [x] 4.4 화면 너비 320px / 200% 확대에서 레이아웃이 깨지지 않는지 확인한다
  - 완료: 좁은 화면에서 사이드바/오른쪽 패널을 자동으로 접는다 (320/640/1400px 확인)
- [x] 4.5 그리드에 `role="grid"`, `aria-rowcount`, `aria-colcount` 등 표 구조 접근성 속성을 넣는다

---

## 5. 코드 품질과 검증

- [x] 5.1 화면 쪽 단위 테스트(vitest)를 추가한다. `utils/tsv.ts`, `utils/sqlInList.ts`, `utils/sqlGenerate.ts`, `utils/sqlStatements.ts` 부터
- [x] 5.2 CI 를 추가한다 (`.github/workflows` 없음): `cargo test`, `tsc`, `vite build`
- [x] 5.3 ESLint 설정을 추가한다 (코드에 `eslint-disable` 주석만 있고 설정 파일이 없다)
  - 완료: 오류는 0. `no-explicit-any` 는 경고로 두었다 (경고 27개 남음)
- [ ] 5.4 `frontend/src/components/ResultGrid.tsx`(1622줄)를 선택·클립보드·키보드·가상 스크롤 훅으로 나눈다
  - 일부: `grid/model.ts`, `grid/GridRow.tsx`, `grid/ColumnMenu.tsx` 로 분리 (1622줄 → 1397줄). 선택·클립보드·키보드 훅 분리는 남음
- [x] 5.5 서버 HTTP 단위 테스트: `grid_apply` 와 취소, 읽기 전용 거부
- [x] 5.6 서버 로그를 `tracing` 으로 남긴다 (요청, 실행 시간, 풀 상태). 지금은 `eprintln` 3곳뿐
