//! 포맷팅이 토큰을 쪼개거나 붙여 문장의 뜻을 바꾸지 않는지 본다.
//!
//! 포맷터의 토크나이저가 잘못 나눈 것도 찾아야 하므로, 여기서는 DB 의 표기 규칙대로 따로 만든 작은 토크나이저로
//! 포맷 전후를 비교한다. 공백과 따옴표 없는 단어의 대소문자만 다를 수 있다. 두 번 포맷한 결과도 같아야 한다.

use db_core::DatabaseKind;
use db_formatter::{scan, FormatMode, FormatterConfig, SqlFormatter};
use sqlparser::dialect::{Dialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Db {
    Oracle,
    Mssql,
    Mysql,
    Postgres,
    Sqlite,
}
use Db::*;

const ALL: [Db; 5] = [Oracle, Mssql, Mysql, Postgres, Sqlite];

/// db-server 의 `dialect_for` 와 같다
fn dialect(db: Db) -> Box<dyn Dialect> {
    match db {
        Oracle => Box::new(GenericDialect {}),
        Mssql => Box::new(MsSqlDialect {}),
        Mysql => Box::new(MySqlDialect {}),
        Postgres => Box::new(PostgreSqlDialect {}),
        Sqlite => Box::new(SQLiteDialect {}),
    }
}

fn format(sql: &str, db: Db, mode: FormatMode) -> String {
    format_for(sql, db, mode, &[])
}

/// `targets` 에 MySQL 이나 SQL Server 가 있으면 이름을 그대로 둔다
fn format_for(sql: &str, db: Db, mode: FormatMode, targets: &[DatabaseKind]) -> String {
    try_format(sql, db, mode, targets).unwrap_or_else(|| sql.to_string())
}

/// 토큰이 달라져 원문을 돌려줄 자리면 `None`. 안전장치가 포맷터의 잘못을 가리지 않게 한다
fn try_format(sql: &str, db: Db, mode: FormatMode, targets: &[DatabaseKind]) -> Option<String> {
    let plain = if db == Oracle { db_core::plain_q_quotes(sql) } else { None };
    SqlFormatter::new(FormatterConfig::default()).try_format(sql, plain.as_deref().unwrap_or(sql), dialect(db).as_ref(), mode, targets)
}

// ───────────── 비교 ─────────────

fn scan_db(db: Db) -> scan::Db {
    match db {
        Oracle => scan::Db::Oracle,
        Mssql => scan::Db::Mssql,
        Mysql => scan::Db::Mysql,
        Postgres => scan::Db::Postgres,
        Sqlite => scan::Db::Sqlite,
    }
}

/// 포맷터의 토크나이저와 따로 만든 토크나이저([`scan`])로 나눈다
fn lex(sql: &str, db: Db) -> Vec<String> {
    scan::tokens(sql, scan_db(db)).unwrap_or_else(|| panic!("cannot tokenize: {sql}"))
}

/// AST 방식에서만 바뀌어도 되는 표기
fn normalized(tokens: Vec<String>, mode: FormatMode) -> Vec<String> {
    match mode {
        FormatMode::Layout => tokens,
        FormatMode::Ast => tokens
            .into_iter()
            .filter(|t| !matches!(t.as_str(), "AS" | "INNER" | "OUTER"))
            .map(|t| if t == "!=" { "<>".into() } else { t })
            .collect(),
    }
}

/// 포맷 전후의 토큰이 같고 두 번 포맷해도 같은지. 다르면 무엇이 다른지 돌려준다
fn check(sql: &str, db: Db) -> Vec<String> {
    let mut bad = Vec::new();
    let both: &[DatabaseKind] = &[DatabaseKind::Mysql, DatabaseKind::Mssql];
    for (mode, targets) in [FormatMode::Layout, FormatMode::Ast].into_iter().flat_map(|m| [(m, &[][..]), (m, &both[..1]), (m, &both[1..])]) {
        let once = format_for(sql, db, mode, targets);
        let (before, after) = (normalized(lex(sql, db), mode), normalized(lex(&once, db), mode));
        if before != after {
            let k = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
            bad.push(format!("{db:?} {mode:?} {targets:?}: {:?} -> {:?}\n    {sql}\n    => {once}", before.get(k), after.get(k..(k + 2).min(after.len()))));
            continue;
        }
        let twice = format_for(&once, db, mode, targets);
        if twice != once {
            bad.push(format!("{db:?} {mode:?} {targets:?} is not idempotent\n    {sql}\n    => {once}\n    => {twice}"));
        }
    }
    bad
}

fn assert_all(cases: impl IntoIterator<Item = (Db, String)>) {
    let bad: Vec<String> = cases.into_iter().flat_map(|(db, sql)| check(&sql, db)).collect();
    assert!(bad.is_empty(), "{} problems\n{}", bad.len(), bad.join("\n"));
}

// ───────────── 표기 ─────────────

/// 다섯 DB 에 모두 있는 식
const COMMON: &[&str] = &[
    "1", "1.5", ".5", "1.", "1e3", "1E+3", "1.5e-3", "-1", "- 1", "- -1", "-(-1)", "+1", "a-1", "a - 1", "a*-1", "a=-1", "a>-1", "a/2",
    "'x'", "'it''s'", "''", "'a -- b'", "'a /* b */'", "'a\nb'", "'한글'", "n.a", "count(*)", "a <> 1", "a!=1", "a<=1", "a>=1",
    "\"Mixed Name\"", "t.\"Mixed Name\"", "\"a\"\"b\"", "a /* c */ + 1", "/* c */ a", "a -- c\n + 1", "coalesce(a, -- c\n 1)", "(a -- c\n)",
    "case when a = 1 then 'x' else 'y' end", "case a when 1 then - 1 when 2 then -2 else 0 end", "cast(a as int)", "(select max(b) from u)",
    "(select max(b) from u -- c\n)", "a in (1, 2)", "a between -1 and +1", "a is not null", "not a = 1", "a like 'x%' escape '!'",
];

fn exprs(db: Db) -> &'static [&'static str] {
    match db {
        Oracle => &[
            "0.1f", "0.1F", "0.1d", "0.1D", ".5f", "1e3d", "1e3f", "1e-3f", "1E+3D", "1f", "1d", "1.f", "-0.1f", "0.1f+1d", "a*2d", "f(1f,2d)",
            "N'x'", "n'x'", "q'[It's]'", "Q'{a}'", "nq'!a'b!'", "q'(a)'||'b'", "'C:\\'", ":1", ":a", ":a+1", "&v", "&&v", "'&v'", "a||'b'||c",
            "a ^= 1", "a^=1", "v$x", "a#", "a$b", "x$y$z", "a#b", "date '2020-01-01'", "date'2020-01-01'", "timestamp '2020-01-01 00:00:00'",
            "interval '1' day", "interval '1-2' year to month", "interval '3' day(3) to second(2)", "connect_by_root a", "prior a", "s.nextval", "f(p=>1)", "f(p => 1)",
            "sum(a) over (partition by b order by c)", "max(a) keep (dense_rank last order by b)", "listagg(a, ',') within group (order by a)",
            "a@link", "pkg.f@link(1)", "a multiset union b", "extract(day from a)", "trim(both 'x' from a)", "${v}", "#{v}", "a_${v}_b",
        ],
        Mssql => &[
            "0xFF", "0xff", "0XFF", "0x", "N'x'", "n'x'", "'a\\'", "[a b]", "[a]]b]", "t.[a b]", "dbo..x", "@v", "@@rowcount", "@v+1", "$5.00", "$5", "-$1.5",
            "a%2", "a%b", "a&1", "a&b", "a|b", "a^b", "~a", "a&~b", "a=~b", "a!<1", "a!>1", "a+'x'", "#a", "{d '2020-01-01'}", "{fn now()}", "{ts '2020-01-01 00:00:00'}",
            "a collate Latin1_General_CI_AS", "a at time zone 'UTC'", "$identity", "next value for s", "convert(varchar(10), a, 120)", ":a", "?",
            "sum(a) over (order by b rows between 1 preceding and current row)", "iif(a = 1, 0x01, 0x02)",
        ],
        Mysql => &[
            "0xFF", "0x1f", "0b01", "0b1011", "x'1F'", "X'1f'", "b'01'", "B'01'", "N'x'", "n'x'", "_utf8mb4'x'", "_utf8mb4 'x'", "_latin1 x'41'", "'it\\'s'", "\"a b\"", "\"it's\"",
            "'a' 'b'", "'a'\n'b'", "`a b`", "`a``b`", "t.`a b`", "@v", "@`v w`", "@'v w'", "@\"v w\"", "@@global.x", "@@x", "@v:=1", "@v := @v + 1", "a->'$.x'", "a->>'$.x'",
            "a<=>b", "a&&b", "a||b", "!a", "a&b", "a&1", "a|b", "a^b", "a<<2", "a>>2", "~a", "a%2", "a div b", "a mod b", "a xor b", "a regexp 'x'", "a rlike b", "a sounds like b",
            "binary a", "a--1", "a - -1", "a -- c\n", "a # c\n", "a --\n", "a --\n + 1", "a /*! + 1 */", "1a", "t.1a", "?", ":a", "now() - interval 1 week", "a + interval 1 day_hour", "interval 1 day + a",
            "a collate utf8mb4_bin", "match(a) against ('x' in boolean mode)", "a$b", "'a\\\\'", "${v}", "a_${v}_b", "a member of(b)", "count(distinct a)",
        ],
        Postgres => &[
            "0xFF", "0xff", "0x1F_FF", "0b101", "0o17", "1_000", "1_000.5", "1_500e1_0", "E'a\\'b'", "e'\\n'", "x'1F'", "X'1f'", "b'01'", "B'01'", "N'x'", "U&'d\\0061t'", "U&\"d\\0061t\"",
            "$$a'b$$", "$$a;b$$", "$q$a $$ b$q$", "$1", "$1::int", ":a", ":a::int", "a::int", "a :: int", "a::numeric(10,2)", "a::int[]", "a::double precision", "a::character varying", "a::timestamp with time zone",
            "'a'\n'b'", "'a'::text", "a->'b'", "a->>'b'", "a->-1", "a -> -1", "a#>'{x}'", "a#>>'{x}'", "a@>b", "a <@ b", "a @> '{}'", "a ? 'x'", "a ?'x'", "a?'x'", "f(?,1)", "f(?)", "a #b", "a ?| b", "a ?& b", "a #- '{x}'", "a @? '$.x'", "a @@ b",
            "a||b", "a&&b", "a-|-b", "a<->b", "a <-> b", "a<=>b", "a <#> b", "a~b", "a~*b", "a!~b", "a!~*b", "a ~~ b", "a !~~* b", "a^2", "|/a", "||/a", "@a", "@ -5", "~ -1", "~a", "- @ a", "a#b", "a # b", "a<<2", "a %2", "a%b",
            "a = any(b)", "a=ANY('{1,2}')", "array[1,2]", "array[[1,2],[3,4]]", "a[1]", "a[1:2]", "a[i]", "a[1][2]", "(array[1,2])[1]", "a operator(pg_catalog.+) b", "a is distinct from b", "a isnull", "a notnull", "a similar to b",
            "interval '1 day'", "date '2020-01-01'", "(a).b", "(t).*", "row(1, 2)", "f(p=>1)", "f(p := 1)", "count(*) filter (where a = 1)", "a at time zone 'UTC'", "a collate \"C\"", "a$b", "${v}", "#{v}", "a_${v}_b", "?",
        ],
        Sqlite => &[
            "0xFF", "0xff", "1_000", "x'1F'", "X'1f'", "[a b]", "`a b`", "?", "?1", ":a", "@a", "$a", "a->'$.x'", "a->>'$.x'", "a==1", "a||b", "a<<2", "a&b", "a|b", "~a", "a%2", "a glob 'x*'",
            "a match b", "a regexp b", "a isnull", "a notnull", "a not null", "a is not b", "a collate nocase", "current_timestamp", "'a\\'", "${v}",
        ],
    }
}

