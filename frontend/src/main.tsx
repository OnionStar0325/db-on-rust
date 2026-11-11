import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { I18nProvider } from './i18n';
import { SettingsProvider } from './settings';
import { MessageProvider } from './components/MessageDialog';
import './index.css';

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
