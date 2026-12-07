"""실제 SQLCipher(sqlcipher3, SQLCipher 4.x)로 암호화 DB 를 만들고, 열 때 쓸 설정과 기대값을 manifest.json 에 적는다."""
import json, os, sys, sqlcipher3

OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)
FILL = """
CREATE TABLE data (id INTEGER PRIMARY KEY, i INTEGER, r REAL, t TEXT, b BLOB);
CREATE INDEX data_i ON data (i);
CREATE VIEW v_data AS SELECT id, t FROM data WHERE i % 2 = 0;
WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 120)
INSERT INTO data (id, i, r, t, b)
SELECT x, x * 2654435761 % 1000003 - 500000, x * 3.14159 / 7,
       CASE WHEN x % 7 = 0 THEN NULL
            WHEN x = 3 THEN '한글 키 🔑 ''따옴표'' "큰따옴표" ' || x
            WHEN x = 10 THEN replace(hex(zeroblob(600)), '0', '가')
            ELSE 'row-' || x || '-값' END,
       CASE WHEN x % 5 = 0 THEN NULL ELSE CAST(printf('%08x%08x', x * 40503, x * 2654435761 % 4294967296) AS BLOB) END
FROM n;
CREATE TABLE other (k TEXT PRIMARY KEY, v BLOB);
INSERT INTO other VALUES ('a', zeroblob(3000)), ('b', x'00ff00ff');
"""
DIGEST = open(os.path.join(os.path.dirname(__file__), 'digest.sql'), encoding='utf-8').read()
HEX = '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
cases = [
    # name, pragmas before key, key pragma value, url query, url key
    ('sqlcipher4-default', [], "'secret'", 'cipher=sqlcipher', 'secret'),
    ('sqlcipher4-unicode-key', [], "'한글 키 🔑 ''q'' &=?%+'", 'cipher=sqlcipher', "한글 키 🔑 'q' &=?%+"),
    ('sqlcipher4-raw-key', [], f"\"x'{HEX}'\"", 'cipher=sqlcipher', f"x'{HEX}'"),
    ('sqlcipher3-compat', ['PRAGMA cipher_compatibility = 3'], "'secret'", 'cipher=sqlcipher&legacy=3', 'secret'),
    ('sqlcipher2-compat', ['PRAGMA cipher_compatibility = 2'], "'secret'", 'cipher=sqlcipher&legacy=2', 'secret'),
    ('sqlcipher1-compat', ['PRAGMA cipher_compatibility = 1'], "'secret'", 'cipher=sqlcipher&legacy=1', 'secret'),
    ('sqlcipher4-kdf-iter', ['PRAGMA kdf_iter = 64000'], "'secret'", 'cipher=sqlcipher&kdf_iter=64000', 'secret'),
    ('sqlcipher4-page-8192', ['PRAGMA cipher_page_size = 8192'], "'secret'", 'cipher=sqlcipher&legacy=4&legacy_page_size=8192', 'secret'),
]
manifest = []
for name, pre, keyv, query, ukey in cases:
    path = os.path.join(OUT, name + '.db')
    if os.path.exists(path):
        os.remove(path)
    c = sqlcipher3.connect(path)
    c.execute(f'PRAGMA key = {keyv}')
    for p in pre:
        c.execute(p)
    c.executescript(FILL)
    c.commit()
    digest = c.execute(DIGEST).fetchone()[0]
    sample = c.execute('SELECT t FROM data WHERE id = 3').fetchone()[0]
    c.close()
    manifest.append({'file': name + '.db', 'query': query, 'key': ukey, 'digest': digest, 'sample': sample})
    print(name, os.path.getsize(path))
# 평문 헤더 32바이트 (솔트를 따로 저장): cipher_plaintext_header_size + cipher_salt
name = 'sqlcipher4-plaintext-header'
path = os.path.join(OUT, name + '.db')
if os.path.exists(path):
    os.remove(path)
salt = '0123456789abcdef0123456789abcdef'
c = sqlcipher3.connect(path)
c.execute("PRAGMA key = 'secret'")
c.execute('PRAGMA cipher_plaintext_header_size = 32')
c.execute(f"PRAGMA cipher_salt = \"x'{salt}'\"")
c.executescript(FILL)
c.commit()
digest = c.execute(DIGEST).fetchone()[0]
sample = c.execute('SELECT t FROM data WHERE id = 3').fetchone()[0]
c.close()
manifest.append({'file': name + '.db', 'query': f'cipher=sqlcipher&plaintext_header_size=32&cipher_salt={salt}', 'key': 'secret', 'digest': digest, 'sample': sample})
print(name, os.path.getsize(path))
json.dump(manifest, open(os.path.join(OUT, 'manifest.json'), 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