const PAD: &str = "a_very_long_column_name_to_force_line_breaks";

/// 식 하나를 절마다, 줄이 나뉘는 자리마다 넣어 본다
fn check_expressions(db: Db) {
    let mut cases = Vec::new();
    for e in COMMON.iter().chain(exprs(db)) {
        for sql in [
            format!("select {e} from t"),
            format!("select {e} as x, {e} from t"),
            format!("select {e}, {e} from t where b = {e} and c > 0 or {e} = b order by {e}"),
            format!("select f({PAD}, {e}, {PAD}, g({e})) from t"),
            format!("select {PAD} || {e} || {PAD} || {PAD} from t"),
            format!("select case when {PAD} = {e} then {e} when b = 1 then {PAD} else {e} end from t"),
            format!("select b from t where (({PAD} = {e} or {e} = {PAD}) and ({e} = 1 or {PAD} = 2)) group by {e} having {e} = 1"),
            format!("with w as (select {e} from t) select * from w join u on w.a = {e} and u.b = {e}"),
            format!("insert into t (a, b) values ({e}, {e})"),
            format!("update t set a = {e}, b = {e} where c = {e}"),
            format!("delete from t where a = {e}"),
            format!("begin\n  x := {e};\nend"),
        ] {
            cases.push((db, sql));
        }
    }
    assert_all(cases);
}

