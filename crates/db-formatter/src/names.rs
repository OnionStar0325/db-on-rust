//! 이름의 대소문자를 구분하는 DB(MySQL, SQL Server)에서 단어가 키워드인지 이름인지 가린다.
//!
//! MySQL 은 Linux 에서 테이블·별칭 이름의, SQL Server 는 대소문자를 구분하는 정렬에서 모든 이름의 대소문자를 구분한다.
//! 그래서 이름은 쓴 그대로 두고 키워드·자료형·내장 함수만 대문자로 바꾼다. 분명하지 않으면 이름으로 본다
//! (키워드를 소문자로 두어도 뜻은 같지만, 이름을 바꾸면 다른 것을 가리킨다).
//!
//! - 예약어는 따옴표 없이 이름이 될 수 없으므로 언제나 키워드다. 점 옆의 단어(`t.key`)는 언제나 이름이다.
//! - `이름(` 은 [`db_core::builtins`] 에 있으면 내장 함수다. 이름을 정하는 자리(`INTO count (`)면 이름이다.
//! - 예약어가 아닌 키워드(`OFFSET`, `ROWS`, `ENGINE`)와 자료형(`DATE`)은 그 문법에 맞는 자리에 있을 때만 키워드다.

use crate::lexer::{Kind, Token};
use db_core::builtins::{builtins, Builtin};
use db_core::DatabaseKind;
use std::collections::HashSet;
use std::sync::LazyLock;

/// 이름을 쓴 그대로 두는 DB 인지
pub fn keeps_name_case(kind: DatabaseKind) -> bool {
    matches!(kind, DatabaseKind::Mysql | DatabaseKind::Mssql)
}

/// 이름인 단어에 `keep` 을 표시한다. `kinds` 가 여럿이면 하나라도 이름으로 보는 단어는 이름이다.
pub(crate) fn mark(tokens: &mut [Token], kinds: &[DatabaseKind]) {
    let sig: Vec<usize> = (0..tokens.len()).filter(|&i| !matches!(tokens[i].kind, Kind::LineComment | Kind::BlockComment)).collect();
    let mut keep = vec![false; sig.len()];
    for db in kinds.iter().filter(|k| keeps_name_case(**k)) {
        let toks: Vec<&Token> = sig.iter().map(|&i| &tokens[i]).collect();
        let upper = Scan::new(&toks, *db).run();
        for (k, up) in keep.iter_mut().zip(upper) {
            *k |= !up;
        }
    }
    for (&i, k) in sig.iter().zip(keep) {
        tokens[i].keep = k && tokens[i].kind == Kind::Word;
    }
}

// ───────────── 단어 목록 ─────────────

type Words = LazyLock<HashSet<&'static str>>;

/// 빈칸으로 나눈 단어 목록
macro_rules! words {
    ($list:expr) => {
        LazyLock::new(|| $list.split_ascii_whitespace().collect())
    };
}

/// MySQL 5.7, MySQL 26, MariaDB 에서 모두 예약어인 것 (MySQL 26.10 에서 별칭으로 쓸 수 없음을 확인).
/// 5.7 이나 MariaDB 에서 이름이 될 수 있는 것(RANK, GROUPS, SYSTEM, ROWS …)은 넣지 않는다.
static MYSQL_RESERVED: Words = words!("ADD ALL ALTER ANALYZE AND AS ASC ASENSITIVE BEFORE BETWEEN BIGINT BINARY BLOB BOTH BY CALL CASCADE CASE CHANGE CHAR \
CHARACTER CHECK COLLATE COLUMN CONDITION CONSTRAINT CONTINUE CONVERT CREATE CROSS CURRENT_DATE CURRENT_TIME CURRENT_TIMESTAMP CURRENT_USER \
CURSOR DATABASE DATABASES DAY_HOUR DAY_MICROSECOND DAY_MINUTE DAY_SECOND DEC DECIMAL DECLARE DEFAULT DELAYED DELETE DESC DESCRIBE \
DETERMINISTIC DISTINCT DISTINCTROW DIV DOUBLE DROP DUAL EACH ELSE ELSEIF ENCLOSED ESCAPED EXISTS EXIT EXPLAIN FALSE FETCH FLOAT FOR FORCE \
FOREIGN FROM FULLTEXT GRANT GROUP HAVING HIGH_PRIORITY HOUR_MICROSECOND HOUR_MINUTE HOUR_SECOND IF IGNORE IN INDEX INFILE INNER INOUT \
INSENSITIVE INSERT INT INTEGER INTERVAL INTO IS ITERATE JOIN KEY KEYS KILL LEADING LEAVE LEFT LIKE LIMIT LINEAR LINES LOAD LOCALTIME \
LOCALTIMESTAMP LOCK LONG LONGBLOB LONGTEXT LOOP LOW_PRIORITY MATCH MAXVALUE MEDIUMBLOB MEDIUMINT MEDIUMTEXT MIDDLEINT MINUTE_MICROSECOND \
MINUTE_SECOND MOD MODIFIES NATURAL NOT NO_WRITE_TO_BINLOG NULL NUMERIC ON OPTIMIZE OPTION OPTIONALLY OR ORDER OUT OUTER OUTFILE PARTITION \
PRECISION PRIMARY PROCEDURE PURGE RANGE READ READS READ_WRITE REAL REFERENCES REGEXP RELEASE RENAME REPEAT REPLACE REQUIRE RESIGNAL RESTRICT \
RETURN REVOKE RIGHT RLIKE SCHEMA SCHEMAS SECOND_MICROSECOND SELECT SENSITIVE SEPARATOR SET SHOW SIGNAL SMALLINT SPATIAL SPECIFIC SQL \
SQLEXCEPTION SQLSTATE SQLWARNING SQL_BIG_RESULT SQL_CALC_FOUND_ROWS SQL_SMALL_RESULT SSL STARTING STRAIGHT_JOIN TABLE TERMINATED THEN \
TINYBLOB TINYINT TINYTEXT TO TRAILING TRIGGER TRUE UNDO UNION UNIQUE UNLOCK UNSIGNED UPDATE USAGE USE USING UTC_DATE UTC_TIME UTC_TIMESTAMP \
VALUES VARBINARY VARCHAR VARCHARACTER VARYING WHEN WHERE WHILE WITH WRITE XOR YEAR_MONTH ZEROFILL");

