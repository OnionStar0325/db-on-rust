import type { Dispatch, MutableRefObject, RefObject, SetStateAction } from 'react';
import type { SelectionInfo } from '../components/Editor';
import type { useMessage } from '../components/MessageDialog';
import type { TFunction } from '../i18n';
import type { Settings } from '../settings';
import type { TabState } from '../tabs/tabs';
import type { ConnectionProfile, ConsoleEntry, DataValue, GridContext, MultiDbRun, QueryResult, SelectedCell } from '../types';
import type { RunMode } from './helpers';

/** 서버 커서에서 읽은 청크 */
export type FetchChunk = { rows: { values: DataValue[] }[]; done: boolean; error: string | null };
/** /api/tx/* 응답 */
export type TxResponse = { open: boolean; pending: boolean; error: string | null };

type Setter<T> = Dispatch<SetStateAction<T>>;

/**
 * App 이 한 번의 렌더에서 가진 상태·세터·ref 묶음.
 * app/*Actions.ts 의 동작들은 이 묶음을 받아 만들어진다 (렌더마다 새로 만들므로 항상 그 렌더의 값을 본다).
 */
export interface AppState {
  t: TFunction;
  message: ReturnType<typeof useMessage>;
  settings: Settings;

  // ---- 탭
  tabs: TabState[];
  setTabs: Setter<TabState[]>;
  activeTabId: string;
  setActiveTabId: Setter<string>;
  tabsRef: RefObject<TabState[]>;
  activeTabIdRef: RefObject<string>;
  /** 접속별 탭 세트 모드 */
  perConnection: boolean;

  // ---- 접속
  connections: ConnectionProfile[];
  setConnections: Setter<ConnectionProfile[]>;
  currentConnection: ConnectionProfile | null;
  setCurrentConnection: Setter<ConnectionProfile | null>;
  currentConnRef: RefObject<ConnectionProfile | null>;
  setConnectionGroups: Setter<string[]>;
  multiTargetsOf: (tab: TabState | undefined) => ConnectionProfile[];

  // ---- 에디터
  sqlRef: RefObject<string>;
  replaceSql: (text: string) => void;
  replaceSqlRange: (start: number, end: number, text: string) => void;
  selectionRef: RefObject<SelectionInfo>;
  gridActiveRef: RefObject<TabState['gridActive']>;

  // ---- 실행
  pendingRun: RefObject<{ mode: RunMode; text: string } | null>;
  abortRef: RefObject<AbortController | null>;
  lastRun: RefObject<{ text: string; variables: Record<string, string> } | null>;
  isRunning: boolean;
  setIsRunning: Setter<boolean>;
  setResultSeq: Setter<number>;
  multiRun: MultiDbRun | null;
  setMultiRun: Setter<MultiDbRun | null>;
  log: (e: Omit<ConsoleEntry, 'id' | 'time'>) => void;

  // ---- 결과와 서버 커서
  queryResult: QueryResult | null;
  setQueryResult: Setter<QueryResult | null>;
  gridContext: GridContext | null;
  setGridContext: Setter<GridContext | null>;
  fetchInfo: { cursorId: string | null; hasMore: boolean; loading: boolean };
  setFetchInfo: Setter<{ cursorId: string | null; hasMore: boolean; loading: boolean }>;
  cursorChain: RefObject<Map<string, Promise<unknown>>>;
  prefetched: RefObject<Map<string, Promise<FetchChunk>>>;

  // ---- 그리드 편집
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  setDirtyCells: Setter<Record<string, { original: DataValue; current: DataValue }>>;
  newRows: DataValue[][];
  setNewRows: Setter<DataValue[][]>;
  deletedRows: Set<number>;
  setDeletedRows: Setter<Set<number>>;
  selectedCellData: SelectedCell | null;
  setSelectedCellData: Setter<SelectedCell | null>;
  applySql: string | null;
  setApplySql: Setter<string | null>;
  applyError: string | null;
  setApplyError: Setter<string | null>;
  /** 진행 중인 Apply (DB 반영 요청을 보내고 응답을 기다리는 중). 취소를 누르면 cancelling */
  applying: 'idle' | 'running' | 'cancelling';
  setApplying: Setter<'idle' | 'running' | 'cancelling'>;
  /** 그리드 변경 되돌리기: 변경 직전에 기록 / 변경을 통째로 바꿀 때(새 결과, 탭 전환, Revert) 기록 비우기 */
  pushGridUndo: () => void;
  resetGridUndo: () => void;
  /** 진행 중인 Apply 의 ID (서버에 취소를 요청할 때 쓴다) */
  applyIdRef: MutableRefObject<string | null>;
  /** 적용 대기 중인 변경 수 */
  pendingCount: number;
  editable: boolean;
  handleRevert: () => void;

  // ---- 패널과 모달
  isRightPanelOpen: boolean;
  setIsRightPanelOpen: Setter<boolean>;
  setVariableModal: Setter<{ isOpen: boolean; variables: string[] }>;
  setApplyModalOpen: Setter<boolean>;
  setTargetPickerOpen: Setter<boolean>;
  setCacheVersion: Setter<number>;
  setPoolTick: Setter<number>;
}