#[test]
fn oracle_expressions_keep_their_tokens() {
    check_expressions(Oracle);
}

#[test]
fn mssql_expressions_keep_their_tokens() {
    check_expressions(Mssql);
}

#[test]
fn mysql_expressions_keep_their_tokens() {
    check_expressions(Mysql);
}

#[test]
fn postgres_expressions_keep_their_tokens() {
    check_expressions(Postgres);
}

#[test]
fn sqlite_expressions_keep_their_tokens() {
    check_expressions(Sqlite);
}

#[test]
fn statements_keep_their_tokens() {
    let common = [
        "select /*+ index(t ix) */ a from t",
        "select a, -- one\n b -- two\n from t -- three\n where a = 1 -- four\n and b = 2 -- five",
        "select distinct -- c\n a from t",
        "insert into t -- c\n (a, b) values (1, 2)",
        "insert into t (a -- c\n, b) values (1 -- d\n, 2 -- e\n)",
        "with w as -- c\n (select 1 as x from t) select x from w",
        "with w as (select 1 as x from t -- c\n) -- d\n select x from w",
        "select a from (select b from t -- c\n) x where a in (select c from u -- d\n)",
        "select a from t where b = f(1 -- c\n) and (a = 1 -- d\n or b = 2 -- e\n)",
        "select case a -- c\n when 1 then 2 -- d\n else 3 -- e\n end from t",
        "select a from t; -- c\nselect b from u;",
        "select a from t /* c */; /* d */ select b from u",
        "select a from t t1 left join u u1 on t1.a = u1.a -- c\n inner join v using (a) where t1.b = 1",
        "select a from t union all select b from u order by 1",
        "/* head */ delete from t where a = - 1",
    ];
    let mut cases: Vec<(Db, String)> = ALL.into_iter().flat_map(|db| common.iter().map(move |s| (db, s.to_string()))).collect();
    let of = |db: Db, list: &[&str]| list.iter().map(|s| (db, s.to_string())).collect::<Vec<_>>();
    cases.extend(of(
        Oracle,
        &[
            "select a from t, u where t.id = u.id(+) and t.b(+) = 1f",
            "select --+ index(t ix)\n a from t",
            "select a from emp@link where b = 1d",
            "select a from \"T\"@link",
            "select a from v$session s, sys.v_$session",
            "select a from t where rownum <= 10 connect by prior id = pid start with pid is null",
            "select a from t as of timestamp systimestamp - interval '1' hour",
            "select a from emp&sfx where b = &1",
            "insert /*+ append */ into t select 0.1f from dual",
            "merge into t using u on (t.a = u.a) when matched then update set b = 1e3d",
            "begin for i in 1..10 loop x := 0.1f; end loop; end;",
        ],
    ));
    cases.extend(of(
        Mssql,
        &[
            "select top 10 a from #temp",
            "select top (10) with ties a from ##temp order by a",
            "select a into #t2 from [dbo].[My Table] with (nolock)",
            "select a from db..t where b = @p",
            "update t set a += 1, b -= 2, c *= 3, d /= 4, e %= 5, f &= 6, g |= 7, h ^= 8 where i = 1",
            "update t set a = 1 output inserted.a where b = N'x'",
            "select @a = b, @c = 0xFF from t",
            "select a from t for json path",
            "exec p @a = 0xFF, @b = N'x'",
        ],
    ));
    cases.extend(of(
        Mysql,
        &[
            "select a from t limit 5, 10",
            "insert into t (a) values (0b01) on duplicate key update a = values(a) + 0x1f",
            "select sql_no_cache a from `my db`.`t`",
            "create table t (a int default 0x1f)",
            "select @r := @r + 1 as n from t, (select @r := 0) r",
        ],
    ));
    cases.extend(of(
        Postgres,
        &[
            "select distinct on (a) a from t",
            "insert into t as x (a) values (1) on conflict (a) do update set b = excluded.b returning *",
            "select a from t where b @> '{\"k\":1}' and c ->> 'k' = $1",
            "do $$ begin x := 1; end $$",
            "create function f() returns int as $f$ select 1::int $f$ language sql",
            "select a from f() with ordinality",
            "select a from t where a = ? and b in (?,?) or c >= ? order by a limit ?",
            "select a from t where data ? 'It''s MiXed' and b = 1",
        ],
    ));
    cases.extend(of(Sqlite, &["delete from t as x where x.a = 1", "update t as x set a = 1 where x.b = 2", "select a from t x_ where a = ?1", "insert or replace into t (a) values (x'1F')"]));
    assert_all(cases);
}