/// SQL Server 예약어 (SQL Server 2025 에서 별칭으로 쓸 수 없음을 확인). `public` 은 역할 이름이라서 뺐다
static MSSQL_RESERVED: Words = words!("ADD ALL ALTER AND ANY AS ASC AUTHORIZATION BACKUP BEGIN BETWEEN BREAK BROWSE BULK BY CASCADE CASE CHECK CHECKPOINT \
CLOSE CLUSTERED COALESCE COLLATE COLUMN COMMIT COMPUTE CONSTRAINT CONTAINS CONTAINSTABLE CONTINUE CONVERT CREATE CROSS CURRENT CURRENT_DATE \
CURRENT_TIME CURRENT_TIMESTAMP CURRENT_USER CURSOR DATABASE DBCC DEALLOCATE DECLARE DEFAULT DELETE DENY DESC DISTINCT DISTRIBUTED DOUBLE \
DROP ELSE END ERRLVL ESCAPE EXCEPT EXEC EXECUTE EXISTS EXIT EXTERNAL FETCH FILE FILLFACTOR FOR FOREIGN FREETEXT FREETEXTTABLE FROM FULL \
FUNCTION GOTO GRANT GROUP HAVING HOLDLOCK IDENTITY IDENTITY_INSERT IDENTITYCOL IF IN INDEX INNER INSERT INTERSECT INTO IS JOIN KEY KILL LEFT \
LIKE LINENO MERGE NATIONAL NOCHECK NONCLUSTERED NOT NULL NULLIF OF OFF OFFSETS ON OPEN OPENDATASOURCE OPENQUERY OPENROWSET OPENXML OPTION OR \
ORDER OUTER OVER PERCENT PIVOT PLAN PRIMARY PRINT PROC PROCEDURE RAISERROR READ READTEXT RECONFIGURE REFERENCES REPLICATION RESTORE RESTRICT \
RETURN REVERT REVOKE RIGHT ROLLBACK ROWCOUNT ROWGUIDCOL RULE SAVE SCHEMA SELECT SESSION_USER SET SETUSER SHUTDOWN SOME STATISTICS SYSTEM_USER \
TABLE TABLESAMPLE TEXTSIZE THEN TO TOP TRAN TRANSACTION TRIGGER TRUNCATE TRY_CONVERT TSEQUAL UNION UNIQUE UNPIVOT UPDATE UPDATETEXT USE USER \
VALUES VARYING VIEW WAITFOR WHEN WHERE WHILE WITH WRITETEXT");

static MYSQL_TYPES: Words = words!("BIT BOOL BOOLEAN DATE DATETIME ENUM FIXED GEOMETRY GEOMETRYCOLLECTION INET4 INET6 JSON LINESTRING MULTILINESTRING \
MULTIPOINT MULTIPOLYGON NATIONAL NCHAR NVARCHAR POINT POLYGON SERIAL SIGNED TEXT TIME TIMESTAMP UUID VECTOR YEAR");

/// MySQL 자료형 가운데 예약어인 것
static MYSQL_RESERVED_TYPES: Words = words!(
    "BIGINT BINARY BLOB CHAR CHARACTER DEC DECIMAL DOUBLE FLOAT INT INTEGER LONGBLOB LONGTEXT MEDIUMBLOB MEDIUMINT MEDIUMTEXT NUMERIC REAL \
SMALLINT TINYBLOB TINYINT TINYTEXT UNSIGNED VARBINARY VARCHAR ZEROFILL"
);

/// 시스템 자료형은 대소문자를 구분하는 DB 에서도 대문자로 쓸 수 있다 (확인함). 사용자 자료형과 `sysname` 은 이름이다
static MSSQL_TYPES: Words = words!("BIGINT BINARY BIT CHAR CHARACTER DATE DATETIME DATETIME2 DATETIMEOFFSET DEC DECIMAL FLOAT GEOGRAPHY GEOMETRY \
HIERARCHYID IMAGE INT INTEGER JSON MONEY NCHAR NTEXT NUMERIC NVARCHAR REAL ROWVERSION SMALLDATETIME SMALLINT SMALLMONEY SQL_VARIANT TEXT TIME \
TIMESTAMP TINYINT UNIQUEIDENTIFIER VARBINARY VARCHAR VECTOR XML");

/// `WITH (NOLOCK)` 의 힌트
static MSSQL_HINTS: Words = words!("FORCESCAN FORCESEEK IGNORE_CONSTRAINTS IGNORE_TRIGGERS KEEPDEFAULTS KEEPIDENTITY NOEXPAND NOLOCK NOWAIT PAGLOCK \
READCOMMITTED READCOMMITTEDLOCK READPAST READUNCOMMITTED REPEATABLEREAD ROWLOCK SERIALIZABLE SNAPSHOT TABLOCK TABLOCKX UPDLOCK XLOCK");

static CURSOR_OPTIONS: Words = words!("DYNAMIC FAST_FORWARD FORWARD_ONLY GLOBAL INSENSITIVE KEYSET LOCAL OPTIMISTIC READ_ONLY SCROLL SCROLL_LOCKS STATIC TYPE_WARNING");

/// `CREATE` 뒤, 객체 종류 앞에 오는 단어
static CREATE_MODIFIERS: Words = words!("AGGREGATE ALGORITHM CLUSTERED COLUMNSTORE DEFINER EXTERNAL FULLTEXT INVOKER MERGE NONCLUSTERED OFFLINE ONLINE OR ALTER \
PRIMARY REPLACE SECURITY SPATIAL SQL TEMPORARY TEMPTABLE UNDEFINED UNIQUE XML");

/// `CREATE` / `ALTER` / `DROP` 뒤의 객체 종류
static OBJECTS: Words = words!("ASSEMBLY CERTIFICATE DATABASE EVENT FUNCTION INDEX LOGIN PROC PROCEDURE ROLE SCHEMA SEQUENCE SERVER STATISTICS SYNONYM TABLE \
TABLESPACE TRIGGER TYPE USER VIEW");

/// 컬럼 정의에서 이름과 자료형 뒤에 오는, 예약어가 아닌 단어
static COLUMN_OPTIONS: Words = words!("ACTION ALWAYS AUTO_INCREMENT ENFORCED GENERATED HIDDEN INVISIBLE MASKED NO PERSISTED PERSISTENT SPARSE STORED VIRTUAL VISIBLE");

static SHOW_WORDS: Words = words!("BINARY CHARSET COLLATION COLUMNS COUNT ENGINE ENGINES ERRORS EVENT EVENTS EXTENDED FIELDS FULL FUNCTION GLOBAL GRANTS INDEXES \
LOCAL LOGS MASTER OPEN PLUGINS PRIVILEGES PROCESSLIST PROFILE PROFILES REPLICA SESSION SLAVE STATUS STORAGE TABLES TRIGGERS USER VARIABLES \
VIEW WARNINGS");

/// 문장 처음에 오는, 예약어가 아닌 MySQL 키워드
static MYSQL_STATEMENTS: Words = words!("BEGIN BINLOG CACHE CHECKSUM CLONE CLOSE COMMIT DEALLOCATE DO END EXECUTE FLUSH HANDLER HELP IMPORT INSTALL OPEN \
PREPARE REPAIR RESET RESTART ROLLBACK SAVEPOINT SHUTDOWN START STOP TRUNCATE UNINSTALL UNTIL XA");

static MYSQL_UNITS: Words = words!("DAY DAY_HOUR DAY_MICROSECOND DAY_MINUTE DAY_SECOND HOUR HOUR_MICROSECOND HOUR_MINUTE HOUR_SECOND MICROSECOND MINUTE \
MINUTE_MICROSECOND MINUTE_SECOND MONTH QUARTER SECOND SECOND_MICROSECOND SQL_TSI_DAY SQL_TSI_HOUR SQL_TSI_MINUTE SQL_TSI_MONTH SQL_TSI_QUARTER \
SQL_TSI_SECOND SQL_TSI_WEEK SQL_TSI_YEAR WEEK YEAR YEAR_MONTH");

