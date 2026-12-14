/**
 * Monaco 기본 SQL 토크나이저를 확장한 에디터 언어.
 *
 * 기본 토크나이저는 스키마·테이블·컬럼을 모두 `identifier` 로 묶는다.
 * FROM / JOIN / INTO / UPDATE / TABLE / VIEW 뒤에 오는 이름(`schema.table` 포함)은
 * `table` 토큰으로 분리해 테이블 색을 따로 칠할 수 있게 한다.
 *
 * 기본 'sql' 언어는 지연 로딩되는 토크나이저 팩토리가 나중에 덮어쓸 수 있으므로
 * 별도 언어 ID 로 등록한다.
 *
 * 바인딩 변수(`:name`, `$name`, `$1`)는 `variable` 토큰으로 칠한다. 감지 규칙은 서버 VariableBinder 와 같다
 * (PostgreSQL 캐스트 `::type` 은 변수가 아니다. `v$session` 처럼 단어 중간의 `$` 는 이름의 일부).
 */
import { conf, language } from 'monaco-editor/languages/definitions/sql/sql.js';
import type { DatabaseKind } from '../types';
import { builtinFunctionsFor } from '../utils/sqlBuiltins';

export const SQL_LANGUAGE_ID = 'dbsql';

const upperAll = (words: unknown) => (words as string[]).map((w) => w.toUpperCase());

/** 에디터 Ctrl+클릭에서 사용자 프로시저/함수가 아닌 이름 (대문자) 캐시 */
const routineExcludeCache = new Map<DatabaseKind, ReadonlySet<string>>();

/**
 * 사용자 프로시저/함수가 아닌 이름 (대문자): 키워드·연산자와 그 DBMS 의 빌트인 함수.
 * Monaco 기본 목록의 내장 함수는 T-SQL 것이므로 SQL Server(와 알 수 없는 DBMS)에서만 더한다
 * (Oracle 에서 사용자가 만든 GETDATE 같은 함수는 Ctrl+클릭으로 열 수 있게)
 */
export const routineExcludeFor = (kind: DatabaseKind): ReadonlySet<string> => {
  let s = routineExcludeCache.get(kind);
  if (!s) {
    s = new Set([
      ...upperAll(language.keywords),
      ...upperAll(language.operators),
      ...(kind === 'mssql' || kind === 'custom' ? upperAll(language.builtinFunctions) : []),
      ...builtinFunctionsFor(kind),
    ]);
    routineExcludeCache.set(kind, s);
  }
  return s;
};

const QUOTED_NAME = /"[^"]*"|\[[^\]]*\]|`[^`]*`/;

const tokenizer = language.tokenizer as Record<string, unknown[]>;

const WORD = /[\w@#$]+/;

// 기본 규칙은 USER_ID, LEFT 처럼 내장 함수와 이름이 같은 단어를 모두 함수로 칠한다.
// 내장 함수는 '(' 가 뒤따를 때만 함수로 보고, 아니면 키워드 또는 identifier(컬럼명 등)로 본다.
const wordRules = [
  [
    /[\w@#$]+(?=\s*\()/,
    {
      cases: {
        // LEFT( / RIGHT( 는 연산자 목록에도 있으므로 함수를 먼저 본다.
        '@builtinFunctions': 'predefined',
        '@operators': 'keyword',
        '@keywords': 'keyword',
        '@default': 'identifier',
      },
    },
  ],
  [
    WORD,
    {
      cases: {
        '@operators': 'keyword',
        '@builtinVariables': 'predefined',
        '@keywords': 'keyword',
        '@default': 'identifier',
      },
    },
  ],
];

// INNER / OUTER / LEFT / AND / NULL 같은 단어형 연산자는 DataGrip 처럼 키워드로 칠한다.
// (위 cases 의 '@operators': 'keyword'. 기호 연산자는 기본 규칙대로 operator.)

// 바인딩 변수. `::` 를 먼저 연산자로 소비해 `a::int` 의 `:int` 가 변수로 보이지 않게 한다
export const variableRules = [
  [/::/, 'operator'],
  [/:[a-zA-Z_][\w]*/, 'variable'],
  [/\$[a-zA-Z0-9_]+/, 'variable'],
];

// A1.DEPT_ID 의 A1 처럼 '.' 앞의 한정자(별칭·테이블·스키마)는 테이블 색으로 칠한다.
const qualifierRule = [/[\w@#$]+(?=\.)/, 'table'];

const baseRoot = tokenizer.root.flatMap((rule) =>
  Array.isArray(rule) && rule[0] instanceof RegExp && rule[0].source === WORD.source
    ? [qualifierRule, ...wordRules]
    : [rule],
);

const dbSqlLanguage = {
  ...language,
  tokenizer: {
    ...tokenizer,
    root: [
      // 테이블 이름이 뒤따르는 키워드. 단어 경계로 update_time 같은 컬럼명은 제외한다.
      [/(?:from|join|into|update|table|view)\b/, { token: 'keyword', next: '@tableName' }],
      ...variableRules,
      ...baseRoot,
    ],
    tableName: [
      { include: '@whitespace' },
      { include: '@comments' },
      [QUOTED_NAME, { token: 'table', switchTo: '@tableAfter' }],
      // '.' 이 뒤따르면 스키마 이름. PUBLIC 처럼 키워드와 같은 이름도 포함한다.
      [/[\w@#$]+(?=\.)/, { token: 'table', switchTo: '@tableAfter' }],
      [
        /[\w@#$]+/,
        {
          cases: {
            '@keywords': { token: '@rematch', next: '@pop' },
            '@default': { token: 'table', switchTo: '@tableAfter' },
          },
        },
      ],
      [/./, { token: '@rematch', next: '@pop' }],
    ],
    tableAfter: [
      // schema.table
      [/\./, { token: 'delimiter', switchTo: '@tableName' }],
      // FROM a, b
      [/,/, { token: 'delimiter', switchTo: '@tableName' }],
      // FROM EMP A1 / FROM EMP AS A1: 별칭 선언도 한정자(A1.)와 같은 색으로 칠한다.
      [/\s+/, { token: 'white', switchTo: '@tableAlias' }],
      [/./, { token: '@rematch', next: '@pop' }],
    ],
    tableAlias: [
      { include: '@whitespace' },
      { include: '@comments' },
      [/as\b/, 'keyword'],
      [QUOTED_NAME, { token: 'table', switchTo: '@aliasAfter' }],
      [
        /[\w@#$]+/,
        {
          cases: {
            '@keywords': { token: '@rematch', next: '@pop' },
            '@default': { token: 'table', switchTo: '@aliasAfter' },
          },
        },
      ],
      [/./, { token: '@rematch', next: '@pop' }],
    ],
    aliasAfter: [
      // FROM a x, b y
      [/,/, { token: 'delimiter', switchTo: '@tableName' }],
      [/./, { token: '@rematch', next: '@pop' }],
    ],
  },
};

let registered = false;

/** 한 번만 등록한다. beforeMount 에서 호출. */
export const registerSqlLanguage = (monaco: any) => {
  if (registered) return;
  registered = true;
  monaco.languages.register({ id: SQL_LANGUAGE_ID, extensions: ['.sql'], aliases: ['SQL'] });
  monaco.languages.setLanguageConfiguration(SQL_LANGUAGE_ID, conf);
  monaco.languages.setMonarchTokensProvider(SQL_LANGUAGE_ID, dbSqlLanguage);
};
