/**
 * 기준(Source of truth) 로케일. 새 키는 여기에 먼저 추가하고,
 * 다른 언어 파일(en.ts 등)은 Record<MessageKey, string> 타입이라 누락 시 컴파일 에러가 난다.
 * 보간: {name} 형식 플레이스홀더.
 */
export const ko = {
  // 공통
  'common.cancel': '취소',
  'common.close': '닫기',
  'common.copy': '복사',
  'common.copied': '복사됨',
  'common.language': '언어',

  // 사이드바
  'sidebar.title': 'Database Explorer',
  'sidebar.addDataSource': '새 Data Source 추가',
  'sidebar.editDataSource': 'Data Source 수정',
  'sidebar.refresh': '새로고침',
  'sidebar.activeDataSource': 'Active Data Source',

  // 에디터
  'editor.newConsole': '새 쿼리 콘솔 열기',
  'editor.connectionTitle': '연결: {name}',
  'editor.run': '실행',
  'editor.running': '실행 중...',
  'editor.runTitle': '쿼리 실행 (Ctrl+Enter)',
  'editor.format': '포맷팅',
  'editor.formatTitle': 'SQL 포맷팅 (Shift+Alt+F)',
  'editor.variables': '변수 바인딩',
  'editor.variablesTitle': '바인딩 변수 추출 및 입력 (:var, $var, #{var})',
  'editor.multiDb': '멀티 DB 동시실행',
  'editor.multiDbTitle': '다중 DB 동시 쿼리 실행',
  'editor.schema': 'Schema',
  'editor.tx': 'Tx',

  // 하단 결과 패널
  'bottom.result': 'Result 1: {table}',
  'bottom.console': 'Console Output',
  'bottom.rows': 'Rows',
  'bottom.time': 'Time',
  'bottom.addRow': '행 추가',
  'bottom.deleteRow': '선택 행 삭제',
  'bottom.revert': '변경사항 취소 (Revert)',
  'bottom.apply': 'Apply ({n})',
  'bottom.filterPlaceholder': '클라이언트 필터 (컬럼 또는 값)...',
  'bottom.export': '데이터 내보내기',
  'bottom.empty': '실행된 쿼리 결과가 없습니다. 에디터에서 쿼리를 실행하세요.',
  'bottom.consoleHeader': '-- DataGrip Database Session Console Output --',
  'bottom.consoleConnected': '[SUCCESS] 활성 세션에 연결되었습니다. 쿼리를 실행할 수 있습니다.',
  'bottom.consoleQuery': '[QUERY] {ms}ms 소요, {rows}개 행 반환.',
  'bottom.consoleGrid': '[GRID] 로컬 트랜잭션 버퍼에서 {n}개 셀이 수정되었습니다. Apply를 눌러 SQL을 생성하세요.',

  // 우측 인스펙터
  'right.openTitle': '인스펙터 패널 열기 (JSON View / Script)',
  'right.closeTitle': '패널 닫기',
  'right.inspector': 'Value Inspector / JSON',
  'right.tabJson': 'JSON View',
  'right.tabScript': 'Script',
  'right.tabApply': 'Apply SQL',
  'right.jsonSearch': 'JSONPath 검색 (예: $.roles[0])',
  'right.copyJson': 'JSON 복사',
  'right.target': 'Target',
  'right.targetNone': '없음',
  'right.autoFormatted': 'Auto Formatted',
  'right.noCell': '선택된 셀이 없습니다.',
  'right.scriptSnapshot': 'DataGrip Script Snapshot',
  'right.copyScript': '스크립트 복사',
  'right.reverseSql': 'Reverse Generated SQL',
  'right.copySql': 'SQL 복사',
  'right.prodWarnTitle': '운영 환경(Prod) 안전 알림:',
  'right.prodWarnBody': '실제 DB에 즉시 UPDATE/INSERT/DELETE가 커밋됩니다.',
  'right.applyHint': '그리드에서 셀을 수정한 후 [Apply]를 누르면 여기에 역생성된 낙관적 락 SQL이 표시됩니다.',
  'right.execute': 'DB에 적용 실행 (Execute)',

  // 상태바
  'status.noConnection': '연결 없음',
  'status.readOnly': '읽기 전용',
  'status.readWrite': '읽기/쓰기',
  'status.pending': '변경 대기 {n}건',
  'status.rows': '({n}행)',

  // Apply 모달
  'apply.title': '그리드 변경 사항 적용 (Apply SQL)',
  'apply.prodTitle': '운영 환경(Production) 경고:',
  'apply.prodBody': '실제 운영 데이터베이스에 변경 사항이 즉시 적용됩니다. 생성된 SQL을 꼼꼼히 확인하세요.',
  'apply.desc': '그리드에서 편집된 셀을 바탕으로 역생성된 SQL 문입니다. 확인 후 적용 버튼을 누르면 데이터베이스에 반영됩니다.',
  'apply.empty': '생성된 SQL이 없습니다.',
  'apply.confirmProd': '위험 확인 및 적용',
  'apply.confirm': '데이터베이스에 적용',

  // 변수 모달
  'variable.title': '변수 바인딩 파라미터 입력',
  'variable.desc': 'SQL에서 감지된 변수 목록입니다. 실행 시 바인딩할 값을 입력하세요.',
  'variable.placeholder': '값 입력 (기본: NULL)',
  'variable.run': '쿼리 실행',

  // 멀티 DB 모달
  'multi.title': '멀티 DB 동시 쿼리 실행',
  'multi.desc': '선택한 모든 데이터베이스에 현재 작성된 쿼리를 비동기 병렬로 동시 실행합니다.',
  'multi.emptySql': '-- SQL이 비어 있습니다.',
  'multi.pickTargets': '대상 커넥션 선택:',
  'multi.run': '선택한 {n}개 DB 동시 실행',

  // JSON 모달
  'json.title': 'JSON VIEW',

  // App 메시지
  'app.noVariables': '감지된 바인딩 변수가 없습니다. (:var, $var, #{var} 지원)',
  'app.queryFailed': '쿼리 실행 실패: {error}',
  'app.multiDone': '멀티 DB 동시 쿼리 완료! 총 {n}개 대상 DB 결과 수집됨.',
  'app.applyDone': '데이터베이스에 성공적으로 커밋되었습니다!',

  // Connection Manager
  'ds.title': 'Connection Manager',
  'ds.new': 'New Connection',
  'ds.saved': 'Saved Connections',
  'ds.edit': 'Edit Connection',
  'ds.create': 'New Connection',
  'ds.duplicate': '복제',
  'ds.delete': '삭제',
  'ds.confirmDelete': "'{name}' 접속을 삭제할까요?",
  'ds.importUrl': 'Import from URL',
  'ds.useFields': '필드로 입력',
  'ds.type': 'Connection Type',
  'ds.url': 'Connection URL',
  'ds.file': 'Database File',
  'ds.host': 'Host',
  'ds.port': 'Port',
  'ds.ssl': 'SSL 사용',
  'ds.user': 'User',
  'ds.password': 'Password',
  'ds.database': 'Default Database',
  'ds.saveSection': 'Save Connection',
  'ds.name': 'Connection Name',
  'ds.environment': 'Environment',
  'ds.readOnly': '읽기 전용',
  'ds.test': 'Test',
  'ds.save': 'Save',
  'ds.connect': 'Connect',
  'ds.testOk': '접속 성공',
  'ds.saveOk': '저장되었습니다.',
  'ds.errUrl': 'URL을 입력하세요.',
  'ds.errFile': 'DB 파일 경로를 입력하세요.',
  'ds.errHost': 'Host를 입력하세요.',
  'ds.errUnknown': '알 수 없는 오류',
  'ds.errServer': '서버 오류 ({status})',
  'ds.errSave': '저장 실패 ({status})',
  'ds.copySuffix': '(복사본)',
  'ds.showPassword': '비밀번호 표시',
  'ds.hidePassword': '비밀번호 숨기기',
  'env.local': '로컬',
  'env.development': '개발',
  'env.staging': '스테이징',
  'env.production': '운영',
} as const;

export type MessageKey = keyof typeof ko;
