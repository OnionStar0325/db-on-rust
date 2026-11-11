import { ConnectionProfile } from '../types';

/** 접속 그룹 한 칸. name 이 null 이면 미분류 */
export interface Section {
  name: string | null;
  items: ConnectionProfile[];
}

export interface LayoutItem {
  id: string;
  group: string | null;
}

/** 접속 목록과 그룹 순서로 화면용 구간을 만든다 (미분류가 맨 위, 이어서 그룹 순서대로 — 빈 그룹도 포함). */
export const buildSections = (connections: ConnectionProfile[], groups: string[]): Section[] => {
  const known = new Set(groups);
  const extra: string[] = [];
  for (const c of connections) {
    if (c.group && !known.has(c.group) && !extra.includes(c.group)) extra.push(c.group);
  }
  const names = [...groups, ...extra];
  return [
    { name: null, items: connections.filter((c) => !c.group) },
    ...names.map((n) => ({ name: n, items: connections.filter((c) => c.group === n) })),
  ];
};

export const flattenSections = (sections: Section[]): ConnectionProfile[] => sections.flatMap((s) => s.items);

/** 서버에 보낼 레이아웃 (그룹 순서 + 접속의 순서/그룹) */
export const toLayout = (sections: Section[]): { groups: string[]; items: LayoutItem[] } => ({
  groups: sections.filter((s) => s.name !== null).map((s) => s.name as string),
  items: sections.flatMap((s) => s.items.map((c) => ({ id: c.id, group: s.name }))),
});

const clone = (sections: Section[]): Section[] => sections.map((s) => ({ name: s.name, items: [...s.items] }));

export type ConnectionTarget = { kind: 'conn'; id: string; after: boolean } | { kind: 'group'; name: string | null };

/** 접속을 다른 접속 앞/뒤 또는 그룹 끝으로 옮긴다. */
export const moveConnection = (sections: Section[], dragId: string, target: ConnectionTarget): Section[] => {
  const next = clone(sections);
  let dragged: ConnectionProfile | undefined;
  for (const s of next) {
    const i = s.items.findIndex((c) => c.id === dragId);
    if (i >= 0) {
      dragged = s.items.splice(i, 1)[0];
      break;
    }
  }
  if (!dragged) return sections;

  if (target.kind === 'group') {
    const dest = next.find((s) => s.name === target.name);
    if (!dest) return sections;
    dest.items.push(dragged);
  } else {
    const dest = next.find((s) => s.items.some((c) => c.id === target.id));
    if (!dest) return sections;
    const at = dest.items.findIndex((c) => c.id === target.id);
    dest.items.splice(target.after ? at + 1 : at, 0, dragged);
  }
  return next;
};

/** 그룹을 다른 그룹 앞/뒤로 옮긴다 (미분류는 항상 맨 위). */
export const moveGroup = (sections: Section[], dragName: string, targetName: string, after: boolean): Section[] => {
  if (dragName === targetName) return sections;
  const next = clone(sections);
  const from = next.findIndex((s) => s.name === dragName);
  if (from < 0) return sections;
  const [moved] = next.splice(from, 1);
  const to = next.findIndex((s) => s.name === targetName);
  if (to < 0) return sections;
  next.splice(after ? to + 1 : to, 0, moved);
  return next;
};

export const renameGroup = (sections: Section[], from: string, to: string): Section[] =>
  sections.map((s) => (s.name === from ? { ...s, name: to } : s));

/** 그룹을 지우고 그 안의 접속은 미분류로 보낸다. */
export const deleteGroup = (sections: Section[], name: string): Section[] => {
  const next = clone(sections);
  const gone = next.findIndex((s) => s.name === name);
  if (gone < 0) return sections;
  const [removed] = next.splice(gone, 1);
  next[0].items.push(...removed.items); // next[0] 은 항상 미분류
  return next;
};

export const addGroup = (sections: Section[], name: string): Section[] =>
  sections.some((s) => s.name === name) ? sections : [...clone(sections), { name, items: [] }];
