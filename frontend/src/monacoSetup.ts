/**
 * Monaco 에디터를 앱 번들에서 불러오도록 설정한다.
 *
 * `@monaco-editor/react` 는 따로 설정하지 않으면 실행할 때마다 jsDelivr CDN 에서 에디터 스크립트를 받아 온다.
 * 그 스크립트는 이 앱과 같은 출처에서 실행되므로(저장된 접속으로 SQL 을 실행할 수 있다) 외부에서 받지 않는다.
 * 인터넷이 없는 환경에서도 에디터가 뜬다.
 *
 * 언어는 직접 등록하는 `dbsql` 하나만 쓰므로(sqlLanguage.ts) 내장 언어가 없는 에디터 본체만 넣는다.
 * 버전은 package.json 의 monaco-editor 로 고정된다.
 */
import { loader } from '@monaco-editor/react';
// 에디터 기능(찾기, 자동 완성, 접기 등)을 등록한다. 타입이 있는 API 는 editor.api 에서 가져온다.
import 'monaco-editor/esm/vs/editor/edcore.main.js';
import * as monaco from 'monaco-editor/esm/vs/editor/editor.api.js';
import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker.js?worker';

// 에디터 워커(단어 기반 제안, 링크 찾기 등)도 번들에 넣은 것을 쓴다
self.MonacoEnvironment = { getWorker: () => new EditorWorker() };

loader.config({ monaco });
