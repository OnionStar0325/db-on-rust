import React, { useEffect, useRef, useState } from 'react';
import { X, Play } from 'lucide-react';
import { formatKey } from '../utils/keyLabel';
import { useI18n } from '../i18n';

interface VariableModalProps {
  isOpen: boolean;
  onClose: () => void;
  variables: string[];
  onConfirm: (values: Record<string, string>) => void;
}

export const VariableModal: React.FC<VariableModalProps> = ({ isOpen, onClose, variables, onConfirm }) => {
  const { t } = useI18n();
  const [values, setValues] = useState<Record<string, string>>({});
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
  const visible = isOpen && variables.length > 0;

  const handleChange = (varName: string, val: string) => {
    setValues((prev) => ({ ...prev, [varName]: val }));
  };

  const handleRun = () => {
    onConfirm(values);
    onClose();
  };
  // 키 처리기는 창에 한 번 붙이므로 최신 값/콜백을 ref 로 읽는다
  const actions = useRef({ handleRun, onClose });
  actions.current = { handleRun, onClose };

  // 열리면 첫 입력 칸에 포커스 (에디터에 포커스가 남아 있으면 입력이 SQL 로 들어간다)
  useEffect(() => {
    if (!visible) return;
    const first = inputs.current[0];
    first?.focus();
    first?.select();
  }, [visible, variables]);

  // 키: Esc 닫기, Tab / Shift+Tab 입력 칸 사이 이동(끝에서 처음으로), Ctrl(Cmd)+Enter 입력한 값으로 실행.
  // 캡처 단계에서 받아 에디터 등 뒤쪽 화면의 같은 키(Ctrl+Enter 실행)가 동작하지 않게 한다
  useEffect(() => {
    if (!visible) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        actions.current.onClose();
      } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        e.stopPropagation();
        actions.current.handleRun();
      } else if (e.key === 'Tab' && !e.ctrlKey && !e.altKey && !e.metaKey) {
        const list = inputs.current.filter((x): x is HTMLInputElement => !!x);
        if (list.length === 0) return;
        e.preventDefault();
        e.stopPropagation();
        const at = list.indexOf(document.activeElement as HTMLInputElement);
        const next = at < 0 ? (e.shiftKey ? list.length - 1 : 0) : (at + (e.shiftKey ? -1 : 1) + list.length) % list.length;
        list[next].focus();
        list[next].select();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [visible]);

  if (!visible) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-lg shadow-2xl overflow-hidden text-jb-text">
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border bg-jb-header">
          <div className="flex items-center space-x-2">
            <span className="w-2 h-2 rounded-full bg-jb-warn"></span>
            <h3 className="text-sm font-semibold text-jb-text">{t('variable.title')}</h3>
          </div>
          <button onClick={onClose} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3 max-h-[60vh] overflow-y-auto">
          <p className="text-xs text-jb-muted">
            {t('variable.desc')}
          </p>
          <p className="text-[10px] text-jb-muted">{t('variable.keysHint')}</p>
          {variables.map((v, i) => (
            <div key={v} className="flex flex-col space-y-1">
              <label className="text-xs font-mono font-medium text-jb-warn">
                ${v} / :{v}
              </label>
              <input
                ref={(el) => {
                  inputs.current[i] = el;
                }}
                type="text"
                placeholder={t('variable.placeholder')}
                value={values[v] || ''}
                onChange={(e) => handleChange(v, e.target.value)}
                className="px-3 py-1.5 text-xs bg-jb-bg border border-jb-border rounded text-jb-text focus:outline-none focus:border-jb-accent font-mono"
              />
            </div>
          ))}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-jb-header border-t border-jb-border">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-jb-hover hover:bg-jb-border rounded text-jb-text transition"
          >
            {t('common.cancel')}
          </button>
          <button
            onClick={handleRun}
            className="flex items-center space-x-1 px-4 py-1.5 text-xs bg-jb-accent hover:brightness-110 rounded text-white font-medium transition"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span>{t('variable.run')}</span>
            <span className="opacity-70">{formatKey('Ctrl+Enter')}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
