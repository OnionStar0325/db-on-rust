//! SQL Server: sqlparser 가 모르는 DDL 문법을 읽는다 (`CREATE TABLE`, `CREATE INDEX`, `ALTER TABLE` 등).
//!
//! - 자주 쓰는 문장은 끝까지 읽어 구문 오류를 그 자리에 표시한다.
//! - 드문 문장(`CREATE LOGIN`, `ALTER DATABASE` 등)은 그 문장만 건너뛴다.
//! - 이름이 있는지는 검사하지 않는다. 다음 문장이 알아야 할 테이블과 컬럼만 돌려준다.

use sqlparser::ast::helpers::stmt_create_table::CreateTableBuilder;
use sqlparser::ast::{AlterColumnOperation, AlterTableOperation, ColumnDef, DataType, Ident, ObjectName, ObjectType, Query, Statement};
use sqlparser::dialect::Dialect;
use sqlparser::keywords::Keyword;
use sqlparser::parser::{Parser, ParserError};
use sqlparser::tokenizer::Token;

use crate::mssql_syntax::{ends_statement, is_reserved_start, skip_parens, word};

type Result<T> = std::result::Result<T, ParserError>;

fn peek(p: &Parser, n: usize) -> String {
    word(Some(p.peek_nth_token_ref(n)))
}

/// 다음 단어가 words 가운데 하나면 읽고 그 단어를 돌려준다
fn take(p: &mut Parser, words: &[&str]) -> Option<String> {
    let w = peek(p, 0);
    words.contains(&w.as_str()).then(|| {
        p.next_token();
        w
    })
}

fn expect(p: &mut Parser, words: &[&str]) -> Result<String> {
    match take(p, words) {
        Some(w) => Ok(w),
        None => p.expected(&words.join(" or "), p.peek_token()),
    }
}

/// 단어들이 차례로 와야 한다
fn sequence(p: &mut Parser, words: &[&str]) -> Result<()> {
    words.iter().try_for_each(|w| expect(p, &[w]).map(drop))
}

/// 이름 하나. 문장을 시작하는 예약어와 `ON` 은 이름이 아니다
fn name(p: &mut Parser) -> Result<Ident> {
    if !matches!(p.peek_token_ref().token, Token::Word(_)) || is_reserved_start(p.peek_token_ref()) || peek(p, 0) == "ON" {
        return p.expected("a name", p.peek_token());
    }
    p.parse_identifier()
}

fn list<T>(p: &mut Parser, mut item: impl FnMut(&mut Parser) -> Result<T>) -> Result<Vec<T>> {
    let mut all = vec![item(p)?];
    while p.consume_token(&Token::Comma) {
        all.push(item(p)?);
    }
    Ok(all)
}

/// `(이름 [ASC | DESC], ...)`
fn columns(p: &mut Parser, ordered: bool) -> Result<()> {
    p.expect_token(&Token::LParen)?;
    list(p, |p| {
        name(p)?;
        if ordered {
            take(p, &["ASC", "DESC"]);
        }
        Ok(())
    })?;
    p.expect_token(&Token::RParen).map(drop)
}

// ---------------------------------------------------------------- 옵션

/// `WITH (...)` 과 `SET (...)` 에 쓰는 옵션. 끝의 넷은 Azure Synapse 의 것이다
const OPTIONS: &[&str] = &[
    "PAD_INDEX", "FILLFACTOR", "IGNORE_DUP_KEY", "STATISTICS_NORECOMPUTE", "STATISTICS_INCREMENTAL", "ALLOW_ROW_LOCKS", "ALLOW_PAGE_LOCKS",
    "OPTIMIZE_FOR_SEQUENTIAL_KEY", "COMPRESSION_DELAY", "DATA_COMPRESSION", "XML_COMPRESSION", "SORT_IN_TEMPDB", "DROP_EXISTING", "ONLINE",
    "RESUMABLE", "MAX_DURATION", "MAXDOP", "BUCKET_COUNT", "MOVE", "LOB_COMPACTION", "COMPRESS_ALL_ROW_GROUPS", "WAIT_AT_LOW_PRIORITY",
    "MEMORY_OPTIMIZED", "DURABILITY", "SYSTEM_VERSIONING", "LEDGER", "REMOTE_DATA_ARCHIVE", "DATA_DELETION", "LOCK_ESCALATION", "FILESTREAM_ON",
    "FILETABLE_DIRECTORY", "FILETABLE_COLLATE_FILENAME", "FILETABLE_PRIMARY_KEY_CONSTRAINT_NAME", "FILETABLE_STREAMID_UNIQUE_CONSTRAINT_NAME",
    "FILETABLE_FULLPATH_UNIQUE_CONSTRAINT_NAME", "TRACK_COLUMNS_UPDATED", "DISTRIBUTION", "PARTITION", "HEAP", "CLUSTERED",
];

