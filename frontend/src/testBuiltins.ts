/** 시험에서 쓰는 내장 함수 자료: 서버가 주는 것과 같은 파일을 읽는다 */
import fs from 'node:fs';
import path from 'node:path';
import type { DatabaseKind } from './types';
import { type BuiltinData, type BuiltinSet, setBuiltins } from './utils/sqlBuiltins';

export const BUILTIN_KINDS = ['oracle', 'mssql', 'mysql', 'postgres', 'sqlite'] as const;

export const readBuiltins = (kind: (typeof BUILTIN_KINDS)[number]): BuiltinData =>
  JSON.parse(fs.readFileSync(path.resolve(__dirname, `../../crates/db-core/builtins/${kind}.json`), 'utf8'));

/** 모든 DBMS 의 자료를 넣는다 (custom 은 이름을 모은 것) */
export const loadTestBuiltins = (): Record<DatabaseKind, BuiltinSet> => {
  const all = BUILTIN_KINDS.map((k) => [k, setBuiltins(k, readBuiltins(k))] as const);
  const names = new Set(all.flatMap(([, s]) => [...s.names]));
  const custom = setBuiltins('custom', { db: 'custom', version: '', base: '', functions: [...names].map((name) => ({ name, kind: '', url: '' })) });
  return { ...Object.fromEntries(all), custom } as Record<DatabaseKind, BuiltinSet>;
};
