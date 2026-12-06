import React, { createContext, useCallback, useContext, useEffect, useMemo, useState } from 'react';
import { setStoredItem } from '../utils/clientState';
import { ko, MessageKey } from './locales/ko';
import { en } from './locales/en';
import { formatKeysInText, isMac } from '../utils/keyLabel';

/** 단축키 표기를 Mac 기호로 바꿀지 (한 번만 판단) */
const MAC = isMac();

/**
 * 경량 i18n. 언어 추가 방법:
 *  1) locales/xx.ts 작성 (Record<MessageKey, string>)
 *  2) 아래 LOCALES 에 등록
 */
export const LOCALES = {
  ko: { label: '한국어', messages: ko as Record<MessageKey, string> },
  en: { label: 'English', messages: en },
} as const;

export type Lang = keyof typeof LOCALES;
export type { MessageKey };

const STORAGE_KEY = 'dbms.lang';
const FALLBACK: Lang = 'ko';

const isLang = (v: unknown): v is Lang => typeof v === 'string' && v in LOCALES;

const detectLang = (): Lang => {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (isLang(saved)) return saved;
  } catch {
    /* storage 접근 불가 시 무시 */
  }
  const nav = (navigator.language || '').slice(0, 2).toLowerCase();
  return isLang(nav) ? nav : FALLBACK;
};

export type TFunction = (key: MessageKey, params?: Record<string, string | number>) => string;

interface I18nContextValue {
  lang: Lang;
  setLang: (lang: Lang) => void;
  t: TFunction;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export const I18nProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const [lang, setLangState] = useState<Lang>(detectLang);

  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);

  const setLang = useCallback((next: Lang) => {
    setLangState(next);
    try {
      setStoredItem(STORAGE_KEY, next);
    } catch {
      /* 무시 */
    }
  }, []);

  const t = useCallback<TFunction>(
    (key, params) => {
      const template = LOCALES[lang].messages[key] ?? ko[key] ?? key;
      const text = params ? template.replace(/\{(\w+)\}/g, (m, name) => (name in params ? String(params[name]) : m)) : template;
      // macOS: 문구 안의 단축키(Ctrl+Enter 등)를 Mac 기호(⌘↩)로 보여 준다
      return MAC ? formatKeysInText(text, true) : text;
    },
    [lang],
  );

  const value = useMemo(() => ({ lang, setLang, t }), [lang, setLang, t]);
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
};

export const useI18n = (): I18nContextValue => {
  const ctx = useContext(I18nContext);
  if (!ctx) throw new Error('useI18n must be used within I18nProvider');
  return ctx;
};