/// `(옵션 = 값, ...)`
fn options(p: &mut Parser) -> Result<()> {
    p.expect_token(&Token::LParen)?;
    list(p, |p| {
        let option = expect_option(p)?;
        match option.as_str() {
            // `MOVE TO 파일 그룹`
            "MOVE" => {
                expect(p, &["TO"])?;
                return filegroup(p);
            }
            "HEAP" | "CLUSTERED" => {
                while !matches!(p.peek_token_ref().token, Token::Comma | Token::RParen | Token::EOF) {
                    if p.peek_token_ref().token == Token::LParen {
                        skip_parens(p)?;
                    } else {
                        p.next_token();
                    }
                }
                return Ok(());
            }
            "WAIT_AT_LOW_PRIORITY" | "PARTITION" if p.peek_token_ref().token == Token::LParen => return skip_parens(p),
            _ => {}
        }
        p.expect_token(&Token::Eq)?;
        match &p.peek_token_ref().token {
            Token::Word(_) => {
                p.parse_object_name(false)?;
            }
            Token::Number(..) | Token::SingleQuotedString(_) | Token::NationalStringLiteral(_) => drop(p.next_token()),
            _ => return p.expected("an option value", p.peek_token()),
        }
        take(p, &["PERCENT", "MINUTE", "MINUTES", "DAY", "DAYS", "WEEK", "WEEKS", "MONTH", "MONTHS", "YEAR", "YEARS"]);
        // `ONLINE = ON (WAIT_AT_LOW_PRIORITY (...))`, `SYSTEM_VERSIONING = ON (HISTORY_TABLE = ...)`
        if p.peek_token_ref().token == Token::LParen {
            skip_parens(p)?;
        }
        if take(p, &["ON"]).is_some() {
            expect(p, &["PARTITIONS"])?;
            if p.peek_token_ref().token != Token::LParen {
                return p.expected("(", p.peek_token());
            }
            skip_parens(p)?;
        }
        Ok(())
    })?;
    p.expect_token(&Token::RParen).map(drop)
}

fn expect_option(p: &mut Parser) -> Result<String> {
    match take(p, OPTIONS) {
        Some(w) => Ok(w),
        None => p.expected("an option", p.peek_token()),
    }
}

/// `WITH (...)` 이 있으면 읽는다
fn with_options(p: &mut Parser) -> Result<()> {
    if peek(p, 0) == "WITH" && p.peek_nth_token_ref(1).token == Token::LParen {
        p.next_token();
        options(p)?;
    }
    Ok(())
}

/// 인덱스의 `WITH (...)` 이나 괄호 없는 예전 모양. 제약 조건의 예전 모양은 `WITH FILLFACTOR = n` 뿐이다
fn index_options(p: &mut Parser, constraint: bool) -> Result<()> {
    const OLD: &[&str] = &["FILLFACTOR", "PAD_INDEX", "SORT_IN_TEMPDB", "IGNORE_DUP_KEY", "STATISTICS_NORECOMPUTE", "DROP_EXISTING"];
    let old = if constraint { &OLD[..1] } else { OLD };
    if peek(p, 0) != "WITH" || !old.contains(&peek(p, 1).as_str()) {
        return with_options(p);
    }
    p.next_token();
    loop {
        if expect(p, old)? == "FILLFACTOR" {
            p.expect_token(&Token::Eq)?;
            p.parse_literal_uint()?;
        }
        // 제약 조건 뒤의 `,` 는 다음 컬럼을 시작한다
        if constraint || !p.consume_token(&Token::Comma) {
            return Ok(());
        }
    }
}

/// 파일 그룹이나 파티션 구성표 `이름 [(컬럼)]`. 예약어(PRIMARY, DEFAULT)는 `[ ]` 로 묶어야 한다 (Msg 156)
fn filegroup(p: &mut Parser) -> Result<()> {
    if matches!(p.peek_token_ref().token, Token::SingleQuotedString(_) | Token::NationalStringLiteral(_)) {
        p.next_token();
        return Ok(());
    }
    if matches!(peek(p, 0).as_str(), "PRIMARY" | "DEFAULT") {
        return p.expected("a filegroup name such as [PRIMARY]", p.peek_token());
    }
    name(p)?;
    if p.peek_token_ref().token == Token::LParen {
        columns(p, false)?;
    }
    Ok(())
}

/// `ON 파일 그룹` 이 있으면 읽는다
fn on_filegroup(p: &mut Parser) -> Result<()> {
    if take(p, &["ON"]).is_some() { filegroup(p) } else { Ok(()) }
}

// ---------------------------------------------------------------- 컬럼과 제약 조건

/// 컬럼 정의와 제약 조건을 쓰는 곳
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Create,
    /// `ALTER TABLE ... ADD`: `DEFAULT 값 FOR 컬럼` 과 `WITH VALUES` 도 쓴다
    Add,
}

/// `(컬럼이나 제약 조건, ...)`
pub(crate) fn table_elements(p: &mut Parser) -> Result<Vec<ColumnDef>> {
    p.expect_token(&Token::LParen)?;
    let mut found = Vec::new();
    loop {
        found.extend(element(p, Place::Create)?);
        let comma = p.consume_token(&Token::Comma);
        // 마지막 항목 뒤의 `,` 는 서버도 받는다
        if p.consume_token(&Token::RParen) {
            return Ok(found);
        }
        if !comma {
            return p.expected("',' or ')' after column definition", p.peek_token());
        }
    }
}