#[test]
fn oracle_float_suffix_is_part_of_the_number() {
    for mode in [FormatMode::Layout, FormatMode::Ast] {
        assert_eq!(
            format("select 0.1f a, .5F, 1e-3f, 1e3d x, 0.1 f, 1 d from dual", Oracle, mode),
            "SELECT 0.1f AS A\n     , .5F\n     , 1e-3f\n     , 1e3d AS X\n     , 0.1 AS F\n     , 1 AS D\n  FROM DUAL"
        );
    }
}

/// 별칭 AS 는 별칭 앞에만 넣고, 꼭 필요한 AS 는 빼지 않는다
#[test]
fn alias_as_is_only_added_before_an_alias() {
    let cases = [
        (Postgres, "select a::double precision, b::double precision y from t", "SELECT A::DOUBLE PRECISION\n     , B::DOUBLE PRECISION AS Y\n  FROM T"),
        (Mysql, "select now() - interval 1 week, a week from t", "SELECT NOW() - INTERVAL 1 WEEK\n     , A AS WEEK\n  FROM T"),
        (Mysql, "select a div b, a div b c from t", "SELECT A DIV B\n     , A DIV B AS C\n  FROM T"),
        (Oracle, "select connect_by_root a, connect_by_root a r from t", "SELECT CONNECT_BY_ROOT A\n     , CONNECT_BY_ROOT A AS R\n  FROM T"),
        (Sqlite, "update t as x set a = 1", "UPDATE T AS X\n   SET A = 1"),
        (Postgres, "update t as x set a = 1", "UPDATE T X\n   SET A = 1"),
    ];
    for (db, sql, want) in cases {
        assert_eq!(format(sql, db, FormatMode::Layout), want, "{db:?}");
    }
}

