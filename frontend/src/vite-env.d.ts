/// <reference types="vite/client" />

// Monaco 기본 SQL 언어 정의 (타입 선언이 배포되지 않음)
declare module 'monaco-editor/languages/definitions/sql/sql.js' {
  export const conf: any;
  export const language: any;
}

/** 앱 버전 (vite.config.ts 가 Cargo.toml 에서 읽어 넣는다) */
declare const __APP_VERSION__: string;