static MSSQL_DATEPARTS: Words = words!("D DAY DAYOFYEAR DD DW DY HH HOUR ISOWK ISOWW ISO_WEEK M MCS MI MICROSECOND MILLISECOND MINUTE MM MONTH MS N NANOSECOND NS \
Q QQ QUARTER S SECOND SS TZ TZOFFSET W WEEK WEEKDAY WK WW Y YEAR YY YYYY");

fn has(list: &Words, word: &str) -> bool {
    list.contains(word)
}

fn one_of(word: &str, words: &[&str]) -> bool {
    words.contains(&word)
}

/// 뒤에 피연산자가 오는 단어. 이런 단어 뒤의 단어는 아직 식의 처음이다.
/// 값으로 끝나는 예약어(`END`, `NULL`, `CURRENT_DATE`)만 아니다.
fn ends_value(word: &str) -> bool {
    word.starts_with("CURRENT_") || word.starts_with("UTC_") || one_of(word, &["END", "NULL", "TRUE", "FALSE", "DEFAULT", "USER", "LOCALTIME", "LOCALTIMESTAMP"])
}

// ───────────── 훑기 ─────────────

/// 괄호가 무엇을 담는지
#[derive(Clone, Copy, PartialEq)]
enum Group {
    Other,
    /// 컬럼 정의나 매개변수 목록 (`이름 자료형 …`)
    Def,
    /// 키 컬럼 목록 (`KEY k (name(10))`)
    Keys,
    /// `OPTION (…)`
    Options,
    /// 테이블 힌트나 인덱스 옵션 `WITH (…)`
    Hints,
    /// `OVER (…)`
    Window,
    /// 자료형의 길이 (`VARCHAR(MAX)`)
    Length,
}

struct Level {
    group: Group,
    /// 괄호 앞의 단어 (`CAST`). 점이 붙은 이름이면 빈 문자열
    func: String,
    /// 지금 절의 키워드
    clause: String,
    /// SELECT 같은 문장이 있는 괄호인지. 아니면 FROM 은 `EXTRACT(x FROM y)` 의 것이다
    query: bool,
    /// 닫히지 않은 CASE 수
    cases: usize,
    /// 최상위 쉼표 뒤로 지난 토큰 수
    pos: usize,
}

impl Level {
    fn new(group: Group, func: &str) -> Self {
        Self { group, func: func.into(), clause: String::new(), query: false, cases: 0, pos: 0 }
    }
}

struct Scan<'a> {
    t: &'a [&'a Token],
    db: DatabaseKind,
    mysql: bool,
    /// 대문자로 바꾼 단어. 단어가 아니면 빈 문자열
    w: Vec<String>,
    /// 키워드로 정한 단어
    up: Vec<bool>,
    close: Vec<usize>,
    stack: Vec<Level>,
    /// 문장의 첫 키워드
    head: String,
    /// CREATE / ALTER / DROP 의 객체 종류
    object: String,
    /// CREATE 와 객체 종류 사이
    prelude: bool,
    /// 문장에서 지난 최상위 괄호 수
    groups: usize,
    /// 바로 앞 END 가 CASE 의 것인지
    case_end: bool,
}

