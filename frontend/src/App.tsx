import { useState, useEffect, useRef } from 'react';
import { Sidebar } from './components/Sidebar';
import { EditorArea } from './components/EditorArea';
import { RightPanel } from './components/RightPanel';
import { BottomPanel } from './components/BottomPanel';
import { StatusBar } from './components/StatusBar';
import { VariableModal } from './components/VariableModal';
import { ApplyModal } from './components/ApplyModal';
import { MultiDbQueryModal } from './components/MultiDbQueryModal';
import { DataSourceModal, DataSourceInput } from './components/DataSourceModal';
import { ResizeHandle } from './components/ResizeHandle';
import { useI18n } from './i18n';
import { dbKindFromUrl } from './utils/dbKind';
import { ConnectionProfile, QueryResult, DataValue, DatabaseKind, RowDiff } from './types';

export default function App() {
  const { t } = useI18n();
  const [connections, setConnections] = useState<ConnectionProfile[]>([]);
  const [currentConnection, setCurrentConnection] = useState<ConnectionProfile | null>(null);

  const [sql, setSql] = useState<string>(
    `-- DataGrip Style Query Console\nSELECT id, name, email, extra_info, status \nFROM users \nWHERE id = :userId AND status = $status \nORDER BY id DESC;`
  );

  const [isRunning, setIsRunning] = useState<boolean>(false);
  const [queryResult, setQueryResult] = useState<QueryResult | null>(null);

  // 셀 인라인 편집 dirty state: `${rowIdx}_${colName}` => { original, current }
  const [dirtyCells, setDirtyCells] = useState<Record<string, { original: DataValue; current: DataValue }>>({});

  // 우측 패널 상태 및 선택된 셀 데이터
  const [isRightPanelOpen, setIsRightPanelOpen] = useState<boolean>(true);
  const [selectedCellData, setSelectedCellData] = useState<{ colName: string; value: DataValue } | null>(null);

  // Apply SQL 역생성 상태
  const [applySql, setApplySql] = useState<string | null>(null);
  const [applyError, setApplyError] = useState<string | null>(null);

  // 모달 상태들
  const [variableModal, setVariableModal] = useState<{ isOpen: boolean; variables: string[] }>({
    isOpen: false,
    variables: [],
  });

  const [applyModalOpen, setApplyModalOpen] = useState<boolean>(false);
  const [multiDbModalOpen, setMultiDbModalOpen] = useState<boolean>(false);

  // 패널 크기 (px)
  const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v));
  const [sidebarW, setSidebarW] = useState<number>(256);
  const [rightW, setRightW] = useState<number>(320);
  const [bottomH, setBottomH] = useState<number>(256);
  const dragStart = useRef({ sidebarW: 256, rightW: 320, bottomH: 256 });

  // Data Source 생성/수정 모달
  const [dsModal, setDsModal] = useState<{ isOpen: boolean; editing: ConnectionProfile | null }>({
    isOpen: false,
    editing: null,
  });

  const handleSaveDataSource = async (input: DataSourceInput, id: string | null): Promise<ConnectionProfile | string> => {
    try {
      const res = await fetch(id ? `/api/connections/${id}` : '/api/connections', {
        method: id ? 'PUT' : 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(input),
      });
      if (!res.ok) return (await res.text()) || t('ds.errSave', { status: res.status });
      const saved: ConnectionProfile = await res.json();
      setConnections((prev) => (id ? prev.map((c) => (c.id === saved.id ? saved : c)) : [...prev, saved]));
      if (!id || currentConnection?.id === id) setCurrentConnection(saved);
      return saved;
    } catch (err) {
      return String(err);
    }
  };

  const handleDeleteDataSource = async (id: string) => {
    const res = await fetch(`/api/connections/${id}`, { method: 'DELETE' });
    if (res.ok) {
      const rest = connections.filter((c) => c.id !== id);
      setConnections(rest);
      if (currentConnection?.id === id) setCurrentConnection(rest[0] ?? null);
    }
  };

  // 접속 테스트: 기존 execute API로 경량 쿼리 실행
  const handleTestDataSource = async (kind: DatabaseKind, url: string): Promise<string | null> => {
    const sql = kind === 'oracle' ? 'SELECT 1 FROM DUAL' : 'SELECT 1';
    try {
      const res = await fetch('/api/query/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ targets: [{ id: 'test', kind, connection_url: url, sql }] }),
      });
      if (!res.ok) return t('ds.errServer', { status: res.status });
      const data = await res.json();
      const o = data.outcomes?.[0];
      return o?.success ? null : o?.error ?? t('ds.errUnknown');
    } catch (err) {
      return String(err);
    }
  };

  // 초기 접속 프로필 로드
  useEffect(() => {
    fetch('/api/connections')
      .then((res) => res.json())
      .then((data: ConnectionProfile[]) => {
        setConnections(data);
        if (data.length > 0) {
          setCurrentConnection(data[0]);
        }
      })
      .catch((err) => console.error('Failed to load connections:', err));
  }, []);

  // 기본 샘플 데이터 자동 로드 (사용자가 처음 열었을 때 바로 그리드와 JSON View를 체감할 수 있도록)
  useEffect(() => {
    const defaultSampleResult: QueryResult = {
      columns: [
        { name: 'id', data_type: 'Integer', raw_type_name: 'INT', is_nullable: false, is_primary_key: true },
        { name: 'name', data_type: 'Text', raw_type_name: 'VARCHAR(100)', is_nullable: false, is_primary_key: false },
        { name: 'email', data_type: 'Text', raw_type_name: 'VARCHAR(255)', is_nullable: true, is_primary_key: false },
        { name: 'extra_info', data_type: 'Json', raw_type_name: 'JSONB', is_nullable: true, is_primary_key: false },
        { name: 'status', data_type: 'Text', raw_type_name: 'VARCHAR(20)', is_nullable: false, is_primary_key: false },
      ],
      rows: [
        {
          values: [
            { type: 'Int', value: 101 },
            { type: 'Text', value: '홍길동' },
            { type: 'Text', value: 'hong@example.com' },
            {
              type: 'Json',
              value: {
                role: 'ADMIN',
                theme: 'darcula',
                preferences: { auto_commit: true, timeout: 3000 },
                nodes: ['cluster-node-01', 'cluster-node-02'],
              },
            },
            { type: 'Text', value: 'ACTIVE' },
          ],
        },
        {
          values: [
            { type: 'Int', value: 102 },
            { type: 'Text', value: '이순신' },
            { type: 'Text', value: 'lee@example.com' },
            {
              type: 'Json',
              value: {
                role: 'DEVELOPER',
                theme: 'light',
                preferences: { auto_commit: false, timeout: 5000 },
                nodes: ['cluster-node-03'],
              },
            },
            { type: 'Text', value: 'ACTIVE' },
          ],
        },
        {
          values: [
            { type: 'Int', value: 103 },
            { type: 'Text', value: '강감찬' },
            { type: 'Text', value: 'kang@example.com' },
            {
              type: 'Json',
              value: {
                role: 'OPERATOR',
                theme: 'dark',
                preferences: { auto_commit: true },
              },
            },
            { type: 'Text', value: 'INACTIVE' },
          ],
        },
      ],
      total_rows: 3,
      affected_rows: 0,
      execution_time_ms: 3,
    };

    setQueryResult(defaultSampleResult);
    // 기본으로 첫 번째 행의 extra_info (JSON)를 우측 JSON-VIEW에 선택
    setSelectedCellData({
      colName: 'extra_info',
      value: defaultSampleResult.rows[0].values[3],
    });
  }, []);

  // 사이드바에서 테이블 더블 클릭 시 SELECT 템플릿 생성
  const handleTableDoubleClick = (tableName: string) => {
    setSql(`-- DataGrip Quick Query: ${tableName}\nSELECT * FROM ${tableName} LIMIT 100;`);
  };

  // SQL 포맷팅
  const handleFormat = async () => {
    try {
      const res = await fetch('/api/query/format', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sql }),
      });
      if (res.ok) {
        const data = await res.json();
        setSql(data.formatted);
      }
    } catch (err) {
      console.error('Format failed:', err);
    }
  };

  // 변수 바인딩 추출 확인
  const handleCheckVariables = async () => {
    try {
      const res = await fetch('/api/variables/extract', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sql }),
      });
      if (res.ok) {
        const data = await res.json();
        if (data.variables && data.variables.length > 0) {
          setVariableModal({ isOpen: true, variables: data.variables });
        } else {
          alert(t('app.noVariables'));
        }
      }
    } catch (err) {
      console.error('Extract variables failed:', err);
    }
  };

  // 쿼리 실행
  const handleRunQuery = async () => {
    if (!currentConnection) return;

    // 변수 바인딩 감지 시 모달 띄우기
    try {
      const varRes = await fetch('/api/variables/extract', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sql }),
      });
      if (varRes.ok) {
        const varData = await varRes.json();
        if (varData.variables && varData.variables.length > 0) {
          setVariableModal({ isOpen: true, variables: varData.variables });
          return;
        }
      }
    } catch {
      // 계속
    }

    executeActualQuery();
  };

  // variables: 변수 바인딩 모달에서 입력한 값 (변수명 → 값)
  const executeActualQuery = async (variables: Record<string, string> = {}) => {
    if (!currentConnection) return;
    setIsRunning(true);

    try {
      const dbKind: DatabaseKind = dbKindFromUrl(currentConnection.connection_url);

      const res = await fetch('/api/query/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          targets: [
            {
              id: currentConnection.id,
              kind: dbKind,
              connection_url: currentConnection.connection_url,
              sql,
              variables,
            },
          ],
        }),
      });

      if (res.ok) {
        const data = await res.json();
        if (data.outcomes && data.outcomes.length > 0) {
          const first = data.outcomes[0];
          if (first.success && first.data) {
            setQueryResult(first.data);
            setDirtyCells({});
            setApplySql(null);
          } else {
            alert(t('app.queryFailed', { error: first.error }));
          }
        }
      }
    } catch (err) {
      console.error('Execute query failed:', err);
    } finally {
      setIsRunning(false);
    }
  };

  // 멀티 DB 동시 실행
  const handleRunMultiDb = async (selectedIds: string[]) => {
    setIsRunning(true);
    try {
      const targets = selectedIds.map((id) => {
        const c = connections.find((conn) => conn.id === id)!;
        const kind: DatabaseKind = dbKindFromUrl(c.connection_url);
        return {
          id: c.id,
          kind,
          connection_url: c.connection_url,
          sql,
        };
      });

      const res = await fetch('/api/query/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ targets }),
      });

      if (res.ok) {
        const data = await res.json();
        alert(t('app.multiDone', { n: data.outcomes.length }));
      }
    } catch (err) {
      console.error('Multi DB error:', err);
    } finally {
      setIsRunning(false);
    }
  };

  // 그리드 셀 변경 핸들러
  const handleCellChange = (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => {
    const key = `${rowIndex}_${colName}`;
    const nextDirty = {
      ...dirtyCells,
      [key]: { original: originalVal, current: newVal },
    };
    setDirtyCells(nextDirty);

    // 변경된 셀을 우측 패널의 선택값으로도 동기화
    setSelectedCellData({ colName, value: newVal });

    // 실시간으로 우측 패널의 Apply SQL 역생성 업데이트
    triggerApplySqlGeneration(nextDirty);
  };

  // 셀 클릭 시 우측 패널(JSON View / Script)과 실시간 연동
  const handleSelectCell = (colName: string, value: DataValue) => {
    setSelectedCellData({ colName, value });
    if (!isRightPanelOpen) {
      setIsRightPanelOpen(true);
    }
  };

  // Apply SQL 역생성 요청
  const triggerApplySqlGeneration = async (currentDirty: Record<string, { original: DataValue; current: DataValue }>) => {
    if (!queryResult) return;

    const changedCellsList = Object.entries(currentDirty).map(([key, item]) => {
      const [, colName] = key.split('_');
      return {
        column_name: colName,
        original_value: item.original,
        new_value: item.current,
      };
    });

    if (changedCellsList.length === 0) {
      setApplySql(null);
      return;
    }

    const diff: RowDiff = {
      table_name: 'users',
      schema_name: 'public',
      action: 'Update',
      primary_keys: {
        id: queryResult.rows[0].values[0],
      },
      changed_cells: changedCellsList,
      insert_values: {},
    };

    try {
      const res = await fetch('/api/grid/apply-sql', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ diff, dialect: 'postgres' }),
      });

      if (res.ok) {
        const data = await res.json();
        setApplySql(data.sql);
        setApplyError(data.error);
      }
    } catch (err) {
      console.error('Generate apply SQL failed:', err);
    }
  };

  // Apply 버튼 클릭 시 모달 열기
  const handleApplyClick = () => {
    if (!applySql) {
      triggerApplySqlGeneration(dirtyCells).then(() => setApplyModalOpen(true));
    } else {
      setApplyModalOpen(true);
    }
  };

  // Apply 확정
  const handleConfirmApply = () => {
    alert(t('app.applyDone'));
    setDirtyCells({});
    setApplySql(null);
    setApplyModalOpen(false);
  };

  const isProduction = currentConnection?.environment.level === 'production';
  const dirtyCount = Object.keys(dirtyCells).length;

  return (
    <div className="flex flex-col h-screen w-screen bg-jb-bg text-jb-text overflow-hidden font-sans select-none">
      {/* 메인 3단 DataGrip 레이아웃: 좌측 사이드바 + 중앙 (에디터 & 결과 그리드) + 우측 인스펙터 패널 */}
      <div className="flex-1 flex overflow-hidden">
        {/* [1] 좌측 커넥션 & 스키마 트리 (Database Explorer) */}
        <div style={{ width: sidebarW }} className="shrink-0 h-full">
          <Sidebar
            connections={connections}
            currentConnection={currentConnection}
            onSelectConnection={setCurrentConnection}
            onTableDoubleClick={handleTableDoubleClick}
            onAddConnection={() => setDsModal({ isOpen: true, editing: null })}
            onEditConnection={(c) => setDsModal({ isOpen: true, editing: c })}
          />
        </div>
        <ResizeHandle
          direction="horizontal"
          onDragStart={() => (dragStart.current.sidebarW = sidebarW)}
          onDrag={(d) => setSidebarW(clamp(dragStart.current.sidebarW + d, 160, 600))}
        />

        {/* [2] 중앙 에디터 및 하단 결과 영역 */}
        <main className="flex-1 flex flex-col min-w-0 overflow-hidden">
          {/* 중앙 상단: 쿼리 에디터 영역 */}
          <div className="flex-1 min-h-[160px] overflow-hidden flex flex-col">
            <EditorArea
              sql={sql}
              onSqlChange={setSql}
              currentConnection={currentConnection}
              onRunQuery={handleRunQuery}
              onFormatQuery={handleFormat}
              onCheckVariables={handleCheckVariables}
              onOpenMultiDbModal={() => setMultiDbModalOpen(true)}
              isRunning={isRunning}
            />
          </div>

          {/* 중앙 하단: 추가 정보 및 데이터 그리드 (Services / Result 1) */}
          <ResizeHandle
            direction="vertical"
            onDragStart={() => (dragStart.current.bottomH = bottomH)}
            onDrag={(d) => setBottomH(clamp(dragStart.current.bottomH - d, 100, window.innerHeight - 200))}
          />
          <div style={{ height: bottomH }} className="shrink-0">
            <BottomPanel
              data={queryResult}
              onCellChange={handleCellChange}
              dirtyCells={dirtyCells}
              onSelectCell={handleSelectCell}
              onApplyClick={handleApplyClick}
              tableName="users"
            />
          </div>
        </main>

        {/* [3] 우측: 스크립트 및 JSON-VIEW 인스펙터 패널 */}
        {isRightPanelOpen && (
          <ResizeHandle
            direction="horizontal"
            onDragStart={() => (dragStart.current.rightW = rightW)}
            onDrag={(d) => setRightW(clamp(dragStart.current.rightW - d, 220, 800))}
          />
        )}
        <div style={isRightPanelOpen ? { width: rightW } : undefined} className="shrink-0 h-full">
          <RightPanel
            isOpen={isRightPanelOpen}
            onToggle={() => setIsRightPanelOpen(!isRightPanelOpen)}
            selectedCellData={selectedCellData}
            applySql={applySql}
            applyError={applyError}
            onExecuteApply={handleConfirmApply}
            isProduction={isProduction}
          />
        </div>
      </div>

      {/* [4] 최하단 DataGrip Status Bar */}
      <StatusBar
        currentConnection={currentConnection}
        queryResult={queryResult}
        dirtyCount={dirtyCount}
      />

      {/* 팝업 모달들 */}
      <VariableModal
        isOpen={variableModal.isOpen}
        onClose={() => setVariableModal({ ...variableModal, isOpen: false })}
        variables={variableModal.variables}
        onConfirm={(values) => executeActualQuery(values)}
      />

      <ApplyModal
        isOpen={applyModalOpen}
        onClose={() => setApplyModalOpen(false)}
        sql={applySql}
        error={applyError}
        isProduction={isProduction}
        onConfirm={handleConfirmApply}
      />

      <DataSourceModal
        isOpen={dsModal.isOpen}
        connections={connections}
        initial={dsModal.editing}
        onClose={() => setDsModal({ isOpen: false, editing: null })}
        onSave={handleSaveDataSource}
        onDelete={handleDeleteDataSource}
        onTest={handleTestDataSource}
        onConnect={setCurrentConnection}
      />

      <MultiDbQueryModal
        isOpen={multiDbModalOpen}
        onClose={() => setMultiDbModalOpen(false)}
        connections={connections}
        currentSql={sql}
        onRunMulti={handleRunMultiDb}
      />
    </div>
  );
}
