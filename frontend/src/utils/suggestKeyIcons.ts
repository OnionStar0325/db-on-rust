/**
 * 자동 완성 목록의 컬럼 키 표시(PK·인덱스)를 아이콘으로 바꾸고, 아이콘에 마우스를 올리면 상세를 띄운다.
 * Monaco 는 항목의 오른쪽 설명(label.description)을 글자로만 그리므로, 설명 칸(.details-label)을 찾아
 * 그 글자(서버의 note)에 맞는 키 정보로 아이콘을 다시 그린다. 목록 줄은 재사용되므로 바뀔 때마다 다시 그린다.
 * DB 에서 온 이름은 textContent 로만 넣는다 (HTML 로 해석하지 않는다).
 */

export interface KeyIndex {
  name: string;
  unique: boolean;
  columns: string[];
  /** 인덱스 안에서 이 컬럼의 순서 (1부터) */
  position: number;
}

export interface KeyInfo {
  pk: boolean;
  indexes: KeyIndex[];
}

export interface KeyIconLabels {
  pk: string;
  pkTitle: string;
  indexes: (n: number) => string;
  unique: string;
  position: (n: number) => string;
}

/** 설명 글자(note) → 키 정보. 자동 완성 응답을 받을 때마다 채운다 */
const registry = new Map<string, KeyInfo>();
const REGISTRY_MAX = 2000;

export function registerKeyInfo(note: string, keys: KeyInfo) {
  if (registry.size > REGISTRY_MAX) registry.clear();
  registry.set(note, keys);
}

// lucide-react (ISC) 의 key, network 아이콘
const svg = (body: string) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
const KEY_SVG = svg('<path d="m15.5 7.5 2.3 2.3a1 1 0 0 0 1.4 0l2.1-2.1a1 1 0 0 0 0-1.4L19 4"/><path d="m21 2-9.6 9.6"/><circle cx="7.5" cy="15.5" r="5.5"/>');
const TREE_SVG = svg(
  '<rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/>',
);

const el = (tag: string, className: string, text?: string) => {
  const e = document.createElement(tag);
  e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
};

/** 설명 칸 하나를 아이콘으로 다시 그린다 */
function renderIcons(target: HTMLElement, note: string, keys: KeyInfo, labels: KeyIconLabels) {
  const box = el('span', 'inline-flex items-center gap-1.5 align-middle');
  box.dataset.keyIcons = note;
  if (keys.pk) {
    const pk = el('span', 'inline-flex items-center text-jb-key cursor-default');
    pk.dataset.keyIcon = 'pk';
    pk.setAttribute('role', 'img');
    pk.setAttribute('aria-label', labels.pk);
    pk.innerHTML = KEY_SVG;
    box.appendChild(pk);
  }
  if (keys.indexes.length) {
    const ix = el('span', 'inline-flex items-center gap-0.5 text-jb-icon cursor-default');
    ix.dataset.keyIcon = 'index';
    ix.setAttribute('role', 'img');
    ix.setAttribute('aria-label', labels.indexes(keys.indexes.length));
    ix.innerHTML = TREE_SVG;
    if (keys.indexes.length > 1) ix.appendChild(el('span', 'text-[10px] leading-none', String(keys.indexes.length)));
    box.appendChild(ix);
  }
  target.replaceChildren(box);
}

