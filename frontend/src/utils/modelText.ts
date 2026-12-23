/**
 * Monaco 모델의 전체 텍스트. getValue() 는 부를 때마다 문서 전체를 새 문자열로 만들므로(50만 줄이면 수십 MB),
 * 내용이 바뀌지 않은 동안은 한 번 만든 문자열을 함께 쓴다.
 */
interface TextModelLike {
  getValue(): string;
  getVersionId(): number;
}

const cache = new WeakMap<TextModelLike, { version: number; text: string }>();

export const modelText = (model: TextModelLike): string => {
  const version = model.getVersionId();
  const hit = cache.get(model);
  if (hit && hit.version === version) return hit.text;
  const text = model.getValue();
  cache.set(model, { version, text });
  return text;
};

/** 모델 내용이 text 와 같으면 true. 같으면 이후 modelText 가 이 문자열을 돌려준다 (같은 내용을 두 벌 두지 않게) */
export const modelTextIs = (model: TextModelLike, text: string): boolean => {
  if (modelText(model) !== text) return false;
  cache.set(model, { version: model.getVersionId(), text });
  return true;
};

/** 내용이 바뀌었을 때: 이전 내용을 붙들고 있지 않게 버린다 */
export const dropModelText = (model: TextModelLike) => {
  cache.delete(model);
};

/**
 * 에디터의 최신 내용을 담는 ref. 입력 때는 읽는 방법만 받아 두고(set) 실제 문자열은 처음 읽을 때 만든다.
 * 큰 문서에서 키 입력마다 전체 텍스트를 복사하지 않기 위한 것이다.
 */
export const lazyTextRef = (initial: string) => {
  let text = initial;
  let read: (() => string) | null = null;
  return {
    get current(): string {
      if (read) {
        text = read();
        read = null;
      }
      return text;
    },
    set current(value: string) {
      text = value;
      read = null;
    },
    defer(fn: () => string) {
      // 이전 내용을 붙들고 있지 않는다
      text = '';
      read = fn;
    },
  };
};
