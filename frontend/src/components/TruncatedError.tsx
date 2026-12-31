import React from 'react';
import { useHoverPopup } from './HoverPopup';
import { useI18n } from '../i18n';
import { localizeServerNote } from '../utils/serverNotes';

interface TruncatedErrorProps {
  /** 전체 오류 메시지 */
  text: string;
  className?: string;
}

/**
 * 오류 문구를 보이는 너비 안에서 한 줄로 줄여(말줄임) 보여 주고,
 * 마우스를 올리거나 키보드로 포커스하면 전체 메시지를 별도 팝업으로 보여 준다.
 * 팝업은 body 에 그려서 사이드바의 overflow 에 잘리지 않으며, 마우스를 팝업으로 옮기면 남아 있어 문구를 선택·복사할 수 있다.
 */
export const TruncatedError: React.FC<TruncatedErrorProps> = ({ text, className = '' }) => {
  const { t } = useI18n();
  const shown = localizeServerNote(text, t);
  const tip = useHoverPopup<HTMLSpanElement>();
  return (
    <>
      <span
        ref={tip.ref}
        tabIndex={0}
        data-testid="truncated-error"
        onMouseEnter={tip.show}
        onMouseLeave={tip.hideSoon}
        onFocus={tip.show}
        onBlur={tip.hide}
        onKeyDown={tip.onKeyDown}
        className={`block min-w-0 truncate outline-none focus-visible:ring-1 focus-visible:ring-jb-accent ${className}`}
      >
        {shown}
      </span>
      {tip.render(<div className="font-mono whitespace-pre-wrap break-words">{shown}</div>, 'error-tip')}
    </>
  );
};
