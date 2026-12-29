//! SQLite 의 무한대: NULL 이 아닌 값으로 읽고, 화면이 받은 값 그대로 행을 찾아 고친다. 글자 'Infinity' 와는 다른 값이다

use db_core::{BoundValue, CellDiff, DataValue, DatabaseKind, DbConnection, DbDriver, RowChangeAction, RowDiff, SqlReverseGenerator};
use db_drivers::SqliteDriver;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

async fn exec(c: &mut Box<dyn DbConnection>, sql: &str, params: &[BoundValue]) -> u64 {
    c.execute_statement(sql, params, CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// 화면이 받는 JSON 을 거친 행
async fn rows(c: &mut Box<dyn DbConnection>) -> Vec<Vec<DataValue>> {
    let r = c.execute_query("SELECT r, s, x FROM t ORDER BY rowid", &[], CancellationToken::new()).await.unwrap();
    r.rows.iter().map(|row| serde_json::from_str(&serde_json::to_string(&row.values).unwrap()).unwrap()).collect()
}

async fn apply(c: &mut Box<dyn DbConnection>, keys: HashMap<String, DataValue>, set: (&str, DataValue), bound: bool) -> u64 {
    let diff = RowDiff {
        table_name: "t".into(),
        schema_name: None,
        action: RowChangeAction::Update,
        primary_keys: keys,
        changed_cells: vec![CellDiff { column_name: set.0.into(), original_value: DataValue::Null, new_value: set.1 }],
        insert_values: HashMap::new(),
    };
    let (sql, values) =
        if bound { SqlReverseGenerator::generate_bound(&diff, DatabaseKind::Sqlite).unwrap() } else { (SqlReverseGenerator::generate_sql(&diff, DatabaseKind::Sqlite).unwrap(), vec![]) };
    let params: Vec<BoundValue> = values.into_iter().map(|value| BoundValue { name: String::new(), value }).collect();
    exec(c, &sql, &params).await
}

#[test]
fn json_form() {
    let json = |v: f64| serde_json::to_string(&DataValue::Float(v)).unwrap();
    assert_eq!(json(f64::NEG_INFINITY), r#"{"type":"Float","value":"-Infinity"}"#);
    assert_eq!(json(1.5), r#"{"type":"Float","value":1.5}"#);
    let read = |s: &str| serde_json::from_str::<DataValue>(s);
    assert_eq!(read(r#"{"type":"Float","value":"Infinity"}"#).unwrap(), DataValue::Float(f64::INFINITY));
    assert_eq!(read(r#"{"type":"Float","value":3}"#).unwrap(), DataValue::Float(3.0));
    assert!(read(r#"{"type":"Float","value":"abc"}"#).is_err() && read(r#"{"type":"Float","value":null}"#).is_err());
}

#[tokio::test]
async fn infinity_is_found_and_stored_as_a_number() {
    let inf = DataValue::Float(f64::INFINITY);
    let word = DataValue::Text("Infinity".into());
    for bound in [false, true] {
        let mut c = SqliteDriver.connect("sqlite://:memory:").await.unwrap();
        exec(&mut c, "CREATE TABLE t (r REAL, s TEXT, x INTEGER)", &[]).await;
        // 마지막 행은 실수 컬럼에 저장된 글자
        exec(&mut c, "INSERT INTO t VALUES (9e999, 'Infinity', 0), (-9e999, 'a', 0), (NULL, 'a', 0), (1.5, 'a', 0), ('Infinity', 'a', 0)", &[]).await;
        let before = rows(&mut c).await;
        assert_eq!(before.iter().map(|r| r[0].clone()).collect::<Vec<_>>(), [inf.clone(), DataValue::Float(f64::NEG_INFINITY), DataValue::Null, DataValue::Float(1.5), word.clone()]);
        // 키가 없는 테이블: 행 전체의 값으로 찾는다
        for (i, row) in before.iter().enumerate() {
            let keys = HashMap::from([("r".to_string(), row[0].clone()), ("s".to_string(), row[1].clone())]);
            assert_eq!(apply(&mut c, keys, ("x", DataValue::Int(i as i64 + 1)), bound).await, 1, "row {i}, bound={bound}");
        }
        assert_eq!(rows(&mut c).await.iter().map(|r| r[2].clone()).collect::<Vec<_>>(), (1..=5).map(DataValue::Int).collect::<Vec<_>>());
        // 입력: 숫자는 숫자로, 글자는 글자로
        let key = |x| HashMap::from([("x".to_string(), DataValue::Int(x))]);
        assert_eq!(apply(&mut c, key(4), ("r", inf.clone()), bound).await, 1);
        assert_eq!(apply(&mut c, key(4), ("s", word.clone()), bound).await, 1);
        let kinds = c.execute_query("SELECT typeof(r), typeof(s), r > 1e308 FROM t WHERE x = 4", &[], CancellationToken::new()).await.unwrap();
        assert_eq!(kinds.rows[0].values, [DataValue::Text("real".into()), DataValue::Text("text".into()), DataValue::Int(1)]);
    }
}
