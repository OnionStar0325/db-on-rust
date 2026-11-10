import { DatabaseKind } from '../types';

/** 접속 URL 스킴으로 DB 종류를 판별한다. */
export const dbKindFromUrl = (url: string): DatabaseKind =>
  url.startsWith('sqlite')
    ? 'sqlite'
    : url.startsWith('postgres')
    ? 'postgres'
    : url.startsWith('mysql')
    ? 'mysql'
    : url.startsWith('oracle')
    ? 'oracle'
    : 'mssql';
