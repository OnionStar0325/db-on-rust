/** 쿼리 실행 기록 (서버 데이터 폴더에 접속별로 최근 1000개). crates/db-server/src/history.rs */
import { postJson } from './api';

export interface HistoryEntry {
  /** 실행 시각 (Unix ms) */
  time_ms: number;
  connection_id: string;
  sql: string;
  success: boolean;
  error?: string;
  duration_ms: number;
  /** 조회 결과 행 수 */
  rows?: number;
  /** DML 이 반영한 행 수 */
  affected?: number;
}

/** 최근 것부터. connectionId 가 null 이면 모든 접속 */
export const fetchHistory = async (connectionId: string | null, query: string, limit = 500): Promise<HistoryEntry[]> => {
  const res = await postJson('/api/history/list', { connection_id: connectionId, query: query.trim() || null, limit });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
};

/** 기록 지우기. connectionId 가 null 이면 전부 */
export const clearHistory = async (connectionId: string | null): Promise<void> => {
  const res = await postJson('/api/history/clear', { connection_id: connectionId });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
};

/** 목록 한 줄에 보여 줄 SQL (공백을 한 칸으로) */
export const sqlOneLine = (sql: string): string => sql.replace(/\s+/g, ' ').trim();

/** 기록 시각: 오늘이면 시:분:초, 아니면 날짜까지 */
export const historyTime = (ms: number): string => {
  const d = new Date(ms);
  const p2 = (n: number) => String(n).padStart(2, '0');
  const time = `${p2(d.getHours())}:${p2(d.getMinutes())}:${p2(d.getSeconds())}`;
  return d.toDateString() === new Date().toDateString() ? time : `${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())} ${time}`;
};
