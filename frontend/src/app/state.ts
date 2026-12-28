import type { Dispatch, MutableRefObject, RefObject, SetStateAction } from 'react';
import type { EditorDoc, SelectionInfo } from '../components/Editor';
import type { useMessage } from '../components/MessageDialog';
import type { TFunction } from '../i18n';
import type { Settings } from '../settings';
import type { TabState } from '../tabs/tabs';
import type { ConnectionProfile, ConsoleEntry, DataValue, GridContext, MultiDbRun, QueryResult, SelectedCell } from '../types';
import type { RunMode } from './helpers';
import type { ApplyStep } from '../components/ApplyModal';
import type { PaneLayout } from './paneLayout';
import type { TabActions } from './tabActions';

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
  /** 에디터 분할 배치 (탭 목록과 맞춘 값) */
  layout: PaneLayout;
  setLayout: Setter<PaneLayout>;
  /** 마지막 렌더의 탭 동작 (확인 창을 닫은 뒤 최신 상태로 동작을 다시 실행할 때) */
  tabActionsRef: MutableRefObject<TabActions | null>;
  /** 실행 취소 확인을 이미 받았음 (다시 실행하는 동안만 true) */
  runConfirmedRef: MutableRefObject<boolean>;
  /**
   * 비밀번호를 저장하지 않는 접속의 비밀번호 입력 창을 띄운다. rerun: 접속에 성공하면 다시 실행할 쿼리 (handleRun 인자)
   */
  requestLogin: (conn: ConnectionProfile, rerun?: [RunMode, string | undefined, boolean]) => void;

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
  replaceSql: (text: string, selection?: EditorDoc['selection']) => void;
  replaceSqlRange: (start: number, end: number, text: string) => void;
  selectionRef: RefObject<SelectionInfo>;
  gridActiveRef: RefObject<TabState['gridActive']>;

  // ---- 실행
  pendingRun: RefObject<{ mode: RunMode; text: string; newResult?: boolean } | null>;
  lastRun: RefObject<{ text: string; variables: Record<string, string> } | null>;
  /** 활성 탭에서 실행 중인지 (다른 탭의 실행은 백그라운드로 계속된다) */
  isRunning: boolean;
  /** 탭의 실행 시작/끝 (탭별 취소 컨트롤러를 등록/해제) */
  startRun: (tabId: string, controller: AbortController) => void;
  endRun: (tabId: string) => void;
  /** 이 실행이 지금 실행하는 문장을 취소할 수 없는지 알린다 (취소 버튼을 끄고 취소 요청을 막는다) */
  holdRun: (tabId: string, controller: AbortController, held: boolean) => void;
  /** 탭에서 진행 중인 실행의 취소 컨트롤러 (없으면 null) */
  abortOf: (tabId: string) => AbortController | null;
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
  /** 적용할 문장 목록 (applySql 을 문장별로. 적용 창의 진행 표시용) */
  applyStatements: string[];
  setApplyStatements: Setter<string[]>;
  /** 적용 진행: 실행 중인 문장 순번, 끝난(성공한) 문장 수, 실패한 문장 순번 */
  applyStep: ApplyStep | null;
  setApplyStep: Setter<ApplyStep | null>;
  applyError: string | null;
  setApplyError: Setter<string | null>;
  /** 미리보기 SQL 을 만드는 중 (적용 창의 SQL 이 지금 변경과 다를 수 있어 확정을 막는다) */
  setApplyPreviewing: Setter<boolean>;
  /** 마지막 미리보기 요청 번호 (늦게 온 이전 응답을 버린다) */
  applyPreviewSeq: MutableRefObject<number>;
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