/** 아이콘 상세 팝업 내용 */
function tipContent(kind: 'pk' | 'index', column: string, keys: KeyInfo, labels: KeyIconLabels): HTMLElement {
  const root = el('div', 'space-y-1.5');
  if (kind === 'pk') {
    const head = el('div', 'flex items-center gap-1.5 font-semibold text-jb-key');
    head.innerHTML = KEY_SVG;
    head.appendChild(el('span', '', labels.pkTitle));
    root.appendChild(head);
    root.appendChild(el('div', 'text-jb-text', column));
    return root;
  }
  const head = el('div', 'flex items-center gap-1.5 font-semibold text-jb-text');
  head.innerHTML = TREE_SVG;
  head.appendChild(el('span', '', labels.indexes(keys.indexes.length)));
  root.appendChild(head);
  const bare = (c: string) => c.replace(/\s+(DESC|ASC)$/i, '').replace(/^["`[]|["`\]]$/g, '');
  for (const ix of keys.indexes) {
    const item = el('div', 'pl-1 border-l-2 border-jb-border');
    const line = el('div', 'flex items-center gap-1.5 pl-1.5');
    line.appendChild(el('span', 'font-semibold text-jb-text', ix.name));
    if (ix.unique) line.appendChild(el('span', 'text-[10px] px-1 rounded border border-jb-border text-jb-muted', labels.unique));
    line.appendChild(el('span', 'text-[10px] text-jb-muted', labels.position(ix.position)));
    item.appendChild(line);
    // 인덱스의 컬럼들: 이 컬럼은 강조
    const cols = el('div', 'pl-1.5 text-jb-muted');
    cols.appendChild(document.createTextNode('('));
    ix.columns.forEach((c, i) => {
      if (i) cols.appendChild(document.createTextNode(', '));
      const own = bare(c).toLowerCase() === column.toLowerCase();
      cols.appendChild(el('span', own ? 'text-jb-text font-semibold' : '', c));
    });
    cols.appendChild(document.createTextNode(')'));
    item.appendChild(cols);
    root.appendChild(item);
  }
  return root;
}

/**
 * 에디터의 자동 완성 목록에 키 아이콘과 상세 팝업을 붙인다. 돌려주는 함수로 해제한다.
 * labels 는 열 때마다 읽는다 (언어를 바꾸면 다음 표시부터 반영)
 */
export function installSuggestKeyIcons(editor: any, labels: () => KeyIconLabels): () => void {
  // 자동 완성 위젯의 DOM (fixedOverflowWidgets 라 에디터 노드 밖에 붙는다). 내부 API 를 못 찾으면 에디터 노드
  let host: HTMLElement | null = null;
  try {
    host = editor.getContribution?.('editor.contrib.suggestController')?.widget?.value?.element?.domNode ?? null;
  } catch {
    host = null;
  }
  host ??= editor.getDomNode?.() ?? null;
  if (!host) return () => {};
  let tip: HTMLElement | null = null;
  let anchor: HTMLElement | null = null;

  const hideTip = () => {
    tip?.remove();
    tip = null;
    anchor = null;
  };

  const scan = () => {
    for (const q of host.querySelectorAll<HTMLElement>('.monaco-list-row .details-label')) {
      const drawn = q.querySelector<HTMLElement>('[data-key-icons]');
      const note = drawn ? drawn.dataset.keyIcons! : q.textContent ?? '';
      const keys = note ? registry.get(note) : undefined;
      if (!keys || drawn) continue;
      renderIcons(q, note, keys, labels());
    }
    if (anchor && !anchor.isConnected) hideTip();
  };

  const observer = new MutationObserver(scan);
  observer.observe(host, { childList: true, subtree: true, characterData: true });

  const onOver = (e: MouseEvent) => {
    const icon = (e.target as HTMLElement).closest?.<HTMLElement>('[data-key-icon]');
    if (!icon || icon === anchor) return;
    const box = icon.closest<HTMLElement>('[data-key-icons]');
    const keys = box ? registry.get(box.dataset.keyIcons!) : undefined;
    if (!keys) return;
    hideTip();
    const row = icon.closest<HTMLElement>('.monaco-list-row');
    const column = row?.querySelector('.label-name')?.textContent ?? '';
    tip = el('div', 'fixed z-[200] max-w-[420px] px-2.5 py-2 rounded border border-jb-border bg-jb-panel text-[11px] font-mono shadow-lg pointer-events-none');
    tip.dataset.testid = 'key-tip';
    tip.setAttribute('role', 'tooltip');
    tip.appendChild(tipContent(icon.dataset.keyIcon === 'pk' ? 'pk' : 'index', column, keys, labels()));
    document.body.appendChild(tip);
    anchor = icon;
    // 아이콘 오른쪽 아래에 두되 화면 밖으로 나가면 안쪽으로
    const r = icon.getBoundingClientRect();
    const w = tip.offsetWidth;
    const h = tip.offsetHeight;
    const left = Math.max(4, Math.min(r.left, window.innerWidth - w - 4));
    const top = r.bottom + 4 + h > window.innerHeight ? Math.max(4, r.top - h - 4) : r.bottom + 4;
    tip.style.left = `${left}px`;
    tip.style.top = `${top}px`;
  };
  const onOut = (e: MouseEvent) => {
    if (!anchor) return;
    const to = e.relatedTarget as Node | null;
    if (!to || !anchor.contains(to)) hideTip();
  };

  host.addEventListener('mouseover', onOver);
  host.addEventListener('mouseout', onOut);
  const keyDown = editor.onKeyDown?.(() => hideTip());
  const blur = editor.onDidBlurEditorWidget?.(() => hideTip());

  return () => {
    observer.disconnect();
    host.removeEventListener('mouseover', onOver);
    host.removeEventListener('mouseout', onOut);
    keyDown?.dispose?.();
    blur?.dispose?.();
    hideTip();
  };
}