/// 컬럼이면 그 정의를, 제약 조건 등이면 None
fn element(p: &mut Parser, place: Place) -> Result<Option<ColumnDef>> {
    if take(p, &["CONSTRAINT"]).is_some() {
        name(p)?;
        if !table_constraint(p, place)? {
            return p.expected("PRIMARY, UNIQUE, FOREIGN, or CHECK", p.peek_token());
        }
        return Ok(None);
    }
    if table_constraint(p, place)? {
        return Ok(None);
    }
    match peek(p, 0).as_str() {
        "INDEX" => inline_index(p, true).map(|()| None),
        "PERIOD" if peek(p, 1) == "FOR" => {
            sequence(p, &["PERIOD", "FOR", "SYSTEM_TIME"])?;
            columns(p, false).map(|()| None)
        }
        _ if matches!(p.peek_token_ref().token, Token::Word(_)) => column(p, place).map(Some),
        _ => p.expected("column name or constraint definition", p.peek_token()),
    }
}

/// 제약 조건이면 읽는다
fn table_constraint(p: &mut Parser, place: Place) -> Result<bool> {
    match peek(p, 0).as_str() {
        "PRIMARY" | "UNIQUE" => key(p, true)?,
        "FOREIGN" => {
            sequence(p, &["FOREIGN", "KEY"])?;
            columns(p, false)?;
            references(p)?;
        }
        "CHECK" => check(p)?,
        "DEFAULT" if place == Place::Add => {
            p.next_token();
            p.parse_expr()?;
            expect(p, &["FOR"])?;
            name(p)?;
            with_values(p);
        }
        // 그래프 간선 테이블
        "CONNECTION" if p.peek_nth_token_ref(1).token == Token::LParen => {
            p.next_token();
            skip_parens(p)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// `PRIMARY KEY | UNIQUE [CLUSTERED | NONCLUSTERED [HASH]] [(컬럼 [ASC | DESC], ...)] [WITH ...] [ON ...]`. 테이블의 제약 조건은 컬럼을 꼭 적는다
fn key(p: &mut Parser, listed: bool) -> Result<()> {
    if take(p, &["UNIQUE"]).is_none() {
        sequence(p, &["PRIMARY", "KEY"])?;
    }
    take(p, &["CLUSTERED", "NONCLUSTERED"]);
    take(p, &["HASH"]);
    if listed || p.peek_token_ref().token == Token::LParen {
        columns(p, true)?;
    }
    index_options(p, true)?;
    on_filegroup(p)
}

/// `REFERENCES 테이블 [(컬럼, ...)] [ON DELETE ...] [ON UPDATE ...] [NOT FOR REPLICATION]`
fn references(p: &mut Parser) -> Result<()> {
    expect(p, &["REFERENCES"])?;
    p.parse_object_name(false)?;
    if p.peek_token_ref().token == Token::LParen {
        columns(p, false)?;
    }
    while peek(p, 0) == "ON" && matches!(peek(p, 1).as_str(), "DELETE" | "UPDATE") {
        (0..2).for_each(|_| drop(p.next_token()));
        match expect(p, &["CASCADE", "SET", "NO"])?.as_str() {
            "SET" => drop(expect(p, &["NULL", "DEFAULT"])?),
            "NO" => drop(expect(p, &["ACTION"])?),
            _ => {}
        }
    }
    not_for_replication(p)
}

/// `CHECK [NOT FOR REPLICATION] (식)`
fn check(p: &mut Parser) -> Result<()> {
    expect(p, &["CHECK"])?;
    not_for_replication(p)?;
    p.expect_token(&Token::LParen)?;
    p.parse_expr()?;
    p.expect_token(&Token::RParen).map(drop)
}

fn not_for_replication(p: &mut Parser) -> Result<()> {
    if peek(p, 0) == "NOT" && peek(p, 1) == "FOR" { sequence(p, &["NOT", "FOR", "REPLICATION"]) } else { Ok(()) }
}

/// 기본값을 이미 있는 행에도 넣는 `WITH VALUES`
fn with_values(p: &mut Parser) {
    if peek(p, 0) == "WITH" && peek(p, 1) == "VALUES" {
        (0..2).for_each(|_| drop(p.next_token()));
    }
}

/// `이름 형식 [속성 ...]` 이나 계산된 컬럼 `이름 AS 식 [PERSISTED] [속성 ...]`
fn column(p: &mut Parser, place: Place) -> Result<ColumnDef> {
    // 이름을 생략한 `timestamp` 컬럼
    if peek(p, 0) == "TIMESTAMP" && matches!(p.peek_nth_token_ref(1).token, Token::Comma | Token::RParen) {
        return Ok(ColumnDef { name: p.parse_identifier()?, data_type: DataType::Unspecified, options: vec![] });
    }
    let name = name(p)?;
    let data_type = if take(p, &["AS"]).is_some() {
        p.parse_expr()?;
        take(p, &["PERSISTED"]);
        DataType::Unspecified
    } else {
        data_type(p)?
    };
    while column_option(p, place)? {}
    Ok(ColumnDef { name, data_type, options: vec![] })
}

/// 데이터 형식. `XML([CONTENT | DOCUMENT] 스키마 컬렉션)` 과 `NATIONAL CHARACTER VARYING`, `NCHAR VARYING` 은 파서가 모른다
fn data_type(p: &mut Parser) -> Result<DataType> {
    if matches!(peek(p, 0).as_str(), "NATIONAL" | "NCHAR") && matches!(peek(p, 1).as_str(), "CHARACTER" | "CHAR" | "TEXT" | "VARYING") {
        p.next_token();
    }
    let xml = matches!(&p.peek_token_ref().token, Token::Word(w) if w.value.eq_ignore_ascii_case("xml"));
    if !xml || p.peek_nth_token_ref(1).token != Token::LParen {
        return p.parse_data_type();
    }
    (0..2).for_each(|_| drop(p.next_token()));
    take(p, &["CONTENT", "DOCUMENT"]);
    p.parse_object_name(false)?;
    p.expect_token(&Token::RParen)?;
    Ok(DataType::Unspecified)
}

/// 컬럼의 속성 하나. 속성이 아니면 false
fn column_option(p: &mut Parser, place: Place) -> Result<bool> {
    if take(p, &["CONSTRAINT"]).is_some() {
        name(p)?;
        if !matches!(peek(p, 0).as_str(), "PRIMARY" | "UNIQUE" | "FOREIGN" | "REFERENCES" | "CHECK" | "DEFAULT" | "NOT" | "NULL") {
            return p.expected("constraint details after CONSTRAINT <name>", p.peek_token());
        }
    }
    match peek(p, 0).as_str() {
        "NOT" if peek(p, 1) == "FOR" => not_for_replication(p)?,
        "NOT" => sequence(p, &["NOT", "NULL"])?,
        "NULL" | "SPARSE" | "ROWGUIDCOL" | "HIDDEN" | "FILESTREAM" => drop(p.next_token()),
        "COLLATE" => {
            p.next_token();
            name(p)?;
        }
        "DEFAULT" => {
            p.next_token();
            p.parse_expr()?;
            if place == Place::Add {
                with_values(p);
            }
        }
        "IDENTITY" => {
            p.next_token();
            if p.consume_token(&Token::LParen) {
                signed_number(p)?;
                p.expect_token(&Token::Comma)?;
                signed_number(p)?;
                p.expect_token(&Token::RParen)?;
            }
        }
        "MASKED" | "ENCRYPTED" => masked(p)?,
        "GENERATED" => {
            sequence(p, &["GENERATED", "ALWAYS", "AS"])?;
            expect(p, &["ROW", "TRANSACTION_ID", "SEQUENCE_NUMBER"])?;
            expect(p, &["START", "END"])?;
        }
        "COLUMN_SET" => sequence(p, &["COLUMN_SET", "FOR", "ALL_SPARSE_COLUMNS"])?,
        "PRIMARY" | "UNIQUE" => key(p, false)?,
        "FOREIGN" => {
            sequence(p, &["FOREIGN", "KEY"])?;
            // `,` 없이 이어 쓴 테이블 제약 조건
            if p.peek_token_ref().token == Token::LParen {
                columns(p, false)?;
            }
            references(p)?;
        }
        "REFERENCES" => references(p)?,
        "CHECK" => check(p)?,
        "INDEX" => inline_index(p, false)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn signed_number(p: &mut Parser) -> Result<()> {
    if matches!(p.peek_token_ref().token, Token::Minus | Token::Plus) {
        p.next_token();
    }
    if !matches!(p.peek_token_ref().token, Token::Number(..)) {
        return p.expected("a number", p.peek_token());
    }
    p.next_token();
    Ok(())
}

/// `MASKED [WITH (FUNCTION = '...')]`, `ENCRYPTED WITH (...)`
fn masked(p: &mut Parser) -> Result<()> {
    p.next_token();
    if peek(p, 0) == "WITH" && p.peek_nth_token_ref(1).token == Token::LParen {
        p.next_token();
        skip_parens(p)?;
    }
    Ok(())
}

/// `CREATE TABLE` 안의 `INDEX 이름 [UNIQUE] [CLUSTERED | NONCLUSTERED [HASH | COLUMNSTORE]] [(컬럼, ...)] ...`
fn inline_index(p: &mut Parser, listed: bool) -> Result<()> {
    p.next_token();
    name(p)?;
    take(p, &["UNIQUE"]);
    let clustered = take(p, &["CLUSTERED", "NONCLUSTERED"]).is_some_and(|w| w == "CLUSTERED");
    take(p, &["HASH"]);
    let columnstore = take(p, &["COLUMNSTORE"]).is_some();
    if p.peek_token_ref().token == Token::LParen || listed && !(clustered && columnstore) {
        columns(p, !columnstore)?;
    }
    index_tail(p)
}

/// 인덱스의 컬럼 목록 뒤: `[INCLUDE (...)] [WHERE 식] [WITH ...] [ON ...] [FILESTREAM_ON ...]`
fn index_tail(p: &mut Parser) -> Result<()> {
    if take(p, &["INCLUDE"]).is_some() {
        columns(p, false)?;
    }
    if take(p, &["WHERE"]).is_some() {
        p.parse_expr()?;
    }
    index_options(p, false)?;
    on_filegroup(p)?;
    if take(p, &["FILESTREAM_ON"]).is_some() {
        filegroup(p)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- 문장

/// 스키마 검사가 볼 것이 없는 문장
fn nothing() -> Statement {
    Statement::Declare { stmts: vec![] }
}

/// DDL 문장을 읽는다. 파서가 읽어도 되는 문장이면 읽지 않고 None
pub(crate) fn parse(p: &mut Parser, dialect: &dyn Dialect) -> Result<Option<Statement>> {
    let (first, second, third) = (peek(p, 0), peek(p, 1), peek(p, 2));
    match (first.as_str(), second.as_str()) {
        ("CREATE", "TABLE") => create_table(p),
        ("CREATE", "EXTERNAL") if third == "TABLE" => {
            (0..3).for_each(|_| drop(p.next_token()));
            let table = CreateTableBuilder::new(p.parse_object_name(false)?).columns(table_elements(p)?);
            if peek(p, 0) == "WITH" {
                p.next_token();
                skip_parens(p)?;
            }
            Ok(Some(table.build()))
        }
        ("CREATE", "SYNONYM") => {
            (0..2).for_each(|_| drop(p.next_token()));
            let synonym = p.parse_object_name(false)?;
            expect(p, &["FOR"])?;
            p.parse_object_name(false)?;
            made_view(synonym, None, dialect)
        }
        ("CREATE", "TYPE") => create_type(p),
        ("CREATE" | "ALTER", "VIEW") => view(p, dialect),
        ("CREATE", "OR") if third == "ALTER" && peek(p, 3) == "VIEW" => view(p, dialect),
        ("CREATE", "UNIQUE" | "CLUSTERED" | "NONCLUSTERED" | "COLUMNSTORE" | "INDEX") => create_index(p),
        ("ALTER", "TABLE") => alter_table(p),
        ("ALTER", "INDEX") => alter_index(p),
        ("DROP", "INDEX") => drop_index(p),
        ("SET", "STATISTICS") => {
            (0..2).for_each(|_| drop(p.next_token()));
            list(p, |p| expect(p, &["IO", "TIME", "XML", "PROFILE"]))?;
            expect(p, &["ON", "OFF"])?;
            Ok(Some(nothing()))
        }
        ("TRUNCATE", "TABLE") => {
            let s = p.parse_statement()?;
            if peek(p, 0) == "WITH" && p.peek_nth_token_ref(1).token == Token::LParen && peek(p, 2) == "PARTITIONS" {
                p.next_token();
                skip_parens(p)?;
            }
            Ok(Some(s))
        }
        _ if is_rare(p) => skip(p).map(|()| Some(nothing())),
        _ => Ok(None),
    }
}

/// `CREATE TABLE 이름 (...) [AS NODE | EDGE] [ON ...] [TEXTIMAGE_ON ...] [FILESTREAM_ON ...] [WITH (...)]`, `CREATE TABLE 이름 AS FILETABLE ...`
fn create_table(p: &mut Parser) -> Result<Option<Statement>> {
    let k = after_name(p, 2);
    let filetable = peek(p, k) == "AS" && peek(p, k + 1) == "FILETABLE";
    if p.peek_nth_token_ref(k).token != Token::LParen && !filetable {
        return Ok(None);
    }
    (0..2).for_each(|_| drop(p.next_token()));
    let mut table = CreateTableBuilder::new(p.parse_object_name(false)?);
    if !filetable {
        table = table.columns(table_elements(p)?);
    }
    loop {
        match peek(p, 0).as_str() {
            "AS" if matches!(peek(p, 1).as_str(), "NODE" | "EDGE" | "FILETABLE") => (0..2).for_each(|_| drop(p.next_token())),
            // Azure Synapse
            "AS" => {
                p.next_token();
                return Ok(Some(table.query(Some(p.parse_query()?)).build()));
            }
            "ON" | "TEXTIMAGE_ON" | "FILESTREAM_ON" => {
                p.next_token();
                filegroup(p)?;
            }
            "WITH" if p.peek_nth_token_ref(1).token == Token::LParen => with_options(p)?,
            _ => return Ok(Some(table.build())),
        }
    }
}

/// n 부터 쓴 `이름[.이름 ...]` 의 다음 자리
fn after_name(p: &Parser, n: usize) -> usize {
    let mut k = n + 1;
    while p.peek_nth_token_ref(k).token == Token::Period {
        k += 2;
    }
    k
}

/// `CREATE TYPE 이름 AS TABLE (...) [WITH (...)]`, `CREATE TYPE 이름 FROM 형식 [NULL | NOT NULL]`
fn create_type(p: &mut Parser) -> Result<Option<Statement>> {
    let k = after_name(p, 2);
    let from = peek(p, k) == "FROM";
    let table = peek(p, k) == "AS" && peek(p, k + 1) == "TABLE";
    if !from && !table {
        return Ok(None);
    }
    (0..2).for_each(|_| drop(p.next_token()));
    p.parse_object_name(false)?;
    p.next_token();
    if from {
        data_type(p)?;
        if take(p, &["NULL"]).is_none() && peek(p, 0) == "NOT" {
            sequence(p, &["NOT", "NULL"])?;
        }
    } else {
        p.next_token();
        table_elements(p)?;
        with_options(p)?;
    }
    Ok(Some(nothing()))
}

/// `CREATE [OR ALTER] | ALTER VIEW 이름 [(컬럼, ...)] [WITH 속성, ...] AS 조회 [WITH CHECK OPTION]`
fn view(p: &mut Parser, dialect: &dyn Dialect) -> Result<Option<Statement>> {
    let alter = peek(p, 0) == "ALTER";
    while take(p, &["CREATE", "OR", "ALTER"]).is_some() {}
    p.next_token();
    let view = p.parse_object_name(false)?;
    if p.peek_token_ref().token == Token::LParen {
        columns(p, false)?;
    }
    if take(p, &["WITH"]).is_some() {
        list(p, |p| expect(p, &["SCHEMABINDING", "ENCRYPTION", "VIEW_METADATA"]))?;
    }
    expect(p, &["AS"])?;
    let body = p.parse_query()?;
    if peek(p, 0) == "WITH" && peek(p, 1) == "CHECK" {
        sequence(p, &["WITH", "CHECK", "OPTION"])?;
    }
    if alter {
        return Ok(Some(Statement::AlterView { name: view, columns: vec![], query: body, with_options: vec![] }));
    }
    made_view(view, Some(body), dialect)
}

/// 컬럼을 모르는 뷰를 만드는 문장
fn made_view(view: ObjectName, body: Option<Box<Query>>, dialect: &dyn Dialect) -> Result<Option<Statement>> {
    let mut made = Parser::parse_sql(dialect, "CREATE VIEW v AS SELECT 1")?.pop();
    if let Some(Statement::CreateView { name, query, .. }) = &mut made {
        *name = view;
        if let Some(body) = body {
            *query = body;
        }
    }
    Ok(made)
}

/// `CREATE [UNIQUE] [CLUSTERED | NONCLUSTERED] [COLUMNSTORE] INDEX 이름 ON 테이블 (컬럼 [ASC | DESC], ...) ...`
fn create_index(p: &mut Parser) -> Result<Option<Statement>> {
    let mut k = 1;
    let mut columnstore = false;
    for words in [&["UNIQUE"][..], &["CLUSTERED", "NONCLUSTERED"], &["COLUMNSTORE"]] {
        if words.contains(&peek(p, k).as_str()) {
            columnstore = words[0] == "COLUMNSTORE";
            k += 1;
        }
    }
    let clustered = columnstore && peek(p, k - 2) == "CLUSTERED";
    if k == 1 && peek(p, k) != "INDEX" {
        return Ok(None);
    }
    (0..k).for_each(|_| drop(p.next_token()));
    expect(p, &["INDEX"])?;
    name(p)?;
    expect(p, &["ON"])?;
    p.parse_object_name(false)?;
    if !clustered || p.peek_token_ref().token == Token::LParen {
        columns(p, !columnstore)?;
    }
    if columnstore && take(p, &["ORDER"]).is_some() {
        columns(p, false)?;
    }
    index_tail(p)?;
    Ok(Some(nothing()))
}

/// `ALTER TABLE 이름 ...`. 모르는 모양이면 읽지 않고 None (파서가 오류를 낸다)
fn alter_table(p: &mut Parser) -> Result<Option<Statement>> {
    let k = after_name(p, 2);
    let next = peek(p, k + 1);
    match peek(p, k).as_str() {
        "ALTER" if next == "COLUMN" => {}
        "ADD" if !matches!(next.as_str(), "COLUMN" | "IF" | "PARTITION" | "PROJECTION") => {}
        "WITH" | "CHECK" | "NOCHECK" | "DROP" | "REBUILD" | "SWITCH" | "SET" | "ENABLE" | "DISABLE" => {}
        _ => return Ok(None),
    }
    (0..2).for_each(|_| drop(p.next_token()));
    let table = p.parse_object_name(false)?;
    let mut action = word(Some(&p.next_token()));
    // `WITH CHECK | NOCHECK` 다음에는 제약 조건을 더하거나 켠다
    if action == "WITH" {
        expect(p, &["CHECK", "NOCHECK"])?;
        action = expect(p, &["ADD", "CHECK", "NOCHECK"])?;
    }
    let mut operations = Vec::new();
    match action.as_str() {
        "ADD" => {
            let added = list(p, |p| element(p, Place::Add))?;
            operations.extend(added.into_iter().flatten().map(|column_def| AlterTableOperation::AddColumn {
                column_keyword: false,
                if_not_exists: false,
                column_def,
                column_position: None,
            }));
        }
        "ALTER" => {
            p.next_token();
            operations.extend(alter_column(p)?);
        }
        "DROP" => operations = dropped(p)?,
        "CHECK" | "NOCHECK" => {
            expect(p, &["CONSTRAINT"])?;
            list(p, name)?;
        }
        "REBUILD" => {
            partition_option(p)?;
            with_options(p)?;
        }
        "SWITCH" => {
            partition(p)?;
            expect(p, &["TO"])?;
            p.parse_object_name(false)?;
            partition(p)?;
            with_options(p)?;
        }
        "SET" => options(p)?,
        _ => match expect(p, &["TRIGGER", "CHANGE_TRACKING", "FILETABLE_NAMESPACE"])?.as_str() {
            "TRIGGER" => drop(list(p, name)?),
            _ => with_options(p)?,
        },
    }
    Ok(Some(Statement::AlterTable { name: table, if_exists: false, only: false, operations, location: None, on_cluster: None }))
}

/// `[PARTITION 번호]`. 번호는 `$PARTITION.함수(값)` 일 수도 있다
fn partition(p: &mut Parser) -> Result<()> {
    if take(p, &["PARTITION"]).is_none() {
        return Ok(());
    }
    if matches!(&p.peek_token_ref().token, Token::Placeholder(_)) || peek(p, 0).starts_with('$') {
        while !ends_statement(p.peek_token_ref()) && !matches!(peek(p, 0).as_str(), "TO" | "WITH") {
            p.next_token();
        }
        return Ok(());
    }
    p.parse_expr().map(drop)
}

/// `[PARTITION = ALL | 번호]`
fn partition_option(p: &mut Parser) -> Result<()> {
    if take(p, &["PARTITION"]).is_some() {
        p.expect_token(&Token::Eq)?;
        if take(p, &["ALL"]).is_none() {
            p.parse_expr()?;
        }
    }
    Ok(())
}

/// `ALTER TABLE ... DROP` 뒤: `[CONSTRAINT | COLUMN] [IF EXISTS] 이름, ...`. 종류를 생략하면 앞의 것과 같고, 처음은 제약 조건이다
fn dropped(p: &mut Parser) -> Result<Vec<AlterTableOperation>> {
    if peek(p, 0) == "PERIOD" && peek(p, 1) == "FOR" {
        sequence(p, &["PERIOD", "FOR", "SYSTEM_TIME"])?;
        return Ok(vec![]);
    }
    let mut column = false;
    let found = list(p, |p| {
        if let Some(kind) = take(p, &["CONSTRAINT", "COLUMN"]) {
            column = kind == "COLUMN";
        }
        if peek(p, 0) == "IF" {
            sequence(p, &["IF", "EXISTS"])?;
        }
        let column_name = name(p)?;
        with_options(p)?;
        Ok(column.then_some(AlterTableOperation::DropColumn { column_name, if_exists: false, drop_behavior: None }))
    })?;
    Ok(found.into_iter().flatten().collect())
}

/// `ALTER COLUMN` 뒤: `컬럼 형식 [COLLATE 이름] [NULL | NOT NULL] [SPARSE] [WITH (...)]`, `컬럼 ADD | DROP 속성`
fn alter_column(p: &mut Parser) -> Result<Option<AlterTableOperation>> {
    let column_name = p.parse_identifier()?;
    if take(p, &["ADD", "DROP"]).is_some() {
        match peek(p, 0).as_str() {
            "ROWGUIDCOL" | "PERSISTED" | "SPARSE" | "HIDDEN" => drop(p.next_token()),
            "MASKED" => masked(p)?,
            "NOT" => sequence(p, &["NOT", "FOR", "REPLICATION"])?,
            _ => return p.expected("a column property", p.peek_token()),
        }
        return Ok(None);
    }
    let data_type = data_type(p)?;
    loop {
        match peek(p, 0).as_str() {
            "COLLATE" => {
                p.next_token();
                name(p)?;
            }
            "NOT" => sequence(p, &["NOT", "NULL"])?,
            "NULL" | "SPARSE" => drop(p.next_token()),
            "MASKED" => masked(p)?,
            "WITH" if p.peek_nth_token_ref(1).token == Token::LParen => with_options(p)?,
            _ => break,
        }
    }
    Ok(Some(AlterTableOperation::AlterColumn { column_name, op: AlterColumnOperation::SetDataType { data_type, using: None } }))
}

/// `ALTER INDEX 이름 | ALL ON 테이블 REBUILD | REORGANIZE | DISABLE | SET (...) | RESUME | PAUSE | ABORT`
fn alter_index(p: &mut Parser) -> Result<Option<Statement>> {
    if peek(p, 3) != "ON" {
        return Ok(None);
    }
    (0..2).for_each(|_| drop(p.next_token()));
    name(p)?;
    p.next_token();
    p.parse_object_name(false)?;
    match expect(p, &["REBUILD", "REORGANIZE", "DISABLE", "SET", "RESUME", "PAUSE", "ABORT"])?.as_str() {
        "REBUILD" | "REORGANIZE" => {
            partition_option(p)?;
            with_options(p)?;
        }
        "SET" => options(p)?,
        "RESUME" => with_options(p)?,
        _ => {}
    }
    Ok(Some(nothing()))
}

/// `DROP INDEX [IF EXISTS] 인덱스 ON 테이블 [WITH (...)], ...`. `ON` 이 없는 예전 모양이면 읽지 않고 None
fn drop_index(p: &mut Parser) -> Result<Option<Statement>> {
    let if_exists = peek(p, 2) == "IF" && peek(p, 3) == "EXISTS";
    let at = if if_exists { 4 } else { 2 };
    if peek(p, at + 1) != "ON" {
        return Ok(None);
    }
    (0..at).for_each(|_| drop(p.next_token()));
    let names = list(p, |p| {
        let index = p.parse_object_name(false)?;
        // 목록의 다른 항목은 예전 모양 `테이블.인덱스` 일 수 있다
        if index.0.len() == 1 || peek(p, 0) == "ON" {
            p.expect_keyword(Keyword::ON)?;
            p.parse_object_name(false)?;
            with_options(p)?;
        }
        Ok(index)
    })?;
    Ok(Some(Statement::Drop { object_type: ObjectType::Index, if_exists, names, cascade: false, restrict: false, purge: false, temporary: false }))
}

// ---------------------------------------------------------------- 건너뛰는 문장

/// `CREATE | ALTER | DROP` 다음에 오면 그 문장을 읽지 않는 종류
const RARE: &[&str] = &[
    "AGGREGATE", "APPLICATION", "ASSEMBLY", "ASYMMETRIC", "AUTHORIZATION", "AVAILABILITY", "BROKER", "CERTIFICATE", "COLUMN", "CONTRACT",
    "CREDENTIAL", "CRYPTOGRAPHIC", "DATABASE", "DEFAULT", "ENDPOINT", "EVENT", "EXTERNAL", "FULLTEXT", "LOGIN", "MASTER", "MESSAGE", "PARTITION",
    "PRIMARY", "QUEUE", "REMOTE", "RESOURCE", "ROUTE", "RULE", "SECURITY", "SELECTIVE", "SERVER", "SERVICE", "SPATIAL", "STATISTICS", "SYMMETRIC",
    "SYNONYM", "TRIGGER", "USER", "WORKLOAD", "XML",
];

/// 파서가 모르는 권한의 첫 단어
const PERMISSIONS: &[&str] =
    &["ADMINISTER", "ALTER", "BACKUP", "CONNECT", "CONTROL", "IMPERSONATE", "RECEIVE", "SEND", "SHOWPLAN", "TAKE", "UNMASK", "VIEW"];

/// 검사하지 않는 드문 문장인지
fn is_rare(p: &Parser) -> bool {
    let second = peek(p, 1);
    match peek(p, 0).as_str() {
        "CREATE" if second == "DATABASE" => matches!(peek(p, 3).as_str(), "CONTAINMENT" | "ON" | "LOG" | "COLLATE" | "WITH" | "FOR" | "AS"),
        "DROP" if second == "DATABASE" => false,
        "ALTER" if second == "SCHEMA" => true,
        "CREATE" | "ALTER" | "DROP" => RARE.contains(&second.as_str()),
        "ENABLE" | "DISABLE" => second == "TRIGGER",
        "DENY" | "DBCC" | "BACKUP" | "RESTORE" => true,
        "BULK" => second == "INSERT",
        // 파서가 모르는 권한과 `ON SCHEMA::dbo`, `ON OBJECT::dbo.t`
        "GRANT" | "REVOKE" if PERMISSIONS.contains(&second.as_str()) => true,
        "GRANT" | "REVOKE" => (1..)
            .map(|k| p.peek_nth_token_ref(k))
            .take_while(|t| !matches!(t.token, Token::SemiColon | Token::EOF) && !matches!(word(Some(t)).as_str(), "TO" | "FROM"))
            .any(|t| t.token == Token::DoubleColon),
        _ => false,
    }
}

/// 드문 문장을 지난다. 다음 문장이 시작하거나 `;`, `GO` 가 나오면 끝이다
fn skip(p: &mut Parser) -> Result<()> {
    let first = word(Some(&p.next_token()));
    let permission = matches!(first.as_str(), "DENY" | "GRANT" | "REVOKE");
    // 권한 이름(`SELECT`, `DELETE`)은 `TO` 나 `FROM` 앞에 온다
    let (mut to, mut set) = (!permission, first == "ALTER");
    let mut previous = String::new();
    let mut read = 0;
    if first != "DBCC" && !permission {
        previous = word(Some(&p.next_token()));
    }
    while !matches!(p.peek_token_ref().token, Token::EOF) {
        let t = p.peek_token_ref();
        let w = word(Some(t));
        let inside = match w.as_str() {
            "WITH" => true,
            // `ALTER DATABASE d SET ...` 의 첫 `SET`
            "SET" if set => {
                set = false;
                true
            }
            "IF" => peek(p, 1) == "EXISTS" && read == 0,
            // `ALTER PARTITION FUNCTION f() MERGE RANGE (1)`
            "MERGE" => peek(p, 1) == "RANGE",
            // `WITH ROLLBACK IMMEDIATE`, `AFTER INSERT, UPDATE`, `FOR DELETE`
            _ => !to || matches!(previous.as_str(), "WITH" | "," | "FOR" | "AFTER" | "BEFORE"),
        };
        if ends_statement(t) && (w.is_empty() || !inside) {
            break;
        }
        to |= matches!(w.as_str(), "TO" | "FROM");
        previous = if t.token == Token::Comma { ",".into() } else { w };
        if t.token == Token::LParen {
            skip_parens(p)?;
        } else if t.token == Token::RParen {
            return p.expected("end of statement", p.peek_token());
        } else {
            p.next_token();
        }
        read += 1;
    }
    if read == 0 || !to {
        return p.expected("the rest of the statement", p.peek_token());
    }
    Ok(())
}

/// 오타로 보지 않을 단어 (`SWITCH` 는 `WITH` 와 비슷하다)
pub(crate) const WORDS: &[&str] = &["SWITCH"];
