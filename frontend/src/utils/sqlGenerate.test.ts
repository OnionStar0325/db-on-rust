import { describe, expect, it } from 'vitest';
import type { DatabaseKind, DataValue } from '../types';
import { DmlTarget, dmlUnavailable, generateDml, keyColumnsOf, quoteIdent } from './sqlGenerate';

const cols = [{ name: 'id' }, { name: 'name' }];
const row: DataValue[] = [{ type: 'Int', value: 1 }, { type: 'Text', value: "O'Neil" }];
const target = (kind: DatabaseKind, keyCols = [0]): DmlTarget => ({ kind, table: 'emp', schema: 'hr', columns: cols, keyCols });

describe('quoteIdent', () => {
  it('uses the database quoting style', () => {
    expect(quoteIdent('a"b', 'postgres')).toBe('"a""b"');
    expect(quoteIdent('a`b', 'mysql')).toBe('`a``b`');
    expect(quoteIdent('a]b', 'mssql')).toBe('[a]]b]');
  });
});

describe('keyColumnsOf', () => {
  it('matches server primary keys case-insensitively', () => {
    expect(keyColumnsOf(cols, ['ID'])).toEqual([0]);
  });
  it('is empty when a key column is missing from the result', () => {
    expect(keyColumnsOf(cols, ['id', 'dept'])).toEqual([]);
  });
  it('falls back to driver key flags', () => {
    expect(keyColumnsOf([{ name: 'a' }, { name: 'b', is_primary_key: true }], [])).toEqual([1]);
  });
});

describe('dmlUnavailable', () => {
  it('UPDATE/MERGE need key columns; INSERT never does', () => {
    const noKey = target('postgres', []);
    expect(dmlUnavailable('insert', noKey, [0, 1])).toBeNull();
    expect(dmlUnavailable('update', noKey, [0, 1])).toBe('noKey');
    expect(dmlUnavailable('merge', noKey, [0, 1])).toBe('noKey');
  });
  it('UPDATE needs a non-key column', () => {
    expect(dmlUnavailable('update', target('postgres'), [0])).toBe('onlyKeys');
  });
});

describe('generateDml', () => {
  it('INSERT / UPDATE', () => {
    expect(generateDml('insert', target('postgres'), [row], [0, 1])).toBe(`INSERT INTO "hr"."emp" ("id", "name") VALUES (1, 'O''Neil');`);
    expect(generateDml('update', target('mssql'), [row], [0, 1])).toBe(`UPDATE [hr].[emp] SET [name] = N'O''Neil' WHERE [id] = 1;`);
  });

  it('INSERT uses a placeholder table when the table is unknown', () => {
    expect(generateDml('insert', { ...target('postgres', []), table: null, schema: null }, [row], [1])).toBe(`INSERT INTO MY_TABLE ("name") VALUES ('O''Neil');`);
  });

  it('MERGE syntax per database', () => {
    expect(generateDml('merge', target('oracle'), [row], [1])).toBe(
      `MERGE INTO "hr"."emp" t USING (SELECT 1 AS "id", 'O''Neil' AS "name" FROM DUAL) s ON (t."id" = s."id") WHEN MATCHED THEN UPDATE SET t."name" = s."name" WHEN NOT MATCHED THEN INSERT ("id", "name") VALUES (s."id", s."name");`,
    );
    expect(generateDml('merge', target('postgres'), [row], [0, 1])).toBe(
      `INSERT INTO "hr"."emp" ("id", "name") VALUES (1, 'O''Neil') ON CONFLICT ("id") DO UPDATE SET "name" = EXCLUDED."name";`,
    );
    expect(generateDml('merge', target('mysql'), [row], [0, 1])).toBe(
      "INSERT INTO `hr`.`emp` (`id`, `name`) VALUES (1, 'O''Neil') ON DUPLICATE KEY UPDATE `name` = VALUES(`name`);",
    );
    expect(generateDml('merge', target('mssql'), [row], [0, 1])).toBe(
      "MERGE INTO [hr].[emp] AS t USING (VALUES (1, N'O''Neil')) AS s ([id], [name]) ON t.[id] = s.[id] WHEN MATCHED THEN UPDATE SET [name] = s.[name] WHEN NOT MATCHED THEN INSERT ([id], [name]) VALUES (s.[id], s.[name]);",
    );
  });

  it('MERGE with only key columns does not update', () => {
    expect(generateDml('merge', target('postgres'), [row], [0])).toBe(`INSERT INTO "hr"."emp" ("id") VALUES (1) ON CONFLICT ("id") DO NOTHING;`);
    expect(generateDml('merge', target('mysql'), [row], [0])).toBe('INSERT IGNORE INTO `hr`.`emp` (`id`) VALUES (1);');
  });

  it('returns an empty string when the statement cannot be made', () => {
    expect(generateDml('update', target('postgres', []), [row], [0, 1])).toBe('');
  });

  it('MERGE batches several rows per statement (100 rows each)', () => {
    const many: DataValue[][] = Array.from({ length: 205 }, (_, i) => [{ type: 'Int', value: i }, { type: 'Text', value: `n${i}` }]);
    for (const kind of ['oracle', 'postgres', 'mysql', 'mssql', 'sqlite'] as DatabaseKind[]) {
      const out = generateDml('merge', target(kind), many, [0, 1]);
      const statements = out.split(/;\n?/).filter((s) => s.trim());
      expect(statements.length, kind).toBe(3);
    }
    const two = generateDml('merge', target('oracle'), many.slice(0, 2), [0, 1]);
    expect(two).toContain(`FROM DUAL\n  UNION ALL SELECT 1 AS "id"`);
    expect(generateDml('merge', target('postgres'), many.slice(0, 2), [0, 1])).toContain(`VALUES (0, 'n0'),\n  (1, 'n1') ON CONFLICT`);
  });
});
