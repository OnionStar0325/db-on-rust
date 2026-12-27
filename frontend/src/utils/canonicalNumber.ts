const NUMBER = /^([+-]?)(\d*)(?:\.(\d*))?(?:[eE]([+-]?\d{1,6}))?$/;

/** 이보다 긴 지수는 0 을 채우지 않고 지수로 적는다 */
const MAX_PAD = 400;

/**
 * 십진수 표기를 값이 같으면 같은 문자열이 되게 맞춘다 (1.0 → 1, 1e3 → 1000, -0.50 → -0.5).
 * 부동소수점을 거치지 않으므로 자릿수가 많아도 값이 바뀌지 않는다. 숫자 표기가 아니면 null.
 */
export const canonicalNumber = (text: string): string | null => {
  const m = NUMBER.exec(text.trim());
  if (!m) return null;
  const frac = m[3] ?? '';
  let digits = m[2] + frac;
  if (digits === '') return null;
  let exp = Number(m[4] ?? 0) - frac.length;
  digits = digits.replace(/^0+/, '');
  if (digits === '') return '0';
  let end = digits.length;
  while (digits.charCodeAt(end - 1) === 48) end--;
  exp += digits.length - end;
  digits = digits.slice(0, end);
  const sign = m[1] === '-' ? '-' : '';
  if (Math.abs(exp) > MAX_PAD) return `${sign}${digits}e${exp}`;
  if (exp >= 0) return sign + digits + '0'.repeat(exp);
  const point = digits.length + exp;
  return point > 0 ? `${sign}${digits.slice(0, point)}.${digits.slice(point)}` : `${sign}0.${'0'.repeat(-point)}${digits}`;
};