impl<'a> Scan<'a> {
    fn new(t: &'a [&'a Token], db: DatabaseKind) -> Self {
        let mut close = vec![t.len(); t.len()];
        let mut open = Vec::new();
        for (i, x) in t.iter().enumerate() {
            match x.kind {
                Kind::LParen => open.push(i),
                Kind::RParen => {
                    if let Some(o) = open.pop() {
                        close[o] = i;
                    }
                }
                _ => {}
            }
        }
        Self {
            w: t.iter().map(|x| if x.kind == Kind::Word { x.text.to_uppercase() } else { String::new() }).collect(),
            up: vec![false; t.len()],
            mysql: db == DatabaseKind::Mysql,
            stack: vec![Level::new(Group::Other, "")],
            head: String::new(),
            object: String::new(),
            prelude: false,
            groups: 0,
            case_end: false,
            t,
            db,
            close,
        }
    }

    // ── 이웃 ──

    fn word(&self, i: usize) -> &str {
        self.w.get(i).map_or("", String::as_str)
    }

    /// `back` 칸 앞의 단어가 키워드면 그 단어
    fn before(&self, i: usize, back: usize) -> &str {
        match i.checked_sub(back) {
            Some(k) if self.up[k] => &self.w[k],
            _ => "",
        }
    }

    fn kind(&self, i: usize) -> Option<Kind> {
        self.t.get(i).map(|t| t.kind)
    }

    fn prev_kind(&self, i: usize, back: usize) -> Option<Kind> {
        i.checked_sub(back).and_then(|k| self.kind(k))
    }

    fn text(&self, i: usize) -> &str {
        self.t.get(i).map_or("", |t| t.text.as_str())
    }

    fn prev_text(&self, i: usize) -> &str {
        i.checked_sub(1).map_or("", |k| self.text(k))
    }

    fn is_name(&self, i: usize) -> bool {
        match self.kind(i) {
            Some(Kind::Quoted) => true,
            Some(Kind::Word) => !self.up[i],
            _ => false,
        }
    }

    fn prev_is_name(&self, i: usize, back: usize) -> bool {
        i.checked_sub(back).is_some_and(|k| self.is_name(k))
    }

    /// 앞 토큰에서 값이 끝났는지
    fn after_value(&self, i: usize) -> bool {
        let Some(k) = i.checked_sub(1) else { return false };
        match self.t[k].kind {
            Kind::Quoted | Kind::Str | Kind::Num | Kind::Bind | Kind::RParen => true,
            Kind::Word => !self.up[k] || ends_value(&self.w[k]),
            _ => false,
        }
    }

    /// `i` 에서 시작하는 값 하나(숫자, 변수, 괄호)의 다음 자리
    fn skip_value(&self, i: usize) -> Option<usize> {
        match self.kind(i)? {
            Kind::Num | Kind::Bind | Kind::Str => Some(i + 1),
            Kind::LParen => Some(self.close[i] + 1),
            _ => None,
        }
    }

    fn at_end(&self, i: usize) -> bool {
        matches!(self.kind(i), None | Some(Kind::Semi | Kind::RParen | Kind::Comma))
    }

    fn level(&self) -> &Level {
        self.stack.last().unwrap()
    }

    fn reserved(&self, word: &str) -> bool {
        has(if self.mysql { &MYSQL_RESERVED } else { &MSSQL_RESERVED }, word)
    }

    fn is_type(&self, word: &str) -> bool {
        has(if self.mysql { &MYSQL_TYPES } else { &MSSQL_TYPES }, word)
    }

    fn builtin(&self, word: &str) -> Option<&'static Builtin> {
        builtins(self.db).and_then(|set| set.get(word))
    }

    /// 점 옆의 단어. `select .5` 의 `.5` 는 띄어 쓴 숫자라서 아니다
    fn dotted(&self, i: usize) -> bool {
        self.prev_kind(i, 1) == Some(Kind::Dot)
            || self.kind(i + 1) == Some(Kind::Dot)
            || self.t.get(i + 1).is_some_and(|n| n.ws.is_empty() && n.kind != Kind::Dot && n.text.starts_with('.') && !self.reserved(&self.w[i]))
    }

    /// 문장이 시작하는 자리
    fn at_start(&self, i: usize) -> bool {
        matches!(self.prev_kind(i, 1), None | Some(Kind::Semi))
            || self.prev_text(i) == ":"
            || (self.level().cases == 0 && one_of(self.before(i, 1), &["BEGIN", "THEN", "ELSE", "DO", "LOOP", "REPEAT", "TRY", "CATCH"]))
    }

    // ── 진행 ──

    fn run(mut self) -> Vec<bool> {
        for i in 0..self.t.len() {
            match self.t[i].kind {
                Kind::LParen => {
                    let group = self.group_kind(i);
                    let func = match i.checked_sub(1) {
                        Some(k) if self.up[k] => self.w[k].clone(),
                        _ => String::new(),
                    };
                    self.groups += usize::from(self.stack.len() == 1);
                    self.stack.last_mut().unwrap().pos += 1;
                    self.stack.push(Level::new(group, &func));
                }
                Kind::RParen => {
                    if self.stack.len() > 1 {
                        self.stack.pop();
                    }
                }
                Kind::Comma => self.stack.last_mut().unwrap().pos = 0,
                Kind::Semi => {
                    self.stack = vec![Level::new(Group::Other, "")];
                    self.head.clear();
                    self.object.clear();
                    self.prelude = false;
                    self.groups = 0;
                }
                Kind::Word => {
                    self.up[i] = self.up[i] || self.is_keyword(i);
                    self.advance(i);
                    let in_out = self.up[i] && one_of(&self.w[i], &["IN", "OUT", "INOUT"]);
                    let level = self.stack.last_mut().unwrap();
                    level.pos += usize::from(!(in_out && level.pos == 0));
                }
                _ => self.stack.last_mut().unwrap().pos += 1,
            }
        }
        self.up
    }

    /// 정한 단어에 맞춰 문장과 절의 상태를 바꾼다
    fn advance(&mut self, i: usize) {
        if !self.up[i] {
            // `DEFINER = admin VIEW v` 의 admin 뒤에는 종류가 이어진다
            self.prelude &= self.prev_text(i) == "=";
            return;
        }
        let word = self.w[i].clone();
        let prev = self.before(i, 1).to_string();
        let start = self.at_start(i);
        let from_distinct = word == "FROM" && prev == "DISTINCT" && one_of(self.before(i, 2), &["IS", "NOT"]);

        if self.prelude && has(&OBJECTS, &word) && self.object.is_empty() {
            self.object = word.clone();
            self.prelude = false;
        }
        if self.stack.len() == 1 && !(self.head == "CREATE" && self.object == "TABLE" && self.groups == 0 && word != "SELECT") {
            let next = self.word(i + 1);
            // SQL Server 는 문장 사이의 `;` 을 생략할 수 있다
            let begins = match word.as_str() {
                "CREATE" | "ALTER" | "DROP" => start || (has(&OBJECTS, next) && prev != "OR" && self.head != "GRANT" && (self.head != "ALTER" || next == "TABLE")),
                "INSERT" | "UPDATE" | "DELETE" | "MERGE" => {
                    start || (self.after_value(i) && self.prev_kind(i, 1) != Some(Kind::Comma) && !one_of(&prev, &["AFTER", "OF", "FOR"]))
                }
                "SELECT" | "DECLARE" | "EXEC" | "EXECUTE" | "PRINT" | "RETURN" | "BEGIN" | "IF" | "WHILE" | "SHOW" | "CALL" | "USE" => {
                    word != "IF" || !one_of(&prev, &["TABLE", "VIEW", "DATABASE", "PROCEDURE", "FUNCTION", "COLUMN", "INDEX", "END"])
                }
                _ => start,
            };
            if begins {
                self.prelude = one_of(&word, &["CREATE", "ALTER", "DROP"]);
                self.head = word.clone();
                self.object.clear();
                self.groups = 0;
            }
        }

        let level = self.stack.last_mut().unwrap();
        match word.as_str() {
            "CASE" if prev != "END" => level.cases += 1,
            "END" => {
                self.case_end = level.cases > 0;
                level.cases = level.cases.saturating_sub(1);
            }
            _ => {}
        }
        if one_of(&word, &["SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "SHOW", "REPLACE"]) {
            level.query = true;
        }
        match word.as_str() {
            "FROM" if from_distinct => {}
            "FROM" if !level.query => level.clause = "FROM ARGUMENT".into(),
            "JOIN" | "APPLY" | "STRAIGHT_JOIN" => level.clause = "FROM".into(),
            // `WITH (NOLOCK)`, `WITH TIES` 는 CTE 가 아니다
            "WITH" if !(start || level.pos == 0 || prev == "AS") => {}
            "FROM" | "SELECT" | "WHERE" | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "ON" | "SET" | "VALUES" | "WITH" | "USING" | "INTO" | "FETCH"
            | "OFFSET" | "FOR" | "UPDATE" | "INSERT" | "DELETE" | "SHOW" | "UNION" | "EXCEPT" | "INTERSECT" => level.clause = word,
            _ => {}
        }
        if self.up[i] && self.w[i] == "INTERVAL" {
            self.mark_interval_unit(i);
        }
    }

    /// MySQL `INTERVAL 식 단위` 의 단위. 식이 끝난 다음의 첫 단위다 (`interval day day` 의 첫 day 는 컬럼)
    fn mark_interval_unit(&mut self, i: usize) {
        if !self.mysql {
            return;
        }
        let mut value = false;
        let mut k = i + 1;
        while k < self.t.len() {
            match self.t[k].kind {
                Kind::LParen => {
                    // `INTERVAL(1, 2)` 는 함수다
                    let mut depth = 0usize;
                    let list = (k + 1..self.close[k]).any(|j| {
                        match self.t[j].kind {
                            Kind::LParen => depth += 1,
                            Kind::RParen => depth = depth.saturating_sub(1),
                            _ => {}
                        }
                        depth == 0 && self.t[j].kind == Kind::Comma
                    });
                    if k == i + 1 && list {
                        return;
                    }
                    k = self.close[k];
                    value = true;
                }
                Kind::RParen | Kind::Comma | Kind::Semi => return,
                Kind::Word if value && has(&MYSQL_UNITS, &self.w[k]) && !self.dotted(k) => {
                    self.up[k] = true;
                    return;
                }
                Kind::Word if self.reserved(&self.w[k]) && !self.dotted(k) => {
                    if one_of(&self.w[k], &["SELECT", "FROM", "WHERE", "ORDER", "GROUP", "HAVING", "LIMIT", "AS", "INTERVAL", "ON", "SET"]) {
                        return;
                    }
                    value = ends_value(&self.w[k]);
                }
                Kind::Op | Kind::Dot => value = false,
                _ => value = true,
            }
            k += 1;
        }
    }

    fn group_kind(&self, i: usize) -> Group {
        let prev = self.before(i, 1);
        let top = self.stack.len() == 1;
        let routine = one_of(&self.object, &["PROCEDURE", "PROC", "FUNCTION"]);
        match prev {
            "OPTION" if !self.mysql => return Group::Options,
            "OVER" => return Group::Window,
            "AS" if self.before(i, 3) == "WINDOW" => return Group::Window,
            "WITH" if !self.mysql => {
                // `OPENJSON(…) WITH (이름 자료형 경로)`
                let rowset = self.prev_kind(i, 2) == Some(Kind::RParen)
                    && (0..i - 2).any(|o| self.close[o] == i - 2 && o > 0 && one_of(self.before(o, 1), &["OPENJSON", "OPENXML", "OPENROWSET"]));
                return if rowset { Group::Def } else { Group::Hints };
            }
            "TABLE" | "COLUMNS" => return Group::Def,
            "KEY" => return Group::Keys,
            _ => {}
        }
        if self.head == "CREATE" && top && self.groups == 0 && (self.object == "TABLE" || routine) && self.prev_is_name(i, 1) {
            return Group::Def;
        }
        if self.head == "CREATE" && top && self.object == "INDEX" && self.prev_is_name(i, 1) {
            return Group::Keys;
        }
        if self.prev_is_name(i, 1) && one_of(self.before(i, 2), &["KEY", "INDEX", "UNIQUE", "REFERENCES"]) {
            return Group::Keys;
        }
        if self.is_type(prev) || (self.mysql && one_of(prev, &["CHAR", "VARCHAR", "BINARY", "VARBINARY", "DECIMAL"])) {
            return Group::Length;
        }
        Group::Other
    }

    // ── 판단 ──

    fn is_keyword(&self, i: usize) -> bool {
        let word = self.w[i].as_str();
        if word.starts_with('#') || self.dotted(i) || self.prev_text(i) == "::" {
            return false;
        }
        // 이름에 붙은 바인드 변수나 `user@host`
        if self.t.get(i + 1).is_some_and(|n| n.kind == Kind::Bind && n.ws.is_empty()) {
            return self.reserved(word);
        }
        if self.reserved(word) {
            return true;
        }
        if self.text(i + 1) == "::" {
            return false;
        }
        // 정의 목록의 첫 단어는 컬럼이나 매개변수 이름이다
        if self.level().group == Group::Def && self.level().pos == 0 {
            return (word == "PERIOD" && self.word(i + 1) == "FOR")
                || (word == "NESTED" && (self.word(i + 1) == "PATH" || self.kind(i + 1) == Some(Kind::Str)));
        }
        if self.kind(i + 1) == Some(Kind::LParen) {
            if self.names_something(i, word) {
                return false;
            }
            if self.builtin(word).is_some() || (self.is_type(word) && self.is_length(i + 1)) {
                return true;
            }
        }
        (self.is_type(word) && self.type_position(i))
            || self.datepart(i, word)
            || self.create_word(i, word)
            || self.phrase(i, word)
            || if self.mysql { self.mysql_phrase(i, word) } else { self.mssql_phrase(i, word) }
    }

    /// 괄호가 뒤따르지만 함수 호출이 아니라 이름을 정하거나 가리키는 자리인지 (`INTO count (`, `WITH rank (`, `FROM date (`)
    fn names_something(&self, i: usize, word: &str) -> bool {
        let level = self.level();
        let prev = self.before(i, 1);
        let table_function = self.builtin(word).is_some_and(|f| f.table);
        // 키 컬럼의 앞부분 길이 `KEY k (text(10))`
        if level.group == Group::Keys {
            return true;
        }
        let after = [
            "INTO", "TABLE", "VIEW", "PROCEDURE", "PROC", "FUNCTION", "TRIGGER", "INDEX", "KEY", "CONSTRAINT", "REFERENCES", "CALL", "EXEC", "EXECUTE",
            "UPDATE", "INSERT", "TYPE", "UNIQUE", "IGNORE", "RECURSIVE", "OPEN",
        ];
        if one_of(prev, &after) && !(prev == "UPDATE" && level.clause == "ON") {
            return true;
        }
        // `CREATE TABLE IF NOT EXISTS count (`
        if prev == "EXISTS" && matches!(self.head.as_str(), "CREATE" | "ALTER" | "DROP") && !level.query {
            return true;
        }
        if prev == "ON" && self.head == "CREATE" && self.object == "INDEX" {
            return true;
        }
        if level.clause == "WITH" && (prev == "WITH" || self.prev_kind(i, 1) == Some(Kind::Comma)) {
            return true;
        }
        // FROM 절의 테이블과 별칭 (`FROM a count (x)`). 테이블 함수만 함수다
        if level.clause == "FROM" {
            return !table_function;
        }
        false
    }

    /// `(10)`, `(10, 2)`, `(MAX)`
    fn is_length(&self, open: usize) -> bool {
        let close = self.close[open];
        close > open + 1 && (open + 1..close).all(|k| matches!(self.t[k].kind, Kind::Num | Kind::Comma) || self.w[k] == "MAX")
    }

    fn type_position(&self, i: usize) -> bool {
        let level = self.level();
        let prev = self.before(i, 1);
        let alter = self.stack.len() == 1 && self.head == "ALTER" && self.object == "TABLE";
        match prev {
            "AS" if one_of(&level.func, &["CAST", "TRY_CAST", "PARSE", "TRY_PARSE"]) => return true,
            // `@v AS INT`
            "AS" if self.prev_kind(i, 2) == Some(Kind::Bind) => return one_of(&self.head, &["DECLARE", "CREATE", "ALTER"]),
            "RETURNS" => return true,
            "RETURNING" => return self.mysql && level.func == "JSON_VALUE",
            "FROM" => return self.head == "CREATE" && self.object == "TYPE",
            "NATIONAL" => return true,
            _ => {}
        }
        if level.group == Group::Def {
            return level.pos == 1;
        }
        if one_of(&level.func, &["CONVERT", "TRY_CONVERT"]) {
            return if self.mysql { self.prev_kind(i, 1) == Some(Kind::Comma) } else { self.prev_kind(i, 1) == Some(Kind::LParen) };
        }
        if !self.mysql && self.prev_kind(i, 1) == Some(Kind::Bind) {
            return one_of(&self.head, &["DECLARE", "CREATE", "ALTER"]) && level.clause != "SELECT";
        }
        if self.mysql && self.head == "DECLARE" {
            return self.prev_is_name(i, 1);
        }
        if alter && self.prev_is_name(i, 1) {
            let (second, third) = (self.before(i, 2), self.before(i, 3));
            return (one_of(second, &["ADD", "COLUMN", "MODIFY", "EXISTS"]) && third != "CHANGE" && third != "RENAME")
                || third == "CHANGE"
                || (third == "COLUMN" && self.before(i, 4) == "CHANGE")
                || (!self.mysql && self.prev_kind(i, 2) == Some(Kind::Comma));
        }
        false
    }

    /// 날짜 함수의 첫째 인수나 `EXTRACT(단위 FROM …)` 의 단위
    fn datepart(&self, i: usize, word: &str) -> bool {
        let level = self.level();
        if level.pos != 0 || self.prev_kind(i, 1) != Some(Kind::LParen) {
            return false;
        }
        let comma = self.kind(i + 1) == Some(Kind::Comma);
        if self.mysql {
            return (level.func == "EXTRACT" && has(&MYSQL_UNITS, word) && self.word(i + 1) == "FROM")
                || (comma && one_of(&level.func, &["TIMESTAMPDIFF", "TIMESTAMPADD"]) && has(&MYSQL_UNITS, word))
                || (comma && level.func == "GET_FORMAT" && one_of(word, &["DATE", "TIME", "DATETIME", "TIMESTAMP"]));
        }
        comma
            && has(&MSSQL_DATEPARTS, word)
            && one_of(&level.func, &["DATEADD", "DATEDIFF", "DATEDIFF_BIG", "DATENAME", "DATEPART", "DATETRUNC", "DATE_BUCKET"])
    }

    /// `CREATE [OR REPLACE] … 종류`
    fn create_word(&self, i: usize, word: &str) -> bool {
        let set = self.prev_text(i) == "=" && !one_of(word, &["UNDEFINED", "TEMPTABLE", "MERGE"]);
        self.prelude && self.stack.len() == 1 && !set && (has(&OBJECTS, word) || has(&CREATE_MODIFIERS, word))
    }

    /// 두 DB 에 모두 있는, 예약어가 아닌 키워드
    fn phrase(&self, i: usize, word: &str) -> bool {
        let level = self.level();
        let (prev, second, next) = (self.before(i, 1), self.before(i, 2), self.word(i + 1));
        let value_next = matches!(self.kind(i + 1), Some(Kind::Num | Kind::Bind | Kind::LParen));
        let row = |k: Option<usize>| k.is_some_and(|k| one_of(self.word(k), &["ROW", "ROWS"]));
        let fetch = level.clause == "FETCH";
        let window = level.group == Group::Window;
        match word {
            // 창 함수의 틀
            "ROWS" | "ROW" if fetch && (next == "ONLY" || (next == "WITH" && self.word(i + 2) == "TIES")) => true,
            "ROW" | "ROWS" if level.clause == "OFFSET" && self.after_value(i) => true,
            "ROWS" | "RANGE" | "GROUPS" if window => {
                one_of(next, &["BETWEEN", "UNBOUNDED"]) && self.kind(i + 2) != Some(Kind::Comma)
                    || (next == "CURRENT" && self.word(i + 2) == "ROW")
                    || self.skip_value(i + 1).is_some_and(|k| one_of(self.word(k), &["PRECEDING", "FOLLOWING"]))
            }
            "UNBOUNDED" => window && one_of(next, &["PRECEDING", "FOLLOWING"]),
            "PRECEDING" | "FOLLOWING" => window && self.after_value(i) || prev == "UNBOUNDED",
            "CURRENT" => window && next == "ROW",
            "ROW" if prev == "CURRENT" => true,
            "ONLY" => (fetch && one_of(prev, &["ROW", "ROWS"])) || (prev == "READ" && second != "SELECT"),
            "NEXT" | "FIRST" if fetch && prev == "FETCH" => next == "FROM" || value_next || row(Some(i + 1)),
            "OFFSET" if value_next => {
                (level.clause == "ORDER" && self.after_value_or_direction(i) && row(self.skip_value(i + 1))) || (self.mysql && level.clause == "LIMIT" && self.after_value(i))
            }
            // 트랜잭션
            "TRANSACTION" => one_of(prev, &["START", "SET", "GLOBAL", "SESSION"]),
            "ISOLATION" => prev == "TRANSACTION",
            "LEVEL" => prev == "ISOLATION",
            "UNCOMMITTED" | "COMMITTED" => prev == "READ" && second == "LEVEL",
            "REPEATABLE" | "SERIALIZABLE" | "SNAPSHOT" => prev == "LEVEL",
            "WORK" => one_of(prev, &["COMMIT", "ROLLBACK", "BEGIN"]),
            // 자료 정의
            "ACTION" => prev == "NO",
            "NO" => next == "ACTION" && one_of(prev, &["DELETE", "UPDATE"]),
            "RETURNS" => self.head == "CREATE" && self.object == "FUNCTION" && self.prev_kind(i, 1) == Some(Kind::RParen),
            "AFTER" if self.object == "TRIGGER" => one_of(next, &["INSERT", "UPDATE", "DELETE"]),
            "ROLLUP" | "CUBE" => (prev == "WITH" && next != "AS") || (level.clause == "GROUP" && self.kind(i + 1) == Some(Kind::LParen)),
            "GROUPING" => next == "SETS",
            "SETS" => prev == "GROUPING",
            "WINDOW" => {
                matches!(self.kind(i + 1), Some(Kind::Word | Kind::Quoted)) && self.word(i + 2) == "AS" && self.kind(i + 3) == Some(Kind::LParen)
                    && self.after_value(i)
            }
            "RECURSIVE" => prev == "WITH" && next != "AS" && matches!(self.kind(i + 1), Some(Kind::Word | Kind::Quoted)),
            // 컬럼 정의의 나머지
            _ if has(&COLUMN_OPTIONS, word) => self.column_option(i, word),
            _ => false,
        }
    }

    /// `ORDER BY a DESC` 처럼 정렬 방향 뒤도 값의 끝으로 본다
    fn after_value_or_direction(&self, i: usize) -> bool {
        self.after_value(i) || one_of(self.before(i, 1), &["ASC", "DESC"])
    }

    fn column_option(&self, i: usize, word: &str) -> bool {
        let level = self.level();
        let def = level.group == Group::Def && level.pos >= 2;
        let alter = self.stack.len() == 1 && self.head == "ALTER" && self.object == "TABLE" && {
            let prev = self.before(i, 1);
            !prev.is_empty() && !one_of(prev, &["ADD", "ALTER", "CHANGE", "COLUMN", "DROP", "INDEX", "KEY", "MODIFY", "RENAME", "TABLE", "TO", "CONSTRAINT", "AFTER"])
                || self.prev_kind(i, 1) == Some(Kind::RParen)
        };
        // `ENGINE=InnoDB AUTO_INCREMENT=5` 는 테이블 옵션에서 본다
        (def || alter) && self.prev_kind(i, 1) != Some(Kind::Op) && (word != "AUTO_INCREMENT" || self.text(i + 1) != "=")
    }

    // ── MySQL ──

    fn mysql_phrase(&self, i: usize, word: &str) -> bool {
        let level = self.level();
        let (prev, second, next) = (self.before(i, 1), self.before(i, 2), self.word(i + 1));
        let next_kind = self.kind(i + 1);
        let top = self.stack.len() == 1;
        let ddl = one_of(&self.head, &["CREATE", "ALTER"]);
        let routine = self.head == "CREATE" && one_of(&self.object, &["PROCEDURE", "FUNCTION", "TRIGGER", "EVENT"]);

        // CASE 의 END 는 값 뒤에 온다. `case when end > 1` 의 end 는 컬럼이다
        if word == "END" && level.cases > 0 {
            return self.after_value(i);
        }
        if self.at_start(i) && next_kind != Some(Kind::Dot) && self.text(i + 1) != ":" && has(&MYSQL_STATEMENTS, word) {
            return true;
        }
        // `CREATE TABLE … ENGINE=InnoDB COMMENT='x'`
        if ddl && top && one_of(&self.object, &["TABLE", "DATABASE", "SCHEMA"]) && self.text(i + 1) == "=" {
            return true;
        }
        match word {
            "BEGIN" => routine && top && (self.prev_kind(i, 1) == Some(Kind::RParen) || one_of(prev, &["ROW", "DO", "DETERMINISTIC", "SQL", "DATA", "INVOKER", "DEFINER"]) || self.prev_is_type(i)),
            "ROW" => prev == "EACH" || (next_kind == Some(Kind::LParen) && (prev == "VALUES" || self.prev_kind(i, 1) == Some(Kind::Comma))),
            "DO" => one_of(&self.head, &["WHILE"]) || (routine && self.object == "EVENT"),
            "HANDLER" => one_of(prev, &["CONTINUE", "EXIT", "UNDO"]),
            "FOUND" => prev == "NOT" && second == "FOR",
            "SAVEPOINT" => one_of(prev, &["TO", "RELEASE"]),
            "DUPLICATE" => prev == "ON" && next == "KEY",
            "SHARE" => prev == "FOR" || (prev == "IN" && next == "MODE"),
            "MODE" => one_of(prev, &["SHARE", "BOOLEAN", "LANGUAGE"]),
            "BOOLEAN" => prev == "IN" && next == "MODE",
            "LANGUAGE" => prev == "NATURAL" || (next == "SQL" && routine),
            "QUERY" => prev == "WITH" && next == "EXPANSION" || prev == "KILL",
            "EXPANSION" => prev == "QUERY",
            "AGAINST" => next_kind == Some(Kind::LParen) && self.prev_kind(i, 1) == Some(Kind::RParen),
            "SKIP" => next == "LOCKED" && (one_of(prev, &["UPDATE", "SHARE"]) || (one_of(&level.clause, &["FOR", "UPDATE"]) && self.after_value(i))),
            "LOCKED" => prev == "SKIP",
            "NOWAIT" => one_of(&level.clause, &["FOR", "UPDATE"]) && self.after_value(i) || one_of(prev, &["UPDATE", "SHARE"]),
            "OF" => one_of(prev, &["SHARE", "MEMBER"]) || (prev == "UPDATE" && second == "FOR"),
            "MEMBER" => next == "OF" && self.after_value(i),
            "SOUNDS" => next == "LIKE" && self.after_value(i),
            "ESCAPE" => matches!(self.prev_kind(i, 1), Some(Kind::Str | Kind::Bind)) && next_kind == Some(Kind::Str),
            "ANY" | "SOME" => self.prev_kind(i, 1) == Some(Kind::Op) && next_kind == Some(Kind::LParen),
            "UNKNOWN" => prev == "IS" || (prev == "NOT" && second == "IS"),
            "OVER" => {
                matches!(self.prev_kind(i, 1), Some(Kind::RParen)) && (next_kind == Some(Kind::LParen) || (next_kind == Some(Kind::Word) && !self.reserved(next)))
            }
            "LATERAL" => next_kind == Some(Kind::LParen) && level.clause == "FROM",
            "EXCEPT" | "INTERSECT" => self.after_value(i) && (one_of(next, &["SELECT", "ALL", "DISTINCT", "WITH", "VALUES", "TABLE"]) || next_kind == Some(Kind::LParen)),
            // 문자열 앞의 날짜 리터럴 `DATE '2020-01-01'`
            "DATE" | "TIME" | "TIMESTAMP" if next_kind == Some(Kind::Str) => !self.after_value(i),
            "VALUE" => next_kind == Some(Kind::LParen) && one_of(&self.head, &["INSERT", "REPLACE"]) && top && self.after_value(i),
            "SQL_NO_CACHE" | "SQL_CACHE" | "SQL_BUFFER_RESULT" => {
                one_of(prev, &["SELECT", "DISTINCT", "ALL", "STRAIGHT_JOIN"]) && !matches!(next_kind, None | Some(Kind::Comma | Kind::RParen)) && !one_of(next, &["FROM", "AS"])
            }
            // SHOW / SET / LOCK
            _ if level.clause == "SHOW" => {
                has(&SHOW_WORDS, word) && !one_of(prev, &["TABLE", "VIEW", "PROCEDURE", "FUNCTION", "EVENT", "TRIGGER", "DATABASE", "SCHEMA", "USER", "ENGINE", "FOR"])
            }
            "NAMES" => prev == "SET" && matches!(next_kind, Some(Kind::Word | Kind::Str)),
            "GLOBAL" | "SESSION" | "LOCAL" | "PERSIST" => prev == "SET" && next_kind == Some(Kind::Word),
            "TABLES" => one_of(prev, &["LOCK", "UNLOCK"]),
            "CONSISTENT" => prev == "WITH" && next == "SNAPSHOT",
            "SNAPSHOT" => prev == "CONSISTENT",
            "FORMAT" => self.head == "EXPLAIN" && self.text(i + 1) == "=",
            // LOAD DATA, GRANT
            "DATA" => prev == "LOAD" || (prev == "SQL" && routine),
            "FIELDS" => one_of(next, &["TERMINATED", "ENCLOSED", "ESCAPED", "OPTIONALLY"]),
            "PRIVILEGES" => prev == "ALL",
            "IDENTIFIED" => one_of(next, &["BY", "WITH"]),
            // 루틴
            "NO" | "CONTAINS" => next == "SQL" && routine,
            "SECURITY" => prev == "SQL",
            "DEFINER" | "INVOKER" => prev == "SECURITY",
            // 테이블 정의
            "COMMENT" => next_kind == Some(Kind::Str) && ddl && (top || level.group == Group::Def && level.pos >= 2),
            "CHARSET" => prev == "DEFAULT" || self.prev_is_type(i) || (level.group == Group::Def && level.pos >= 2 && self.prev_kind(i, 1) == Some(Kind::RParen)),
            "BTREE" | "HASH" | "RTREE" if prev == "USING" => ddl && self.at_index_option_end(i),
            "HASH" | "LIST" => prev == "BY" && second == "PARTITION" && self.object == "TABLE" && next_kind == Some(Kind::LParen),
            "COLUMNS" => {
                next_kind == Some(Kind::LParen) && (one_of(prev, &["RANGE", "LIST"]) || (level.func == "JSON_TABLE" && self.prev_kind(i, 1) == Some(Kind::Str)) || self.nested_path(i))
            }
            "PARTITIONS" => next_kind == Some(Kind::Num) && self.object == "TABLE",
            "LESS" => prev == "VALUES" && next == "THAN",
            "THAN" => prev == "LESS",
            "MODIFY" => {
                top && self.head == "ALTER" && self.object == "TABLE" && matches!(next_kind, Some(Kind::Word | Kind::Quoted))
                    && (self.prev_is_name(i, 1) || self.prev_kind(i, 1) == Some(Kind::Comma))
            }
            "FIRST" => self.alter_place(i) && self.at_end(i + 1),
            "AFTER" => self.alter_place(i) && matches!(next_kind, Some(Kind::Word | Kind::Quoted)),
            // JSON_TABLE
            "PATH" => next_kind == Some(Kind::Str) && level.group == Group::Def && level.pos > 0,
            "ORDINALITY" => prev == "FOR",
            "EMPTY" | "ERROR" => prev == "ON" && one_of(self.before(i, 2), &["", "NULL", "DEFAULT", "ERROR"]) && (level.group == Group::Def || level.func == "JSON_VALUE"),
            "RETURNING" => level.func == "JSON_VALUE",
            _ => false,
        }
    }

    /// 앞 토큰이 자료형이거나 그 길이인지
    fn prev_is_type(&self, i: usize) -> bool {
        let Some(k) = i.checked_sub(1) else { return false };
        let k = if self.t[k].kind == Kind::RParen { (0..k).find(|&o| self.close[o] == k).and_then(|o| o.checked_sub(1)) } else { Some(k) };
        k.is_some_and(|k| {
            self.up[k]
                && (self.is_type(&self.w[k])
                    || has(&MYSQL_RESERVED_TYPES, &self.w[k]))
        })
    }

    fn nested_path(&self, i: usize) -> bool {
        self.level().group == Group::Def && self.prev_kind(i, 1) == Some(Kind::Str)
    }

    fn at_index_option_end(&self, i: usize) -> bool {
        self.at_end(i + 1) || self.kind(i + 1) == Some(Kind::LParen) || self.word(i + 1) == "ON"
    }

    /// `ALTER TABLE t ADD c INT FIRST` 의 자리 (컬럼 정의가 끝난 뒤)
    fn alter_place(&self, i: usize) -> bool {
        self.stack.len() == 1
            && self.head == "ALTER"
            && self.object == "TABLE"
            && (self.prev_is_type(i) || matches!(self.prev_kind(i, 1), Some(Kind::Str | Kind::Num | Kind::RParen)) || one_of(self.before(i, 1), &["NULL", "AUTO_INCREMENT", "UNIQUE", "KEY"]))
    }

    // ── SQL Server ──

    fn mssql_phrase(&self, i: usize, word: &str) -> bool {
        let level = self.level();
        let (prev, second, next) = (self.before(i, 1), self.before(i, 2), self.word(i + 1));
        let next_kind = self.kind(i + 1);
        let after_comma = self.prev_kind(i, 1) == Some(Kind::Comma);
        let module = one_of(&self.head, &["CREATE", "ALTER"]);
        match level.group {
            Group::Options => return true,
            Group::Hints => return (level.pos == 0 && has(&MSSQL_HINTS, word)) || self.text(i + 1) == "=",
            Group::Length => return word == "MAX",
            _ => {}
        }
        // `SET NOCOUNT ON`
        if prev == "SET" && one_of(next, &["ON", "OFF"]) {
            return true;
        }
        match word {
            "PRECISION" => prev == "DOUBLE",
            "PARTITION" => next == "BY" && level.group == Group::Window,
            "WITHIN" => next == "GROUP",
            "APPLY" => one_of(prev, &["CROSS", "OUTER"]),
            "AT" => next == "TIME" && self.word(i + 2) == "ZONE" && self.after_value(i),
            "TIME" if next == "ZONE" => prev == "AT",
            "ZONE" => prev == "TIME" && second == "AT",
            "TIES" => prev == "WITH" && next != "AS",
            "VALUE" => prev == "NEXT" && next == "FOR",
            "NEXT" if next == "VALUE" => self.word(i + 2) == "FOR",
            "PRIOR" | "LAST" | "ABSOLUTE" | "RELATIVE" => prev == "FETCH" && (next == "FROM" || matches!(next_kind, Some(Kind::Num | Kind::Bind))),
            "IGNORE" | "RESPECT" => self.word(i + 1) == "NULLS" && self.prev_kind(i, 1) == Some(Kind::RParen),
            "NULLS" => one_of(prev, &["IGNORE", "RESPECT"]),
            // FOR JSON / FOR XML
            "JSON" | "XML" if prev == "FOR" => one_of(next, &["PATH", "AUTO", "RAW", "EXPLICIT"]),
            "PATH" | "AUTO" | "RAW" | "EXPLICIT" => one_of(prev, &["JSON", "XML"]) && second == "FOR",
            "ROOT" | "INCLUDE_NULL_VALUES" | "WITHOUT_ARRAY_WRAPPER" | "ELEMENTS" | "TYPE" | "XMLSCHEMA" | "XMLDATA" if after_comma => level.clause == "FOR",
            "XSINIL" | "ABSENT" => prev == "ELEMENTS",
            "JSON" => prev == "AS" && level.group == Group::Def,
            "SYSTEM_TIME" => prev == "FOR",
            // DML
            "OUTPUT" | "OUT" => {
                let returned = word == "OUTPUT" && (one_of(next, &["INSERTED", "DELETED"]) || self.text(i + 1).eq_ignore_ascii_case("$action"));
                let parameter = (module || one_of(&self.head, &["EXEC", "EXECUTE"]))
                    && level.clause != "SELECT"
                    && (self.prev_kind(i, 1) == Some(Kind::Bind) || self.prev_is_type(i))
                    && (self.at_end(i + 1) || next == "AS");
                returned || parameter
            }
            "USING" => self.head == "MERGE" && self.stack.len() == 1 && self.after_value(i),
            "MATCHED" => prev == "WHEN" || (prev == "NOT" && second == "WHEN"),
            "SOURCE" | "TARGET" => prev == "BY" && second == "MATCHED",
            // 절차
            "TRY" | "CATCH" => prev == "BEGIN" || (prev == "END" && !self.case_end),
            "THROW" => self.at_start(i) && (next == "END" || matches!(next_kind, None | Some(Kind::Semi | Kind::Num | Kind::Bind))),
            "NOWAIT" => prev == "WITH" && next != "AS",
            "DELAY" | "TIME" if prev == "WAITFOR" => true,
            "IO" | "TIME" | "PROFILE" | "XML" if prev == "STATISTICS" => second == "SET",
            "DATEFIRST" | "DATEFORMAT" | "DEADLOCK_PRIORITY" | "LANGUAGE" | "LOCK_TIMEOUT" => prev == "SET" && self.kind(i + 1) != Some(Kind::Op),
            _ if has(&CURSOR_OPTIONS, word) && self.head == "DECLARE" => prev == "CURSOR" || has(&CURSOR_OPTIONS, prev) || next == "CURSOR",
            // 자료 정의
            "INCLUDE" => next_kind == Some(Kind::LParen) && self.object == "INDEX" && self.prev_kind(i, 1) == Some(Kind::RParen),
            "INSTEAD" => next == "OF" && self.object == "TRIGGER",
            "SCHEMABINDING" | "ENCRYPTION" | "RECOMPILE" => module && (prev == "WITH" || after_comma) && self.kind(i + 2) != Some(Kind::LParen),
            "START" | "INCREMENT" | "MINVALUE" | "MAXVALUE" | "CYCLE" | "CACHE" | "NO" => module && self.object == "SEQUENCE" && self.after_sequence_name(i),
            _ => false,
        }
    }

    fn after_sequence_name(&self, i: usize) -> bool {
        self.before(i, 1) != "SEQUENCE" && self.prev_kind(i, 1) != Some(Kind::Dot)
    }
}