#[test]
fn line_comment_never_swallows_what_follows() {
    assert_eq!(
        format("select f(a, -- c\n b -- d\n) from t", Oracle, FormatMode::Layout),
        "SELECT F(\n           A,\n           -- c\n           B -- d\n       )\n  FROM T"
    );
    assert_eq!(format("select - -1, - - a from t", Oracle, FormatMode::Layout), "SELECT - -1\n     , - -A\n  FROM T");
}

// ───────────── 끝나지 않은 SQL ─────────────

/// 절과 표기를 두루 쓴 문장. 아무 데서나 잘라 본다
fn whole(db: Db) -> String {
    let common = "with w (a, b) as (select a, b from t where a = 1), v as (select 2 from u) select distinct a, count(*) n, case when a = 1 then 'x' else (select max(b) from u) end c \
        from w x join u as y on x.a = y.a and y.b in (1, 2) left join v using (a) /* c */ where (a between 1 and 2 or not b = -1) and exists (select 1 from u) -- d\n \
        group by a, b having count(*) > 1 union all select a, b, c from t order by a desc, b;;\n \
        insert into t (a, b) values (1, 'it''s'), (f(2), null); insert into t (a) select b from u; update t set a = 1, b = b || 'x' where c = 1; delete from t where a = 1;\n \
        create table t (a int, b varchar(10)); ";
    let own = match db {
        Oracle => "select /*+ index(t) */ 0.1f x, q'[It's]' from a@link where a(+) = :b connect by prior a = b start with a = 1;\nselect 1 from t\n/\nset echo on\nprompt Hi there\nbegin\n x := 1;\nend;\n/\nselect a from t fetch first 1 rows only",
        Mssql => "select top (10) percent with ties [a b], N'x', 0xFF from #t with (nolock) cross apply f(@p) z where a !< 1\nGO\nselect 1 a from t\nGO 5 -- c\nupdate t set a += 1 output inserted.a from t for json path",
        Mysql => "select `a b`, @v := 1, 'it\\'s', 0b01, t.1a from t limit 5, 10; # c\ninsert into t (a) values (1) on duplicate key update a = values(a);\nDELIMITER $$\ncreate procedure p()\nbegin\n select 1;\nend$$\nDELIMITER ;\nselect a from t",
        Postgres => "select distinct on (a) a::int, $$it's$$, $1, a->>'k', array[1,2], E'\\'' from t where a @> b and c ? 'x' \\gset\n\\d Tab\ninsert into t (a) values (1) on conflict (a) do update set b = 1 returning *; select a from t limit 1 offset 2",
        Sqlite => "select [a b], `c`, x'1F' from t where a glob 'x*' and b = ?1 limit 1; update t as x set a = 1 returning a; delete from t as x where a is not b",
    };
    format!("{common}{own}")
}

