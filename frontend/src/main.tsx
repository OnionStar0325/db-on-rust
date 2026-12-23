import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { I18nProvider } from './i18n';
import { SettingsProvider } from './settings';
import { MessageProvider } from './components/MessageDialog';
import { hydrateClientState } from './utils/clientState';
import { hydrateTabBodies } from './tabs/tabFiles';
import './index.css';

// 제목 표시줄(브라우저 탭·데스크톱 창 제목)에 버전을 표시한다
document.title = `db-on-rust ${__APP_VERSION__}`;

// 저장된 화면 상태(탭/설정/언어)를 먼저 localStorage 로 복원한 뒤 그린다.
// 데스크톱 앱은 실행할 때마다 포트(= origin)가 바뀌어 localStorage 가 비어 있기 때문이다.
hydrateClientState().then(() => hydrateTabBodies()).finally(() => {
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <I18nProvider>
        <SettingsProvider>
          <MessageProvider>
            <App />
          </MessageProvider>
        </SettingsProvider>
      </I18nProvider>
    </React.StrictMode>
  );
});
