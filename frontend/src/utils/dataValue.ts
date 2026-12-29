import { DataValue } from '../types';
import { canonicalNumber } from './canonicalNumber';
import { hasUnsafeNumber, isJsonNumber } from './losslessJson';

export const rawOf = (c: DataValue): string | number | boolean | object | null =>
  c.type === 'Null' || c.value === undefined || c.value === null ? null : c.value;

export const textOf = (c: DataValue): string => {
  const v = rawOf(c);
  if (v === null) return '';
  if (c.exact !== undefined) return c.exact;
  if (Object.is(v, -0) && c.type === 'Float') return '-0'; // String(-0) 은 '0' 이다
  return typeof v === 'object' ? JSON.stringify(v) : String(v);
};

/** 두 셀 값이 같은지 (둘 다 NULL 이거나 표시 문자열이 같으면 같음) */
export const valuesEqual = (a: DataValue, b: DataValue): boolean => {
  const x = rawOf(a);
  const y = rawOf(b);
  if (x === null || y === null) return x === y;
  return textOf(a) === textOf(b);
};

const isNumeric = (s: string) => s.trim() !== '' && !Number.isNaN(Number(s));

/** 숫자 입력 → 셀 값. JS 숫자로 옮기면 자릿수를 잃는 입력은 exact 에 그대로 담는다 */
const numberCell = (input: string, type: 'Int' | 'Float'): DataValue => {
  const text = input.trim();
  const value = Number(text);
  const digits = canonicalNumber(text);
  const integer = digits === null ? Number.isInteger(value) : /^-?\d+$/.test(digits);
  if (digits !== null && digits !== canonicalNumber(String(value))) {
    return { type: integer ? 'Int' : 'Float', value, exact: isJsonNumber(text) ? text : digits };
  }
  // Infinity 는 JSON 숫자로 보낼 수 없다 (null 이 된다): 글자로 보내면 DB 가 컬럼 형식으로 읽거나 오류를 낸다
  if (!Number.isFinite(value)) return { type: 'Text', value: text };
  if (type === 'Float' || !integer) return { type: 'Float', value };
  // 값은 정확하지만 64비트 정수보다 클 수 있다: 보낼 때 형식을 고르도록 표기를 남긴다
  return Number.isSafeInteger(value) || digits === null ? { type: 'Int', value: value || 0 } : { type: 'Int', value, exact: digits };
};

/** 편집 입력 문자열을 원본 값의 타입에 맞춰 DataValue 로 변환 (예: Text '007' 이 숫자 7 로 바뀌지 않도록) */
export const parseEdited = (input: string, original: DataValue): DataValue => {
  if (input.trim() === '') return { type: 'Null' };
  switch (original.type) {
    case 'Int':
    case 'Float':
      if (original.exact !== undefined && input.trim() === original.exact) return original; // 고치지 않음
      return isNumeric(input) ? numberCell(input, original.type) : { type: 'Text', value: input };
    case 'Bool':
      return /^(true|false)$/i.test(input.trim()) ? { type: 'Bool', value: input.trim().toLowerCase() === 'true' } : { type: 'Text', value: input };
    case 'Json':
      try {
        // 큰 숫자가 든 JSON 은 입력한 글자를 함께 지닌다 (풀어서 다시 쓰면 숫자가 바뀐다)
        return { type: 'Json', value: JSON.parse(input), ...(hasUnsafeNumber(input) ? { exact: input } : {}) };
      } catch {
        return { type: 'Text', value: input };
      }
    case 'DateTime':
      return { type: 'DateTime', value: input };
    case 'Text':
    case 'Bytes':
      return { type: 'Text', value: input };
    default: // Null 이었던 셀: 숫자처럼 보이면 숫자
      return isNumeric(input) ? numberCell(input, 'Int') : { type: 'Text', value: input };
  }
};