/// 자른 자리마다 글이 그대로 남는지 본다. 따옴표나 주석 안에서 잘려 나눌 수 없으면 원문 그대로여야 한다
fn check_cuts(db: Db) {
    let sql = whole(db);
    let kind = match db {
        Oracle => DatabaseKind::Oracle,
        Mssql => DatabaseKind::Mssql,
        Mysql => DatabaseKind::Mysql,
        Postgres => DatabaseKind::Postgres,
        Sqlite => DatabaseKind::Sqlite,
    };
    let starts: Vec<usize> = std::iter::once(0).chain(sql.match_indices(';').map(|(i, _)| i + 1)).chain(sql.match_indices('(').map(|(i, _)| i)).collect();
    let rules = |s: &str| scan::tokens(s, scan_db(db));
    let no_as = |v: Vec<String>, mode| normalized(v, mode).into_iter().filter(|t| t != "AS").collect::<Vec<_>>();
    let (mut bad, mut formatted) = (Vec::new(), 0);
    for &from in &starts {
        // 문장의 처음이나 괄호에서 시작해 셋 뒤의 자리까지
        let limit = starts.iter().copied().filter(|&s| s > from).nth(3).unwrap_or(sql.len());
        for to in (from + 1..=limit).filter(|&k| sql.is_char_boundary(k)) {
            let cut = &sql[from..to];
            for mode in [FormatMode::Layout, FormatMode::Ast] {
                match try_format(cut, db, mode, &[kind]) {
                    Some(out) => {
                        formatted += 1;
                        if rules(&out).map(|v| no_as(v, mode)) != rules(cut).map(|v| no_as(v, mode)) {
                            bad.push(format!("{mode:?} {cut:?}\n    => {out:?}"));
                        }
                    }
                    None if rules(cut).is_some() => bad.push(format!("{mode:?} fell back: {cut:?}")),
                    None => {}
                }
            }
        }
    }
    assert!(formatted > 1000, "{formatted}");
    assert!(bad.is_empty(), "{} problems of {formatted}\n{}", bad.len(), bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn cut_oracle_sql_keeps_its_text() {
    check_cuts(Oracle);
}

#[test]
fn cut_mssql_sql_keeps_its_text() {
    check_cuts(Mssql);
}

#[test]
fn cut_mysql_sql_keeps_its_text() {
    check_cuts(Mysql);
}

#[test]
fn cut_postgres_sql_keeps_its_text() {
    check_cuts(Postgres);
}

#[test]
fn cut_sqlite_sql_keeps_its_text() {
    check_cuts(Sqlite);
}

#[test]
fn unfinished_statements_are_not_erased() {
    for (sql, want) in [
        ("with", "WITH"),
        ("with recursive ", "WITH RECURSIVE"),
        (";", ";"),
        ("select 1;;", "SELECT 1;;"),
        ("/* c */;", "/* c */;"),
        ("select 1; -- c\n;", "SELECT 1;\n\n-- c\n;"),
        ("select 1 from", "SELECT 1\n  FROM"),
        ("insert into t (a", "INSERT INTO T (\n    A"),
        ("select 'open", "select 'open"),
        ("select 1 /* open", "select 1 /* open"),
    ] {
        for mode in [FormatMode::Layout, FormatMode::Ast] {
            assert_eq!(format(sql, Oracle, mode), want, "{mode:?} {sql:?}");
        }
    }
}
