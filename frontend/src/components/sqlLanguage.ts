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
 *
 * 내장 함수는 DBMS 마다 다르므로 DBMS 마다 언어를 하나씩 둔다 (`dbsql-oracle`). 탭의 모델은 접속한 DBMS 의 언어를 쓰고,
 * 접속이 바뀌면 언어를 바꾼다 (Editor.tsx). 함수 이름은 그 언어를 처음 쓸 때 받는다 (utils/sqlBuiltins.ts).
 */
import { conf, language } from 'monaco-editor/languages/definitions/sql/sql.js';
import type { DatabaseKind } from '../types';
import { type BuiltinSet, builtinsNow, loadBuiltins } from '../utils/sqlBuiltins';

/** 접속이 없을 때의 언어 */
export const SQL_LANGUAGE_ID = 'dbsql';

const KINDS: readonly DatabaseKind[] = ['oracle', 'mssql', 'mysql', 'postgres', 'sqlite', 'custom'];

/** 그 DBMS 의 에디터 언어 */
export const sqlLanguageFor = (kind: DatabaseKind): string => (kind === 'custom' ? SQL_LANGUAGE_ID : `${SQL_LANGUAGE_ID}-${kind}`);

/** 우리 SQL 언어 전부 (자동 완성·마우스 설명 제공자를 등록할 때) */
export const SQL_LANGUAGE_IDS: readonly string[] = KINDS.map(sqlLanguageFor);

const upperAll = (words: unknown) => (words as string[]).map((w) => w.toUpperCase());

/** 에디터 Ctrl+클릭에서 사용자 프로시저/함수가 아닌 이름 (대문자) 캐시. 함수 자료를 받으면 다시 만든다 */
const routineExcludeCache = new Map<DatabaseKind, { from: BuiltinSet | null; names: ReadonlySet<string> }>();

/**
 * 사용자 프로시저/함수가 아닌 이름 (대문자): 키워드·연산자와 그 DBMS 의 빌트인 함수.
 * 다른 DBMS 의 함수는 넣지 않는다 (Oracle 에서 사용자가 만든 GETDATE 같은 함수는 Ctrl+클릭으로 열 수 있게)
 */
export const routineExcludeFor = (kind: DatabaseKind): ReadonlySet<string> => {
  const from = builtinsNow(kind);
  if (!from) void loadBuiltins(kind);
  const have = routineExcludeCache.get(kind);
  if (have && have.from === from) return have.names;
  const names = new Set([...upperAll(language.keywords), ...upperAll(language.operators), ...(from?.names ?? [])]);
  routineExcludeCache.set(kind, { from, names });
  return names;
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
        // SYSDATE, CURRENT_DATE, @@ROWCOUNT 처럼 괄호 없이 쓰는 함수
        '@bareFunctions': 'predefined',
        '@operators': 'keyword',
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
      // FROM generate_series(1, 3), EXTRACT(YEAR FROM SYSDATE), TRIM('x' FROM UPPER(name)): 이름이 아니라 함수 호출
      [/[\w@#$]+(?=\s*\()/, { cases: { '@builtinFunctions': { token: '@rematch', next: '@pop' }, '@keywords': { token: '@rematch', next: '@pop' }, '@default': { token: 'table', switchTo: '@tableAfter' } } }],
      // '.' 이 뒤따르면 스키마 이름. PUBLIC 처럼 키워드와 같은 이름도 포함한다.
      [/[\w@#$]+(?=\.)/, { token: 'table', switchTo: '@tableAfter' }],
      [
        /[\w@#$]+/,
        {
          cases: {
            '@bareFunctions': { token: '@rematch', next: '@pop' },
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

/** 내장 함수 이름을 넣은 토크나이저 정의. VALUES 는 대부분 INSERT 의 절이므로 함수로 칠하지 않는다 */
export const languageWith = (set: BuiltinSet | null) => {
  const functions = [...(set?.byName.values() ?? [])].filter((f) => f.name !== 'VALUES');
  return {
    ...dbSqlLanguage,
    builtinFunctions: functions.filter((f) => !f.nocall).map((f) => f.name),
    bareFunctions: functions.filter((f) => f.bare).map((f) => f.name),
    builtinVariables: [],
  };
};

/** 함수 자료를 받지 못했을 때 다시 받기까지 */
const RETRY_MS = 5_000;

let registered = false;

/** 한 번만 등록한다. beforeMount 에서 호출. */
export const registerSqlLanguage = (monaco: any) => {
  if (registered) return;
  registered = true;
  for (const kind of KINDS) {
    const id = sqlLanguageFor(kind);
    monaco.languages.register({ id, extensions: kind === 'custom' ? ['.sql'] : [], aliases: kind === 'custom' ? ['SQL'] : [] });
    monaco.languages.setLanguageConfiguration(id, conf);
    // 함수 이름을 받은 뒤에 토크나이저를 만든다 (그 언어를 쓰는 모델이 처음 생길 때 한 번)
    monaco.languages.registerTokensProviderFactory(id, {
      create: async () => {
        const set = await loadBuiltins(kind);
        // 받지 못했으면 함수 색 없이 시작하고, 잠시 뒤 다시 받아 바꾼다
        if (!set) setTimeout(() => void loadBuiltins(kind).then((s) => s && monaco.languages.setMonarchTokensProvider(id, languageWith(s))), RETRY_MS);
        return languageWith(set);
      },
    });
  }
};
