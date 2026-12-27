import { DataValue } from '../types';

export const rawOf = (c: DataValue): string | number | boolean | object | null =>
  c.type === 'Null' || c.value === undefined || c.value === null ? null : c.value;

export const textOf = (c: DataValue): string => {
  const v = rawOf(c);
  if (v === null) return '';
  if (c.exact !== undefined) return c.exact;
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

/** 편집 입력 문자열을 원본 값의 타입에 맞춰 DataValue 로 변환 (예: Text '007' 이 숫자 7 로 바뀌지 않도록) */
export const parseEdited = (input: string, original: DataValue): DataValue => {
  if (input.trim() === '') return { type: 'Null' };
  switch (original.type) {
    case 'Int':
    case 'Float':
      return isNumeric(input) ? { type: original.type === 'Int' && Number.isInteger(Number(input)) ? 'Int' : 'Float', value: Number(input) } : { type: 'Text', value: input };
    case 'Bool':
      return /^(true|false)$/i.test(input.trim()) ? { type: 'Bool', value: input.trim().toLowerCase() === 'true' } : { type: 'Text', value: input };
    case 'Json':
      try {
        return { type: 'Json', value: JSON.parse(input) };
      } catch {
        return { type: 'Text', value: input };
      }
    case 'DateTime':
      return { type: 'DateTime', value: input };
    case 'Text':
    case 'Bytes':
      return { type: 'Text', value: input };
    default: // Null 이었던 셀: 숫자처럼 보이면 숫자
      return isNumeric(input) ? { type: 'Int', value: Number(input) } : { type: 'Text', value: input };
  }
};
