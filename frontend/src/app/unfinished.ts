import { tabHasPending } from '../tabs/resultSlots';
import type { TabState } from '../tabs/tabs';
import type { ConnectionProfile } from '../types';
import type { ActiveWork } from '../utils/activeWork';
import { envBadgeOf, tabLabel } from './helpers';

/** 앱을 닫으면 잃는 것 하나 */
export interface UnfinishedItem {
  /** 탭에 보이는 이름이나 파일 이름 */
  name: string;
  /** 대상 접속 (환경 색과 함께) */
  envs: { label: string; color: string }[];
}
export interface RunningItem extends UnfinishedItem {
  kind: 'run' | 'apply' | ActiveWork['kind'];
}

export interface Unfinished {
  /** 그리드의 적용하지 않은 변경 */
  unapplied: UnfinishedItem[];
  /** 커밋하지 않은 트랜잭션 */
  uncommitted: UnfinishedItem[];
  /** 끝나지 않은 작업 */
  running: RunningItem[];
}

export interface UnfinishedInput {
  /** 모든 탭. 활성 탭에는 실시간 값이 들어 있어야 한다 (syncedTabs) */
  tabs: TabState[];
  connections: ConnectionProfile[];
  /** 쿼리나 스크립트를 실행하고 있는 탭 */
  runningTabs: Record<string, true>;
  /** 그리드의 변경을 적용하고 있는 탭 */
  applyingTabId: string | null;
  work: readonly ActiveWork[];
}

/**
 * 앱을 닫으면 잃는 것. 탭 닫기 확인(closeTabs)과 같은 조건(tabHasPending, txPending, 실행 중)을 모든 탭에 본다.
 * 에디터에 쓴 글은 자동으로 저장되므로 넣지 않는다.
 */
export const unfinishedWork = ({ tabs, connections, runningTabs, applyingTabId, work }: UnfinishedInput): Unfinished => {
  const envsOf = (ids: (string | null)[]) => connections.filter((c) => ids.includes(c.id)).map(envBadgeOf);
  const labelOf = (tab: TabState) => tabLabel(tab.name, tab.kind === 'table');
  const targetsOf = (tab: TabState) => envsOf(tab.kind === 'multi' ? tab.multiTargets : [tab.connectionId]);

  // 커밋하는 중인 세션은 롤백된다고 말할 수 없으므로 끝나지 않은 작업으로만 보여 준다
  const committing = new Map<string, Set<string>>();
  for (const w of work) {
    if (w.kind !== 'commit') continue;
    const [tabId, target = ''] = w.sessionId.split('::');
    committing.set(tabId, (committing.get(tabId) ?? new Set()).add(target));
  }

  const uncommitted = tabs.flatMap((tab): UnfinishedItem[] => {
    if (!tab.txPending) return [];
    const busy = committing.get(tab.id);
    if (tab.kind !== 'multi') return busy ? [] : [{ name: labelOf(tab), envs: targetsOf(tab) }];
    const pending = Object.keys(tab.multiTxPending).filter((id) => tab.multiTxPending[id] && !busy?.has(id));
    return pending.length > 0 ? [{ name: labelOf(tab), envs: envsOf(pending) }] : [];
  });

  const running = tabs.flatMap((tab): RunningItem[] => {
    const busy = committing.get(tab.id);
    return [
      ...(runningTabs[tab.id] ? [{ kind: 'run' as const, name: labelOf(tab), envs: targetsOf(tab) }] : []),
      ...(applyingTabId === tab.id ? [{ kind: 'apply' as const, name: labelOf(tab), envs: targetsOf(tab) }] : []),
      ...(busy ? [{ kind: 'commit' as const, name: labelOf(tab), envs: tab.kind === 'multi' ? envsOf([...busy]) : targetsOf(tab) }] : []),
    ];
  });

  return {
    unapplied: tabs.filter(tabHasPending).map((tab) => ({ name: labelOf(tab), envs: targetsOf(tab) })),
    uncommitted,
    running: [...running, ...work.flatMap((w): RunningItem[] => (w.kind === 'commit' ? [] : [{ kind: w.kind, name: w.name, envs: [] }]))],
  };
};

export const nothingUnfinished = (u: Unfinished): boolean => u.unapplied.length + u.uncommitted.length + u.running.length === 0;
