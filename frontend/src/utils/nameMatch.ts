/**
 * 컬럼 이름 검색: 대소문자를 무시하고, `_` 는 건너뛸 수 있다.
 * `COL_ABC_DEF` 는 `abc`, `colab`, `olab`, `col_ab` 로 찾는다.
 * 돌려주는 값: 0 = 그대로 포함, 1 = `_` 를 빼야 포함, -1 = 없음 (작을수록 앞에 둔다)
 */
export const nameMatchRank = (name: string, query: string): number => {
  const n = name.toLowerCase();
  const q = query.trim().toLowerCase();
  if (!q || n.includes(q)) return 0;
  const bare = q.replace(/_/g, '');
  return bare && n.replace(/_/g, '').includes(bare) ? 1 : -1;
};
