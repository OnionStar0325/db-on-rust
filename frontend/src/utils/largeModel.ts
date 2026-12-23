/**
 * Monaco 는 큰 문서에서 구문 색·접기·자동 줄바꿈을 끄지만, 모델을 만들 때 한 번만 판정한다.
 * 빈 탭에 큰 내용을 붙여넣어도 꺼지고 다시 작아지면 켜지도록 내용이 바뀐 뒤 다시 판정한다.
 * 모델은 그대로 두므로 실행 취소 기록이 남는다.
 */
/** Monaco 의 기준과 같다 (TextModel.LARGE_FILE_LINE_COUNT_THRESHOLD / LARGE_FILE_SIZE_THRESHOLD) */
const MAX_LINES = 300_000;
const MAX_CHARS = 20 * 1024 * 1024;

/** 큰 문서로 볼지. 이미 큰 문서면 기준의 90% 아래로 줄어야 보통으로 돌아간다 (경계에서 오가지 않게) */
export const isLargeText = (lines: number, chars: number, wasLarge: boolean): boolean => {
  const f = wasLarge ? 0.9 : 1;
  return lines > MAX_LINES * f || chars > MAX_CHARS * f;
};

/** 모델의 큰 문서 여부를 다시 판정해 적용한다. 바뀌었으면 새 상태, 그대로면 null */
export const updateLargeMode = (monaco: any, model: any): boolean | null => {
  // 공개 타입에 없는 메서드: Monaco 버전을 올려 없어지면 아무 것도 하지 않는다
  if (typeof model?.isTooLargeForTokenization !== 'function' || model.isDisposed()) return null;
  const was: boolean = model.isTooLargeForTokenization();
  const now = isLargeText(model.getLineCount(), model.getValueLength(), was);
  if (now === was) return null;
  model.isTooLargeForTokenization = () => now;
  // 언어를 바꿨다 되돌리면 이미 만든 구문 토큰을 버리고 새 판정으로 다시 시작한다
  const language = model.getLanguageId();
  monaco.editor.setModelLanguage(model, 'plaintext');
  monaco.editor.setModelLanguage(model, language);
  // 줄바꿈 계산은 모델을 붙일 때 정해지므로 다시 붙인다 (커서·스크롤·포커스 유지)
  for (const editor of monaco.editor.getEditors()) {
    if (editor.getModel() !== model) continue;
    const view = editor.saveViewState();
    const focused = editor.hasTextFocus();
    editor.setModel(null);
    editor.setModel(model);
    if (view) editor.restoreViewState(view);
    if (focused) editor.focus();
  }
  return now;
};
