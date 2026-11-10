import React from 'react';
import { Languages } from 'lucide-react';
import { LOCALES, Lang, useI18n } from '../i18n';

export const LanguageSwitcher: React.FC = () => {
  const { lang, setLang, t } = useI18n();
  return (
    <label className="flex items-center space-x-1 text-jb-muted" title={t('common.language')}>
      <Languages className="w-3 h-3" />
      <select
        value={lang}
        onChange={(e) => setLang(e.target.value as Lang)}
        className="bg-transparent text-[11px] text-jb-text focus:outline-none cursor-pointer"
      >
        {(Object.keys(LOCALES) as Lang[]).map((l) => (
          <option key={l} value={l} className="bg-jb-panel">
            {LOCALES[l].label}
          </option>
        ))}
      </select>
    </label>
  );
};
