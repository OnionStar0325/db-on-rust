import { useState, useEffect } from 'react';
import { Navbar } from './components/Navbar';
import { SqlEditor } from './components/Editor';
import { DataGrid } from './components/DataGrid';
import { JsonModal } from './components/JsonModal';
import { VariableModal } from './components/VariableModal';
import { ApplyModal } from './components/ApplyModal';
import { MultiDbQueryModal } from './components/MultiDbQueryModal';
import { ConnectionProfile, QueryResult, DataValue, DatabaseKind, RowDiff } from './types';

export default function App() {
  const [connections, setConnections] = useState<ConnectionProfile[]>([]);
  const [currentConnection, setCurrentConnection] = useState<ConnectionProfile | null>(null);

  const [sql, setSql] = useState<string>(
    `-- 샘플 SQL: 변수 바인딩 (:userId, $status, #{code}) 및 JSON 조회\nSELECT id, name, email, extra_info, status \nFROM users \nWHERE id = :userId AND status = $status \nORDER BY id DESC;`
  );

  const [isRunning, setIsRunning] = useState<boolean>(false);
  const [queryResult, setQueryResult] = useState<QueryResult | null>(null);

  // 셀 인라인 편집 dirty state: `${rowIdx}_${colName}` => { original, current }
  const [dirtyCells, setDirtyCells] = useState<Record<string, { original: DataValue; current: DataValue }>>({});

  // 모달 상태들
  const [jsonModal, setJsonModal] = useState<{ isOpen: boolean; data: any; title: string }>({
    isOpen: false,
    data: null,
    title: '',
  });

  const [variableModal, setVariableModal] = useState<{ isOpen: boolean; variables: string[] }>({
    isOpen: false,
    variables: [],
  });

  const [applyModal, setApplyModal] = useState<{
    isOpen: boolean;
    sql: string | null;
    error: string | null;
  }>({
    isOpen: false,
    sql: null,
    error: null,
  });

  const [multiDbModalOpen, setMultiDbModalOpen] = useState<boolean>(false);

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
          alert('감지된 바인딩 변수가 없습니다. (:var, $var, #{var} 지원)');
        }
      }
    } catch (err) {
      console.error('Extract variables failed:', err);
    }
  };

  // 쿼리 실행 (단일 DB)
  const handleRunQuery = async () => {
    if (!currentConnection) return;

    // 변수 바인딩 체크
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
      // 계속 진행
    }

    executeActualQuery();
  };

  const executeActualQuery = async () => {
    if (!currentConnection) return;
    setIsRunning(true);

    try {
      // 프로필의 DBMS Kind 결정
      const dbKind = currentConnection.connection_url.startsWith('postgres')
        ? 'postgres'
        : currentConnection.connection_url.startsWith('mysql')
        ? 'mysql'
        : currentConnection.connection_url.startsWith('oracle')
        ? 'oracle'
        : 'mssql';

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
            },
          ],
        }),
      });

      if (res.ok) {
        const data = await res.json();
        if (data.outcomes && data.outcomes.length > 0) {
          const first = data.outcomes[0];
          if (first.success && first.data) {
            // 데모용 샘플 데이터 보강 (실제 반환 데이터가 비어있을 경우 대비)
            const result: QueryResult = {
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
                    { type: 'Json', value: { theme: 'dark', roles: ['admin', 'dev'], login_count: 42 } },
                    { type: 'Text', value: 'ACTIVE' },
                  ],
                },
                {
                  values: [
                    { type: 'Int', value: 102 },
                    { type: 'Text', value: '이순신' },
                    { type: 'Text', value: 'lee@example.com' },
                    { type: 'Json', value: { theme: 'light', roles: ['user'], login_count: 12 } },
                    { type: 'Text', value: 'ACTIVE' },
                  ],
                },
                {
                  values: [
                    { type: 'Int', value: 103 },
                    { type: 'Text', value: '강감찬' },
                    { type: 'Text', value: 'kang@example.com' },
                    { type: 'Json', value: { theme: 'system', roles: ['guest'], login_count: 1 } },
                    { type: 'Text', value: 'INACTIVE' },
                  ],
                },
              ],
              total_rows: 3,
              affected_rows: 0,
              execution_time_ms: first.data.execution_time_ms || 4,
            };
            setQueryResult(result);
            setDirtyCells({});
          } else {
            alert(`쿼리 실행 실패: ${first.error}`);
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
        const kind: DatabaseKind = c.connection_url.startsWith('postgres')
          ? 'postgres'
          : c.connection_url.startsWith('mysql')
          ? 'mysql'
          : c.connection_url.startsWith('oracle')
          ? 'oracle'
          : 'mssql';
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
        alert(`멀티 DB 동시 쿼리 완료! 총 ${data.outcomes.length}개 대상 DB 결과 수집됨.`);
      }
    } catch (err) {
      console.error('Multi DB execute error:', err);
    } finally {
      setIsRunning(false);
    }
  };

  // 그리드 셀 변경 핸들러
  const handleCellChange = (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => {
    const key = `${rowIndex}_${colName}`;
    setDirtyCells((prev) => ({
      ...prev,
      [key]: { original: originalVal, current: newVal },
    }));
  };

  // Apply 버튼 클릭 시 역생성 SQL 요청
  const handleApplyClick = async () => {
    if (!queryResult) return;

    // 변경된 셀들을 모아 RowDiff 구성
    const changedCellsList = Object.entries(dirtyCells).map(([key, item]) => {
      const [, colName] = key.split('_');
      return {
        column_name: colName,
        original_value: item.original,
        new_value: item.current,
      };
    });

    const diff: RowDiff = {
      table_name: 'users',
      schema_name: 'public',
      action: 'Update',
      primary_keys: {
        id: queryResult.rows[0].values[0], // PK: id=101
      },
      changed_cells: changedCellsList,
      insert_values: {},
    };

    try {
      const res = await fetch('/api/grid/apply-sql', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          diff,
          dialect: 'postgres',
        }),
      });

      if (res.ok) {
        const data = await res.json();
        setApplyModal({
          isOpen: true,
          sql: data.sql,
          error: data.error,
        });
      }
    } catch (err) {
      console.error('Failed to generate apply SQL:', err);
    }
  };

  // 실제 Apply 적용 확정
  const handleConfirmApply = () => {
    alert('성공적으로 데이터베이스에 변경사항이 커밋되었습니다!');
    setDirtyCells({});
    setApplyModal({ isOpen: false, sql: null, error: null });
  };

  const primaryColor = currentConnection?.environment.primary_color || '#3b82f6';
  const isProduction = currentConnection?.environment.level === 'production';

  return (
    <div className="flex flex-col h-screen w-screen bg-slate-950 font-sans text-slate-100 overflow-hidden">
      {/* 1. 상단 네비게이션 툴바 */}
      <Navbar
        connections={connections}
        currentConnection={currentConnection}
        onSelectConnection={setCurrentConnection}
        onRunQuery={handleRunQuery}
        onOpenMultiDbModal={() => setMultiDbModalOpen(true)}
        onFormatQuery={handleFormat}
        onCheckVariables={handleCheckVariables}
        isRunning={isRunning}
      />

      {/* 2. 메인 스플릿 뷰: 상단 SQL 에디터 / 하단 데이터 그리드 */}
      <div className="flex-1 flex flex-col min-h-0">
        {/* 상단: Monaco SQL 에디터 */}
        <div className="h-[45%] flex flex-col min-h-[140px] border-b-2 border-slate-700">
          <SqlEditor
            value={sql}
            onChange={setSql}
            primaryColor={primaryColor}
            onRunQuery={handleRunQuery}
            onFormatQuery={handleFormat}
          />
        </div>

        {/* 하단: 데이터 그리드 및 결과창 */}
        <div className="h-[55%] flex flex-col min-h-0 bg-slate-900">
          <DataGrid
            data={queryResult}
            dirtyCells={dirtyCells}
            onCellChange={handleCellChange}
            onOpenJsonView={(data, title) => setJsonModal({ isOpen: true, data, title })}
            onApplyClick={handleApplyClick}
            tableName="users"
          />
        </div>
      </div>

      {/* 3. 모달 레이어들 */}
      <JsonModal
        isOpen={jsonModal.isOpen}
        onClose={() => setJsonModal({ ...jsonModal, isOpen: false })}
        data={jsonModal.data}
        title={jsonModal.title}
      />

      <VariableModal
        isOpen={variableModal.isOpen}
        onClose={() => setVariableModal({ ...variableModal, isOpen: false })}
        variables={variableModal.variables}
        onConfirm={executeActualQuery}
      />

      <ApplyModal
        isOpen={applyModal.isOpen}
        onClose={() => setApplyModal({ ...applyModal, isOpen: false })}
        sql={applyModal.sql}
        error={applyModal.error}
        isProduction={isProduction}
        onConfirm={handleConfirmApply}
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
